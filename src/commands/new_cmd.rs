use std::path::Path;
use std::process::Command;

use anyhow::{Context, anyhow, bail};
use path_absolutize::Absolutize;

use crate::cli::Verbosity;
use crate::cli_new::NewArguments;
use crate::commands::builder_script::ensure_builder_supports;
use crate::commands::project_files::{add_file_to_project, template_destination};
use crate::commands::release_issue::report_version_issues;
use crate::commands::unity_command_builder::{UnityCommandBuilder, execute_unity_command};
use crate::style_definitions::Styled;
use crate::templates::UnityTemplateFile;
use crate::unity::installations::Installations;
use crate::utils::path_ext::PlatformConsistentPathExt;
use crate::utils::spawn_cmd::build_command_line;
use crate::utils::status_line::StatusLine;

/// Creates a new Unity project and optional Git repository in the given directory.
pub fn new_project(arguments: NewArguments) -> anyhow::Result<()> {
    let verbosity = arguments.output.verbosity();
    let project_dir = arguments.project_dir.absolutize()?;

    if project_dir.exists() {
        bail!(
            "Directory already exists: {}",
            project_dir.normalized_display()
        );
    }

    let version = Installations::latest_installed_version(Some(&arguments.version_pattern))?;
    let templates = templates_to_add(&arguments)?;
    if templates.iter().any(|t| t.is_builder_script()) {
        // Checked before the project is created, so an unsupported version leaves nothing behind.
        ensure_builder_supports(version)?;
    }

    let editor_exe = version.editor_executable_path()?;

    let mut builder = UnityCommandBuilder::new(editor_exe)
        .add_arg("-createProject")
        .add_arg(&*project_dir)
        .add_args(arguments.args.unwrap_or_default())
        .quit(arguments.quit);

    if let Some(target) = arguments.target {
        builder = builder.with_build_target(target);
    }

    let cmd = builder.build();

    if arguments.dry_run {
        println!("{}", build_command_line(&cmd));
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

    for template in templates {
        add_file_to_project(
            &project_dir,
            template_destination(template),
            template,
            verbosity,
        )?;
    }

    if !arguments.no_git {
        git_init(project_dir, arguments.include_lfs, verbosity)?;
    }

    let _status = StatusLine::new_if(
        arguments.wait && arguments.quit && !verbosity.is_quiet(),
        "Creating",
        "project...",
    );

    execute_unity_command(cmd, arguments.wait, verbosity)?;

    Ok(())
}

/// The templates given with `--add`, each once and in order. `builder-menu` brings `builder` with
/// it. Files that Git setup writes anyway (`gitignore`, and `gitattributes` with `--lfs`) are
/// left to it.
///
/// With Git, `gitattributes` needs `--lfs`: its rules only work once Git LFS is set up, which
/// `--lfs` does.
fn templates_to_add(arguments: &NewArguments) -> anyhow::Result<Vec<UnityTemplateFile>> {
    if !arguments.no_git
        && !arguments.include_lfs
        && arguments
            .templates
            .contains(&UnityTemplateFile::GitAttributes)
    {
        bail!(
            "'--add gitattributes' needs Git LFS; use '--lfs', which sets up LFS and adds the file"
        );
    }

    let written_by_git = |template| match template {
        UnityTemplateFile::GitIgnore => !arguments.no_git,
        UnityTemplateFile::GitAttributes => arguments.include_lfs,
        UnityTemplateFile::Builder | UnityTemplateFile::BuilderMenu => false,
    };
    let mut templates = Vec::new();
    for &template in &arguments.templates {
        let required =
            (template == UnityTemplateFile::BuilderMenu).then_some(UnityTemplateFile::Builder);
        for template in required.into_iter().chain([template]) {
            if !written_by_git(template) && !templates.contains(&template) {
                templates.push(template);
            }
        }
    }
    Ok(templates)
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
    use UnityTemplateFile::{Builder, BuilderMenu, GitAttributes, GitIgnore};
    use clap::Parser;

    fn templates(extra: &[&str]) -> Vec<UnityTemplateFile> {
        let argv = ["ucom", "new", "Game", "-u", "2022.3"].iter().chain(extra);
        let Some(Command::New(arguments)) = Cli::try_parse_from(argv).unwrap().command else {
            panic!("not parsed as a new command");
        };
        templates_to_add(&arguments).unwrap()
    }

    #[test]
    fn builder_menu_brings_the_builder_and_each_template_is_added_once() {
        assert_eq!(
            templates(&[
                "--add",
                "builder-menu",
                "--add",
                "builder",
                "--add",
                "builder-menu"
            ]),
            [Builder, BuilderMenu]
        );
    }

    #[test]
    fn git_files_are_left_to_git_setup() {
        assert_eq!(templates(&["--add", "gitignore"]), []);
        assert_eq!(templates(&["--lfs", "--add", "gitattributes"]), []);
        assert_eq!(templates(&["--no-git", "--add", "gitignore"]), [GitIgnore]);
        assert_eq!(
            templates(&["--no-git", "--add", "gitattributes"]),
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
        let error = templates_to_add(&arguments).unwrap_err().to_string();
        assert!(error.contains("--lfs"), "{error}");
    }
}
