use std::path::Path;
use std::process::Command;

use anyhow::{Context, anyhow, bail};
use path_absolutize::Absolutize;

use crate::cli::Verbosity;
use crate::cli_new::NewArguments;
use crate::commands::build_cmd::run_batch;
use crate::commands::builder_script::ensure_builder_supports;
use crate::commands::project_files::{add_file_to_project, template_destination};
use crate::commands::release_issue::report_version_issues;
use crate::commands::templates_cmd::print_project_templates;
use crate::commands::unity_command_builder::{
    UnityCommandBuilder, execute_unity_command, log_file_to_read, print_command_if_verbose,
    unity_flag,
};
use crate::style_definitions::{Styled, Tone};
use crate::templates::UnityTemplateFile;
use crate::unity::editor_modules::ensure_platform_installed;
use crate::unity::installations::Installations;
use crate::unity::project_templates::resolve_project_template;
use crate::utils::fail_unless_dry_run;
use crate::utils::path_ext::PlatformConsistentPathExt;
use crate::utils::spawn_cmd::{OnCancel, build_command_line, wait_with_stdout};
use crate::utils::status_line::{StatusLine, print_status};

/// Creates a new Unity project and optional Git repository in the given directory.
pub fn new_project(arguments: NewArguments) -> anyhow::Result<()> {
    let verbosity = arguments.output.verbosity();
    if let Some(None) = arguments.template {
        // --template without a value only lists the templates.
        let version = Installations::latest_installed_version(Some(&arguments.version_pattern))?;
        return print_project_templates(&[version]);
    }
    let Some(project_dir) = &arguments.project_dir else {
        // Clap accepts this, since listing the templates needs no directory.
        match arguments.template.flatten() {
            Some(template) => bail!(
                "The directory for the new project is missing ('{template}' is the --template value)"
            ),
            None => bail!("The directory for the new project is missing"),
        }
    };
    let project_dir = project_dir.absolutize()?;

    if project_dir.exists() {
        bail!(
            "Directory already exists: {}",
            project_dir.normalized_display()
        );
    }

    let version = Installations::latest_installed_version(Some(&arguments.version_pattern))?;
    let files = files_to_add(&arguments)?;
    if files.iter().any(|t| t.is_builder_script()) {
        // Checked before the project is created, so an unsupported version leaves nothing behind.
        ensure_builder_supports(version)?;
    }
    if let Some(target) = arguments.target {
        fail_unless_dry_run(
            arguments.dry_run,
            ensure_platform_installed(version, target, None, "create the project for"),
        )?;
    }

    let template = arguments
        .template
        .as_ref()
        .and_then(Option::as_deref)
        .map(|value| resolve_project_template(value, version))
        .transpose()?;

    // Creating a project from a template replaces its Assets folder, so files for that folder are
    // added afterwards, which takes a Unity run of its own.
    let (files_after, files_before): (Vec<_>, Vec<_>) = files
        .into_iter()
        .partition(|f| template.is_some() && f.is_builder_script());
    let create_first = !files_after.is_empty();

    let editor_exe = version.editor_executable_path()?;
    let unity_args = arguments.args.unwrap_or_default();
    let unity = || {
        let builder = UnityCommandBuilder::new(editor_exe.clone());
        match arguments.target {
            Some(target) => builder.with_build_target(target),
            None => builder,
        }
    };

    let mut create = unity().add_arg("-createProject").add_arg(&*project_dir);
    if let Some(template) = &template {
        create = create
            .add_arg("-cloneFromTemplate")
            .add_arg(template.path());
    }
    let default_log = project_dir.join("Logs").join("ucom-new.log");
    if create_first {
        create = create.batch_mode(true);
        if unity_flag(&unity_args, "-logFile").is_none() {
            create = create.with_log_file(&default_log);
        }
    }
    let log = log_file_to_read(&unity_args, default_log);
    let create = create
        .add_args(&unity_args)
        .quit(create_first || arguments.quit)
        .build();
    // Without the Unity arguments, which are for creating the project, so that an action such as
    // `-executeMethod` runs once.
    let open =
        (create_first && !arguments.quit).then(|| unity().with_project_path(&*project_dir).build());

    if arguments.dry_run {
        for cmd in std::iter::once(&create).chain(&open) {
            println!("{}", build_command_line(cmd));
        }
        return Ok(());
    }

    if !verbosity.is_quiet() {
        println!(
            "{}",
            format_args!(
                "Create new Unity {version} project in: {}",
                project_dir.normalized_display()
            )
            .bold_all()
        );
        report_version_issues(version);
    }

    if let Some(template) = &template {
        // Before the project's directory is made, so that a failed download leaves nothing behind.
        template.fetch(!verbosity.is_quiet())?;
    }

    add_files(&project_dir, &files_before, verbosity)?;

    if !arguments.no_git {
        git_init(&project_dir, arguments.include_lfs, verbosity)?;
    }

    if create_first {
        create_and_wait(create, log.as_deref(), &project_dir, verbosity)?;
        add_files(&project_dir, &files_after, verbosity)?;
        return match open {
            Some(open) => execute_unity_command(open, arguments.wait, verbosity),
            None => Ok(()),
        };
    }

    let _status = StatusLine::new_if(
        arguments.wait && arguments.quit && !verbosity.is_quiet(),
        "Creating",
        "project...",
    );

    execute_unity_command(create, arguments.wait, verbosity)?;

    Ok(())
}

