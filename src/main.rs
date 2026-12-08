use crate::cli::{Cli, Command};
use crate::cli_editor::{EditorArguments, EditorCommand};
use crate::cli_list::ListArguments;
use crate::commands::{
    add_to_project, build_project, find_project_updates, install, list_project_templates,
    list_versions, manage_cache, new_project, open_project, project_info, run_tests, run_unity,
};
use crate::style_definitions::{Styled, Tone};
use crate::unity::release_api::UpdatePolicy;
use anyhow::Context;
use clap::{ColorChoice, CommandFactory, FromArgMatches, ValueEnum};
use std::ffi::OsString;
use std::io::IsTerminal;
use std::process::ExitCode;
use utils::{ReportedFailure, broken_pipe, cancel};

mod cli;
mod cli_add;
mod cli_build;
mod cli_cache;
mod cli_editor;
mod cli_info;
mod cli_install;
mod cli_list;
mod cli_new;
mod cli_open;
mod cli_platform;
mod cli_run;
mod cli_test;
mod cli_updates;
mod commands;
mod help_style;
mod nunit;
mod style_definitions;
mod templates;
mod unity;
mod utils;

fn main() -> ExitCode {
    // Commands return their errors instead of exiting, so destructors (status lines, progress
    // indicators, temporary files) have run by the time the exit code is chosen here.
    let cli = parse_cli();
    cancel::install_handler();
    broken_pipe::install_panic_hook();

    // Errors go to stderr, so whether they are coloured depends on stderr, not stdout.
    let env = ColourEnv::from_env();
    yansi::whenever(colour_condition(
        cli.color,
        env,
        std::io::stdout().is_terminal(),
    ));
    let error_colour = colour_condition(cli.color, env, std::io::stderr().is_terminal());

    // A closed stdout makes `println!` panic; unwinding runs the destructors before ucom ends.
    let result = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(cli))) {
        Ok(result) => result,
        Err(payload) if broken_pipe::is_broken_pipe(&*payload) => return broken_pipe::exit(),
        Err(payload) => std::panic::resume_unwind(payload),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => match ReportedFailure::find(&e) {
            Some(&ReportedFailure::Silent { exit_code, .. }) => ExitCode::from(exit_code),
            Some(failure @ ReportedFailure::Interrupted) => {
                eprintln!("{failure}");
                // Everything has been dropped; end the way a shell expects after Ctrl+C.
                cancel::exit_interrupted()
            }
            None => {
                yansi::whenever(error_colour);
                eprintln!(
                    "{}",
                    format_error(&e, |headline| headline.tone(Tone::Error).to_string())
                );
                ExitCode::FAILURE
            }
        },
    }
}

/// Parses the command line as `Cli::parse` does, but with `--color` applied to clap's own help and
/// error messages, which are written before `--color` is known from the parsed arguments.
///
/// With `--color auto`, clap follows `NO_COLOR` and `CLICOLOR_FORCE` as ucom does. It also turns
/// colour off for `CLICOLOR=0` and `TERM=dumb`, which ucom's own output does not.
fn parse_cli() -> Cli {
    let mut command = help_style::with_highlighted_help(Cli::command(), &cli::HELP_STYLES);
    if let Some(choice) = color_choice_in(std::env::args_os().skip(1)) {
        command = command.color(choice);
    }
    Cli::from_arg_matches(&command.get_matches()).unwrap_or_else(|e| e.exit())
}

/// The value of `--color` in the arguments, without the program name, as clap will read it. It may
/// appear once before and once after the subcommand, and then the later one counts; clap rejects
/// other repeats. After `--`, the arguments belong to Unity. `None` when it is missing or not a
/// valid value; clap reports the latter.
fn color_choice_in(args: impl IntoIterator<Item = OsString>) -> Option<ColorChoice> {
    let mut args = args
        .into_iter()
        .map(|arg| arg.to_string_lossy().into_owned());
    let mut choice = None;
    while let Some(arg) = args.next() {
        if arg == "--" {
            break;
        }
        let value = if arg == "--color" {
            args.next()
        } else {
            arg.strip_prefix("--color=").map(ToOwned::to_owned)
        };
        if let Some(value) = value {
            choice = ColorChoice::from_str(&value, true).ok();
        }
    }
    choice
}

/// The environment variables that `--color auto` follows.
#[derive(Clone, Copy, Default)]
struct ColourEnv {
    /// `NO_COLOR` is set to a non-empty value (<https://no-color.org>).
    no_color: bool,
    /// `CLICOLOR_FORCE` is set to a non-empty value (<https://bixense.com/clicolors/>), the same
    /// rule clap uses.
    force: bool,
}

impl ColourEnv {
    fn from_env() -> Self {
        let set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
        Self {
            no_color: set("NO_COLOR"),
            force: set("CLICOLOR_FORCE"),
        }
    }
}

/// When yansi may colour a stream. `auto` colours a terminal unless `NO_COLOR` is set, and a pipe
/// or file only when `CLICOLOR_FORCE` is set. `always` and `never` ignore both variables: a
/// command-line flag overrides the environment.
///
/// A terminal gets `DEFAULT`, not `ALWAYS`: on Windows it first switches the console to ANSI mode
/// and leaves colour off if that fails. A pipe or file gets `ALWAYS`, since it has no console
/// mode to switch.
fn colour_condition(choice: ColorChoice, env: ColourEnv, is_terminal: bool) -> yansi::Condition {
    let colour = match choice {
        ColorChoice::Never => false,
        ColorChoice::Always => true,
        ColorChoice::Auto => !env.no_color && (env.force || is_terminal),
    };
    match (colour, is_terminal) {
        (false, _) => yansi::Condition::NEVER,
        (true, true) => yansi::Condition::DEFAULT,
        (true, false) => yansi::Condition::ALWAYS,
    }
}

/// Formats an error as returning it from `main` would (`Error: ...`, then `Caused by:` and the
/// causes), with the headline passed through `style`.
fn format_error(error: &anyhow::Error, style: impl Fn(&str) -> String) -> String {
    let headline = error.to_string();
    let full = format!("{error:?}");
    // The debug output starts with the headline; only that part is styled. Should that ever
    // change, the unstyled output still shows every cause.
    match full.strip_prefix(&headline) {
        Some(rest) => format!("Error: {}{rest}", style(&headline)),
        None => format!("Error: {full}"),
    }
}

fn run(cli: Cli) -> anyhow::Result<()> {
    let Some(command) = cli.command else {
        return Ok(());
    };

    match command {
        Command::List(arguments)
        | Command::Editor(EditorArguments {
            command: EditorCommand::List(arguments),
        }) => list(&arguments),

        Command::Install(arguments)
        | Command::Editor(EditorArguments {
            command: EditorCommand::Install(arguments),
        }) => install(&arguments, UpdatePolicy::Incremental).with_context(|| {
            if arguments.modules.is_none() {
                "Cannot install the Unity version"
            } else {
                "Cannot add or list modules"
            }
        }),

        Command::Editor(EditorArguments {
            command: EditorCommand::Templates(arguments),
        }) => list_project_templates(&arguments).context("Cannot list the project templates"),

        Command::Info(arguments) => project_info(&arguments).context("Cannot show project info"),

        Command::Updates(arguments) => find_project_updates(&arguments, UpdatePolicy::Incremental)
            .context("Cannot show Unity updates for the project"),

        Command::Run(settings) => run_unity(settings).context("Cannot run Unity"),

        Command::New(settings) => {
            new_project(settings).context("Cannot create the new Unity project")
        }

        Command::Open(settings) => open_project(settings).context("Cannot open the Unity project"),

        Command::Build(settings) => build_project(&settings).context("Cannot build the project"),

        Command::Test(settings) => run_tests(&settings).context("Cannot run tests"),

        Command::Add(arguments) => {
            add_to_project(&arguments).context("Cannot add the file to the project")
        }

        Command::Cache(arguments) => manage_cache(&arguments),

        Command::Completions { shell } => {
            print_completions(shell, &mut std::io::stdout());
            Ok(())
        }
    }
}

/// Writes the completion script for `shell`, generated from the command line definition.
fn print_completions(shell: clap_complete::Shell, out: &mut impl std::io::Write) {
    let mut command = Cli::command();
    let name = command.get_name().to_owned();
    clap_complete::generate(shell, &mut command, name, out);
}