/// Runs the Unity command that creates the project and quits, and waits for it. Shows progress from
/// `log`, or Unity's own output if it logs to stdout (`None`).
fn create_and_wait(
    command: Command,
    log: Option<&Path>,
    project_dir: &Path,
    verbosity: Verbosity,
) -> anyhow::Result<()> {
    print_command_if_verbose(&command, verbosity);
    if !verbosity.is_quiet() {
        print_status(Tone::Info, "Creating", "project from template");
    }
    let ran = match log {
        Some(log) => run_batch(command, log, verbosity),
        None => wait_with_stdout(command, OnCancel::Kill).map_err(Into::into),
    };
    ran.with_context(|| {
        let mut message = "Unity could not create the project".to_owned();
        if project_dir.exists() {
            message += &format!(
                "; delete {} before trying again",
                project_dir.normalized_display()
            );
        }
        if let Some(log) = log {
            message += &format!(". See the Unity log: {}", log.normalized_display());
        }
        message
    })
}

/// Adds ucom's files to the project.
fn add_files(
    project_dir: &Path,
    files: &[UnityTemplateFile],
    verbosity: Verbosity,
) -> anyhow::Result<()> {
    for &file in files {
        add_file_to_project(project_dir, template_destination(file), file, verbosity)?;
    }
    Ok(())
}

/// The files given with `--add`, each once and in order. Files that Git setup writes anyway
/// (`gitignore`, and `gitattributes` with `--lfs`) are left to it.
///
/// With Git, `gitattributes` needs `--lfs`: its rules only work once Git LFS is set up, which
/// `--lfs` does.
fn files_to_add(arguments: &NewArguments) -> anyhow::Result<Vec<UnityTemplateFile>> {
    if !arguments.no_git
        && !arguments.include_lfs
        && arguments.files.contains(&UnityTemplateFile::GitAttributes)
    {
        bail!(
            "'--add gitattributes' needs Git LFS; use '--lfs', which sets up LFS and adds the file"
        );
    }

    let written_by_git = |file| match file {
        UnityTemplateFile::GitIgnore => !arguments.no_git,
        UnityTemplateFile::GitAttributes => arguments.include_lfs,
        UnityTemplateFile::Builder => false,
    };
    let mut files = Vec::new();
    for &file in &arguments.files {
        if !written_by_git(file) && !files.contains(&file) {
            files.push(file);
        }
    }
    Ok(files)
}

/// Initializes a new git repository with a default Unity specific .gitignore.
fn git_init(
    project_dir: impl AsRef<Path>,
    include_lfs: bool,
    verbosity: Verbosity,
) -> anyhow::Result<()> {
    if !verbosity.is_quiet() {
        println!("Initializing Git repository:");
    }
    let project_dir = project_dir.as_ref();

    let init_context =
        "Could not create Git repository. Make sure Git is available or add the --no-git flag.";
    let output = Command::new("git")
        .arg("init")
        .arg(project_dir)
        .output()
        .context(init_context)?;

    if !output.status.success() {
        return Err(anyhow!("{}", String::from_utf8_lossy(&output.stderr))).context(init_context);
    }

    add_file_to_project(
        project_dir,
        template_destination(UnityTemplateFile::GitIgnore),
        UnityTemplateFile::GitIgnore,
        verbosity,
    )?;

    if include_lfs {
        if !verbosity.is_quiet() {
            println!("Initializing Git LFS:");
        }

        let lfs_context =
            "Could not initialize Git LFS. Make sure LFS is available or don't add the --lfs flag.";
        let output = Command::new("git")
            .arg("lfs")
            .arg("install")
            .current_dir(project_dir)
            .output()
            .context(lfs_context)?;

        if !output.status.success() {
            return Err(anyhow!("{}", String::from_utf8_lossy(&output.stderr)))
                .context(lfs_context);
        }

        add_file_to_project(
            project_dir,
            template_destination(UnityTemplateFile::GitAttributes),
            UnityTemplateFile::GitAttributes,
            verbosity,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Cli, Command};
    use UnityTemplateFile::{Builder, GitAttributes, GitIgnore};
    use clap::Parser;

    fn files(extra: &[&str]) -> Vec<UnityTemplateFile> {
        let argv = ["ucom", "new", "Game", "-u", "2022.3"].iter().chain(extra);
        let Some(Command::New(arguments)) = Cli::try_parse_from(argv).unwrap().command else {
            panic!("not parsed as a new command");
        };
        files_to_add(&arguments).unwrap()
    }

    #[test]
    fn each_file_is_added_once() {
        assert_eq!(files(&["--add", "builder", "--add", "builder"]), [Builder]);
    }

    #[test]
    fn git_files_are_left_to_git_setup() {
        assert_eq!(files(&["--add", "gitignore"]), []);
        assert_eq!(files(&["--lfs", "--add", "gitattributes"]), []);
        assert_eq!(files(&["--no-git", "--add", "gitignore"]), [GitIgnore]);
        assert_eq!(
            files(&["--no-git", "--add", "gitattributes"]),
            [GitAttributes]
        );
    }

    #[test]
    fn gitattributes_with_git_needs_lfs() {
        let argv = [
            "ucom",
            "new",
            "Game",
            "-u",
            "2022.3",
            "--add",
            "gitattributes",
        ];
        let Some(Command::New(arguments)) = Cli::try_parse_from(argv).unwrap().command else {
            panic!("not parsed as a new command");
        };
        let error = files_to_add(&arguments).unwrap_err().to_string();
        assert!(error.contains("--lfs"), "{error}");
    }
}