/// Lists Unity versions: `ucom editor list` and its shortcut `ucom list`.
fn list(arguments: &ListArguments) -> anyhow::Result<()> {
    let mode = if arguments.refresh {
        UpdatePolicy::ForceRefresh
    } else {
        UpdatePolicy::Incremental
    };
    list_versions(arguments, mode)
        .with_context(|| format!("Cannot list `{}`", arguments.list_type()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_error_headline_is_styled() {
        let error = anyhow::anyhow!("Path does not exist").context("Cannot show project info");

        let text = format_error(&error, |h| format!("<{h}>"));

        assert_eq!(
            text,
            "Error: <Cannot show project info>\n\nCaused by:\n    Path does not exist"
        );
    }

    #[test]
    fn auto_colour_follows_the_terminal_and_the_environment() {
        use yansi::Condition;
        let auto = |no_color, force, terminal| {
            colour_condition(ColorChoice::Auto, ColourEnv { no_color, force }, terminal)
        };

        assert_eq!(auto(false, false, true), Condition::DEFAULT);
        assert_eq!(auto(false, false, false), Condition::NEVER);
        assert_eq!(auto(false, true, false), Condition::ALWAYS);
        // NO_COLOR wins over CLICOLOR_FORCE.
        assert_eq!(auto(true, true, true), Condition::NEVER);
    }

    #[test]
    fn always_and_never_ignore_the_environment() {
        use yansi::Condition;
        let both = ColourEnv {
            no_color: true,
            force: true,
        };

        assert_eq!(
            colour_condition(ColorChoice::Always, both, true),
            Condition::DEFAULT
        );
        assert_eq!(
            colour_condition(ColorChoice::Always, both, false),
            Condition::ALWAYS
        );
        assert_eq!(
            colour_condition(ColorChoice::Never, ColourEnv::default(), true),
            Condition::NEVER
        );
    }

    #[test]
    fn color_choice_is_found_anywhere_before_the_unity_arguments() {
        let found = |args: &[&str]| color_choice_in(args.iter().map(OsString::from));

        assert_eq!(
            found(&["--color", "never", "list"]),
            Some(ColorChoice::Never)
        );
        assert_eq!(
            found(&["list", "--color=always"]),
            Some(ColorChoice::Always)
        );
        assert_eq!(
            found(&["--color", "never", "list", "--color", "always"]),
            Some(ColorChoice::Always)
        );
        assert_eq!(found(&["list"]), None);
        assert_eq!(found(&["--color", "blue"]), None);
        // After `--`, the arguments belong to Unity.
        assert_eq!(
            found(&["run", "-u", "6000", "--", "--color", "never"]),
            None
        );
    }

    #[test]
    fn color_is_accepted_after_the_subcommand() {
        use clap::Parser;
        let cli = Cli::try_parse_from(["ucom", "list", "--color", "never"]).unwrap();
        assert_eq!(cli.color, ColorChoice::Never);
    }

    #[test]
    fn quiet_and_verbose_only_where_they_apply() {
        use crate::cli::Verbosity;
        use clap::Parser;
        let parse = |args: &[&str]| Cli::try_parse_from(["ucom"].iter().chain(args));
        let verbosity = |args: &[&str]| {
            parse(args).map(|cli| match cli.command {
                Some(Command::Test(arguments)) => arguments.output.verbosity(),
                Some(Command::Build(arguments)) => arguments.output.verbosity(),
                Some(Command::Info(arguments)) => arguments.output.verbosity(),
                _ => panic!("not a command with verbosity flags"),
            })
        };

        assert_eq!(verbosity(&["test", "editmode"]).unwrap(), Verbosity::Normal);
        assert_eq!(
            verbosity(&["test", "editmode", "-v"]).unwrap(),
            Verbosity::Verbose
        );
        assert_eq!(
            verbosity(&["build", "webgl", "-q"]).unwrap(),
            Verbosity::Quiet
        );
        assert!(verbosity(&["build", "webgl", "-q", "-v"]).is_err());
        assert_eq!(verbosity(&["info", "-q"]).unwrap(), Verbosity::Quiet);

        // Not before the command, and not on commands they would not change.
        assert!(parse(&["-q", "build", "webgl"]).is_err());
        assert!(parse(&["info", "-v"]).is_err());
        assert!(parse(&["updates", "-v"]).is_err());
        assert!(parse(&["list", "-q"]).is_err());
    }

    #[test]
    fn values_are_case_insensitive() {
        use clap::Parser;
        let parses = |args: &[&str]| Cli::try_parse_from(["ucom"].iter().chain(args)).is_ok();

        assert!(parses(&[
            "build",
            "WebGL",
            "-O",
            "development,allowdebugging"
        ]));
        assert!(parses(&[
            "build",
            "webgl",
            "--mode",
            "Editor",
            "--inject",
            "Persistent"
        ]));
        assert!(parses(&[
            "test",
            "EditMode",
            "-t",
            "Android",
            "--results",
            "Errors"
        ]));
        assert!(parses(&["test", "MacOS"]));
        assert!(parses(&["list", "--color", "Never"]));
        assert!(!parses(&["build", "webgl2"]));
    }

    #[test]
    fn every_argument_with_fixed_values_ignores_case() {
        fn check(command: &clap::Command, path: &str) {
            for arg in command.get_arguments() {
                if !arg.get_possible_values().is_empty() {
                    assert!(
                        arg.is_ignore_case_set(),
                        "'{path}' {}: add ignore_case = true",
                        arg.get_id()
                    );
                }
            }
            for sub in command.get_subcommands() {
                check(sub, &format!("{path} {}", sub.get_name()));
            }
        }
        let mut command = Cli::command();
        command.build();
        check(&command, "ucom");
    }

    #[test]
    fn list_modes_are_flags_and_editor_list_matches_the_shortcut() {
        use crate::cli_list::ListType;
        use clap::Parser;
        let list_type = |args: &[&str]| {
            Cli::try_parse_from(["ucom"].iter().chain(args)).map(|cli| match cli.command {
                Some(
                    Command::List(arguments)
                    | Command::Editor(EditorArguments {
                        command: EditorCommand::List(arguments),
                    }),
                ) => arguments.list_type(),
                _ => panic!("not parsed as a list command"),
            })
        };

        assert_eq!(list_type(&["list"]).unwrap(), ListType::Installed);
        assert_eq!(list_type(&["ls", "--status"]).unwrap(), ListType::Updates);
        assert_eq!(list_type(&["ls", "-s"]).unwrap(), ListType::Updates);
        assert_eq!(list_type(&["ls", "-l"]).unwrap(), ListType::Latest);
        assert_eq!(list_type(&["ls", "-a"]).unwrap(), ListType::Available);
        assert_eq!(
            list_type(&["editor", "list", "--latest"]).unwrap(),
            ListType::Latest
        );
        assert_eq!(
            list_type(&["editor", "ls", "--available"]).unwrap(),
            ListType::Available
        );
        assert!(list_type(&["list", "--latest", "--available"]).is_err());
        assert!(list_type(&["list", "all"]).is_err());
    }

    #[test]
    fn install_is_a_shortcut_for_editor_install() {
        use clap::Parser;
        let parse = |args: &[&str]| Cli::try_parse_from(["ucom"].iter().chain(args));
        let install = |args: &[&str]| match parse(args).unwrap().command {
            Some(
                Command::Install(arguments)
                | Command::Editor(EditorArguments {
                    command: EditorCommand::Install(arguments),
                }),
            ) => arguments,
            _ => panic!("not parsed as an install command"),
        };

        assert!(install(&["i"]).version.is_none());
        assert!(install(&["install", "2022.3", "-y"]).yes);
        assert!(install(&["editor", "install", "--latest", "-p", "Game"]).latest);
        // A version names what to install, so the project options do not apply.
        assert!(parse(&["install", "2022.3", "--latest"]).is_err());
        assert!(parse(&["install", "2022.3", "-p", "Game"]).is_err());
    }

    #[test]
    fn completions_are_generated_for_every_shell() {
        use clap_complete::Shell;
        for &shell in <Shell as ValueEnum>::value_variants() {
            let mut script = Vec::new();
            print_completions(shell, &mut script);
            let script = String::from_utf8(script).unwrap();
            assert!(script.contains("ucom"), "{shell}");
            assert!(script.contains("build"), "{shell}");
        }
    }

    #[test]
    fn the_command_line_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn an_error_without_causes_is_one_line() {
        let error = anyhow::anyhow!("Something went wrong");
        assert_eq!(
            format_error(&error, |h| format!("<{h}>")),
            "Error: <Something went wrong>"
        );
    }
}
