//! The build to run, derived once from the command line arguments and shared by batch builds and
//! builds through an open editor.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, anyhow, bail};
use clap::ValueEnum;
use path_absolutize::Absolutize;

use crate::cli::Verbosity;
use crate::cli_build::{BuildArguments, BuildMode, BuildOptions, BuildScriptTarget};
use crate::cli_platform::Platform;
use crate::commands::unity_command_builder::UnityCommandBuilder;
use crate::unity::ProjectPath;
use crate::unity::build_profile::BuildProfile;
use crate::utils::path_ext::PlatformConsistentPathExt;

/// The method of the builder script (`UnityBuilder.cs`) that builds in a new Unity process.
const BUILD_FUNCTION: &str = "Ucom.UnityBuilder.Build";

/// Combined `UnityEditor.BuildOptions` flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct BuildOptionFlags(i32);

impl BuildOptionFlags {
    /// Returns the flags as the integer value of `UnityEditor.BuildOptions`.
    pub(super) const fn bits(self) -> i32 {
        self.0
    }

    /// Returns true if no flags are set.
    pub(super) const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns true if `option` is set. `BuildOptions::None` is never set.
    pub(super) const fn contains(self, option: BuildOptions) -> bool {
        let bits = option as i32;
        bits != 0 && self.0 & bits == bits
    }
}

impl FromIterator<BuildOptions> for BuildOptionFlags {
    fn from_iter<I: IntoIterator<Item = BuildOptions>>(options: I) -> Self {
        Self(options.into_iter().fold(0, |flags, o| flags | o as i32))
    }
}

/// A validated build: the command line arguments, plus the values derived from them once.
#[derive(Debug)]
pub(super) struct BuildPlan<'a> {
    pub(super) args: &'a BuildArguments,
    pub(super) output_path: PathBuf,
    pub(super) log_path: PathBuf,
    /// The log file a new Unity process writes to. The build log, except for Unity that keeps
    /// running (`--mode editor`): that writes the project's editor log, as an editor opened any
    /// other way does, and ucom copies it to the build log. Otherwise the editor's log for the
    /// rest of its session would be the build log, which later builds replace.
    pub(super) unity_log_path: PathBuf,
    pub(super) options: BuildOptionFlags,
    pub(super) verbosity: Verbosity,
    /// How ucom starts Unity for the build: `--mode`, or `batch`.
    pub(super) mode: BuildMode,
    /// The platform: PLATFORM, or the platform of the build profile.
    pub(super) target: Platform,
    /// The build profile that `--profile` names.
    pub(super) profile: Option<BuildProfile>,
    script_target: BuildScriptTarget,
}

impl<'a> BuildPlan<'a> {
    /// Creates the plan for building `project` with the given arguments, and the build profile
    /// that `--profile` names.
    pub(super) fn new(
        args: &'a BuildArguments,
        project: &ProjectPath,
        profile: Option<BuildProfile>,
    ) -> anyhow::Result<Self> {
        let target = match &profile {
            Some(p) => p.build_target.platform().ok_or_else(|| {
                anyhow!(
                    "ucom cannot build for {} (build profile '{}')",
                    p.build_target,
                    p.name
                )
            })?,
            None => args.target.context("No platform or build profile given")?,
        };
        let options = option_flags(args);
        let log_path = resolve_log_path(args.log_file.as_deref(), target, project)?;
        let mode = args.mode.unwrap_or(BuildMode::Batch);
        let script_target = target
            .build_script_target()
            .ok_or_else(|| anyhow!("ucom cannot build for {target}"))?;
        let development = options.contains(BuildOptions::Development)
            || profile.as_ref().is_some_and(|p| p.development);
        Ok(Self {
            args,
            output_path: resolve_output_path(
                args.build_path.as_deref(),
                development,
                target,
                project,
            )?,
            log_path: log_path.clone(),
            unity_log_path: if mode.keeps_running() {
                project.join("Logs").join("Editor.log")
            } else {
                log_path
            },
            options,
            verbosity: args.output.verbosity(),
            mode,
            target,
            profile,
            script_target,
        })
    }

    /// Returns an error if `--mode` asks for something that a build in the open editor cannot
    /// do: quitting Unity afterwards (`editor-quit`), or batch mode.
    pub(super) fn ensure_open_editor_allows_mode(&self) -> anyhow::Result<()> {
        match self.args.mode {
            None | Some(BuildMode::Editor) => Ok(()),
            Some(mode) => {
                let name = mode
                    .to_possible_value()
                    .map(|v| v.get_name().to_owned())
                    .unwrap_or_default();
                bail!(
                    "The project is open in the Unity editor, so it cannot be built with --mode \
                     {name}. Close the editor, or leave out --mode to build in the open editor."
                )
            }
        }
    }

    /// Returns an error if the build uses a build profile, which a build in the open editor cannot
    /// do yet.
    pub(super) fn ensure_open_editor_allows_profile(&self) -> anyhow::Result<()> {
        if self.profile.is_some() {
            bail!(
                "Building with --profile in the open Unity editor is not supported yet. Close the \
                 editor to build in a new Unity process."
            );
        }
        Ok(())
    }

    /// Returns the build target as the name of `UnityEditor.BuildTarget`.
    pub(super) const fn script_target(&self) -> BuildScriptTarget {
        self.script_target
    }

    /// Returns the additional arguments for the Unity process.
    pub(super) fn unity_args(&self) -> &[String] {
        self.args.args.as_deref().unwrap_or_default()
    }

    /// Returns the command that builds the project in a new Unity process. The builder script
    /// writes the build's result to `result_file`.
    pub(super) fn batch_command(
        &self,
        project: &ProjectPath,
        editor_exe: &Path,
        result_file: &Path,
    ) -> Command {
        let mut builder = UnityCommandBuilder::new(editor_exe.to_path_buf())
            .with_project_path(project.to_path_buf());
        // A profile sets the platform too; Unity makes it active before the scripts compile.
        builder = match &self.profile {
            Some(profile) => builder.with_build_profile(&profile.path),
            None => builder.with_build_target(self.target),
        };
        builder = builder
            .with_log_file(&self.unity_log_path)
            .add_arg("-executeMethod")
            .add_arg(BUILD_FUNCTION)
            .add_arg("--ucom-result-file")
            .add_arg(result_file)
            .add_arg("--ucom-build-output")
            .add_arg(&self.output_path)
            .add_arg("--ucom-build-target")
            .add_arg(self.script_target().as_ref());

        if let Some(profile) = &self.profile {
            builder = builder
                .add_arg("--ucom-build-profile")
                .add_arg(&profile.path);
        }

        if !self.options.is_empty() {
            builder = builder
                .add_arg("--ucom-build-options")
                .add_arg(self.options.bits().to_string());
        }

        if let Some(pre_build_args) = &self.args.pre_build_args {
            builder = builder
                .add_arg("--ucom-pre-build-args")
                .add_arg(pre_build_args);
        }

        let mode = self.mode;
        builder = builder
            .batch_mode(!mode.has_window())
            .no_graphics(mode == BuildMode::BatchNoGraphics)
            .quit(!mode.keeps_running());

        builder.add_args(self.unity_args()).build()
    }
}

/// Returns the full path to the log file.
///
/// A bare file name, including the default `Build-<target>.log`, is placed in the project's
/// `Logs` directory.
fn resolve_log_path(
    log_file: Option<&Path>,
    target: Platform,
    project: &ProjectPath,
) -> anyhow::Result<PathBuf> {
    let log_file = log_file.map_or_else(|| format!("Build-{target}.log").into(), ToOwned::to_owned);

    let file_name = log_file
        .file_name()
        .ok_or_else(|| anyhow!("Invalid log file name: {}", log_file.normalized_display()))?;

    let path = if log_file == file_name {
        project.join("Logs").join(file_name)
    } else {
        log_file
    };

    Ok(path.absolutize()?.to_path_buf())
}

/// Returns the output directory for the build; by default `<project>/Builds/<Release|Debug>/<target>`,
/// with `Debug` for a development build.
fn resolve_output_path(
    build_path: Option<&Path>,
    development: bool,
    target: Platform,
    project: &ProjectPath,
) -> anyhow::Result<PathBuf> {
    let output_dir = match build_path {
        Some(path) => path.absolutize()?.into(),
        None => project
            .join("Builds")
            .join(if development { "Debug" } else { "Release" })
            .join(target.as_ref()),
    };

    if project.as_ref() == output_dir {
        bail!(
            "Output directory cannot be the same as the project directory: {}",
            project.normalized_display()
        );
    }
    Ok(output_dir)
}

/// Combines the shortcut flags (`--development`, `--run`, ...) with `--options`.
fn option_flags(args: &BuildArguments) -> BuildOptionFlags {
    let shortcuts = [
        (args.run_player, BuildOptions::AutoRunPlayer),
        (args.development_build, BuildOptions::Development),
        (args.show_built_player, BuildOptions::ShowBuiltPlayer),
        (args.allow_debugging, BuildOptions::AllowDebugging),
        (
            args.connect_with_profiler,
            BuildOptions::ConnectWithProfiler,
        ),
        (
            args.deep_profiling,
            BuildOptions::EnableDeepProfilingSupport,
        ),
        (args.connect_to_host, BuildOptions::ConnectToHost),
        (args.clean_build_cache, BuildOptions::CleanBuildCache),
    ];

    shortcuts
        .into_iter()
        .filter_map(|(set, option)| set.then_some(option))
        .chain(args.build_options.iter().copied())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::{Cli, Command as CliCommand};
    use crate::unity::build_target::UnityBuildTarget;
    use crate::utils::test_util::{TempDir, temp_project};
    use clap::Parser;

    /// A directory with the minimum ucom needs to recognise a Unity project.
    struct TestProject {
        _dir: TempDir,
        project: ProjectPath,
    }

    impl TestProject {
        fn new(label: &str) -> Self {
            let (dir, project) = temp_project(label);
            Self { _dir: dir, project }
        }

        /// Parses `ucom build <target> -p <project> <rest...>` with the real CLI and creates its plan.
        fn plan(&self, args: &[&str]) -> anyhow::Result<BuildPlan<'static>> {
            let (target, rest) = args.split_first().unwrap();
            self.parse_plan(&[target], rest, None)
        }

        /// Parses `ucom build --profile <profile.name> -p <project> <rest...>` and creates its plan
        /// with `profile`.
        fn plan_with_profile(
            &self,
            profile: BuildProfile,
            rest: &[&str],
        ) -> anyhow::Result<BuildPlan<'static>> {
            let name = profile.name.clone();
            self.parse_plan(&["--profile", &name], rest, Some(profile))
        }

        /// Parses `ucom build <leading...> -p <project> <rest...>` and creates its plan.
        fn parse_plan(
            &self,
            leading: &[&str],
            rest: &[&str],
            profile: Option<BuildProfile>,
        ) -> anyhow::Result<BuildPlan<'static>> {
            let project = self.project.to_string_lossy().into_owned();
            let argv = ["ucom", "build"]
                .into_iter()
                .chain(leading.iter().copied())
                .chain(["-p", project.as_str()])
                .chain(rest.iter().copied());
            let cli = Cli::try_parse_from(argv).unwrap();
            let Some(CliCommand::Build(build_args)) = cli.command else {
                panic!("not parsed as a build command");
            };
            // Leaked so the plan can borrow the arguments for the rest of the test.
            BuildPlan::new(Box::leak(Box::new(build_args)), &self.project, profile)
        }
    }

    fn profile(build_target: i32, development: bool) -> BuildProfile {
        BuildProfile {
            path: "Assets/Profiles/macOS Development.asset".to_string(),
            name: "macOS Development".to_string(),
            guid: Some("41ec2f6aab2e64c41ab83d56e1621811".to_string()),
            build_target: UnityBuildTarget(build_target),
            development,
        }
    }

    #[test]
    fn a_profile_sets_the_platform_and_its_development_setting_the_directory() {
        let p = TestProject::new("plan-profile-paths");
        let plan = p.plan_with_profile(profile(2, true), &[]).unwrap();

        assert_eq!(plan.target, Platform::MacOs);
        assert_eq!(
            plan.output_path,
            p.project.join("Builds").join("Debug").join("OSXUniversal")
        );
        assert_eq!(
            plan.log_path,
            p.project.join("Logs").join("Build-OSXUniversal.log")
        );

        let plan = p.plan_with_profile(profile(2, false), &[]).unwrap();
        assert_eq!(
            plan.output_path,
            p.project
                .join("Builds")
                .join("Release")
                .join("OSXUniversal")
        );
    }

    #[test]
    fn a_profile_for_a_platform_ucom_cannot_build_is_refused() {
        let p = TestProject::new("plan-profile-unsupported");
        // 31: PS4.
        let error = p
            .plan_with_profile(profile(31, false), &[])
            .unwrap_err()
            .to_string();
        assert!(error.contains("ucom cannot build for"), "{error}");
        assert!(error.contains("'macOS Development'"), "{error}");
    }

    #[test]
    fn a_platform_and_a_profile_conflict() {
        let p = TestProject::new("plan-profile-conflict");
        let project = p.project.to_string_lossy().into_owned();
        let argv = ["ucom", "build", "macos", "--profile", "x", "-p", &project];
        assert!(Cli::try_parse_from(argv).is_err());
        assert!(Cli::try_parse_from(["ucom", "build", "-p", &project]).is_err());
    }

    #[test]
    fn batch_command_with_a_profile() {
        let p = TestProject::new("plan-batch-profile");
        let plan = p.plan_with_profile(profile(2, true), &[]).unwrap();

        let command = plan.batch_command(&p.project, Path::new("Unity"), Path::new("result.json"));

        assert_eq!(
            command_args(&command),
            [
                "-projectPath",
                &path_arg(&p.project),
                "-activeBuildProfile",
                "Assets/Profiles/macOS Development.asset",
                "-logFile",
                &path_arg(&plan.log_path),
                "-batchmode",
                "-quit",
                "-executeMethod",
                "Ucom.UnityBuilder.Build",
                "--ucom-result-file",
                "result.json",
                "--ucom-build-output",
                &path_arg(&plan.output_path),
                "--ucom-build-target",
                "StandaloneOSX",
                "--ucom-build-profile",
                "Assets/Profiles/macOS Development.asset",
            ]
        );
    }

    #[test]
    fn default_paths_are_in_the_project() {
        let p = TestProject::new("plan-default-paths");
        let plan = p.plan(&["macos"]).unwrap();

        assert_eq!(
            plan.output_path,
            p.project
                .join("Builds")
                .join("Release")
                .join("OSXUniversal")
        );
        assert_eq!(
            plan.log_path,
            p.project.join("Logs").join("Build-OSXUniversal.log")
        );
    }

    #[test]
    fn development_build_and_bare_log_name_use_the_default_directories() {
        let p = TestProject::new("plan-debug-log");
        let plan = p
            .plan(&["webgl", "-d", "--log-file", "custom.log"])
            .unwrap();

        assert_eq!(
            plan.output_path,
            p.project.join("Builds").join("Debug").join("WebGL")
        );
        assert_eq!(plan.log_path, p.project.join("Logs").join("custom.log"));
    }

    #[test]
    fn development_build_option_also_selects_the_debug_directory() {
        let p = TestProject::new("plan-debug-option");
        let plan = p.plan(&["webgl", "-O", "Development"]).unwrap();

        assert_eq!(
            plan.output_path,
            p.project.join("Builds").join("Debug").join("WebGL")
        );
    }

    #[test]
    fn explicit_paths_are_used_as_given() {
        let p = TestProject::new("plan-explicit-paths");
        let out = p.project.join("out");
        let log = p.project.join("logs").join("build.log");
        let plan = p
            .plan(&[
                "win64",
                "-o",
                out.to_str().unwrap(),
                "--log-file",
                log.to_str().unwrap(),
            ])
            .unwrap();

        assert_eq!(plan.output_path, out);
        assert_eq!(plan.log_path, log);
    }

    #[test]
    fn output_path_cannot_be_the_project_directory() {
        let p = TestProject::new("plan-output-is-project");
        let project = p.project.to_string_lossy().into_owned();

        let error = p.plan(&["macos", "-o", &project]).unwrap_err().to_string();

        assert!(error.starts_with("Output directory cannot be the same as the project directory"));
    }

    #[test]
    fn option_flags_combine_shortcuts_and_build_options() {
        let p = TestProject::new("plan-options");
        let plan = p
            .plan(&["macos", "-d", "--run", "-O", "AllowDebugging,None"])
            .unwrap();

        assert!(plan.options.contains(BuildOptions::Development));
        assert!(plan.options.contains(BuildOptions::AutoRunPlayer));
        assert!(plan.options.contains(BuildOptions::AllowDebugging));
        assert!(!plan.options.contains(BuildOptions::ShowBuiltPlayer));
        assert!(!plan.options.contains(BuildOptions::None));
        assert_eq!(plan.options.bits(), 1 | 4 | 0x200);
    }

    #[test]
    fn clean_cache_sets_the_clean_build_cache_option() {
        let p = TestProject::new("plan-clean-cache");
        let plan = p.plan(&["macos", "--clean-cache"]).unwrap();
        assert_eq!(plan.options.bits(), 0x80);
    }

    #[test]
    fn build_options_can_be_repeated_and_come_before_the_project() {
        let p = TestProject::new("plan-options-repeated");
        let project = p.project.to_string_lossy().into_owned();
        let argv = [
            "ucom",
            "build",
            "macos",
            "-O",
            "Development",
            "-O",
            "AllowDebugging",
            "-p",
            &project,
        ];
        let Some(CliCommand::Build(args)) = Cli::try_parse_from(argv).unwrap().command else {
            panic!("not parsed as a build command");
        };
        let plan = BuildPlan::new(&args, &p.project, None).unwrap();

        assert_eq!(plan.options.bits(), 1 | 0x200);
    }

    #[test]
    fn build_option_values_are_the_unity_names() {
        use clap::ValueEnum;

        for option in BuildOptions::value_variants() {
            let value = option.to_possible_value().unwrap();
            assert_eq!(value.get_name(), format!("{option:?}"));
        }
    }

    /// Converts a variant name to kebab case the way clap's default renaming does
    /// (`CompressWithLz4HC` to `compress-with-lz4-hc`).
    fn kebab_case(name: &str) -> String {
        let chars: Vec<char> = name.chars().collect();
        let mut kebab = String::new();
        for (i, &c) in chars.iter().enumerate() {
            if c.is_uppercase() && i > 0 {
                let previous = chars[i - 1];
                let next_is_lower = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
                if previous.is_lowercase()
                    || previous.is_ascii_digit()
                    || (previous.is_uppercase() && next_is_lower)
                {
                    kebab.push('-');
                }
            }
            kebab.extend(c.to_lowercase());
        }
        kebab
    }

    #[test]
    fn every_build_option_accepts_its_kebab_case_name() {
        use clap::ValueEnum;

        // Case is ignored, as '--options' does, so one-word names need no alias.
        assert_eq!(kebab_case("CompressWithLz4HC"), "compress-with-lz4-hc");
        for option in BuildOptions::value_variants() {
            let kebab = kebab_case(&format!("{option:?}"));
            assert_eq!(
                BuildOptions::from_str(&kebab, true).ok(),
                Some(*option),
                "no alias {kebab:?} for {option:?}"
            );
        }
    }

    /// Returns the arguments of `command`, without the program.
    fn command_args(command: &Command) -> Vec<String> {
        command
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    fn path_arg(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn batch_command_for_defaults() {
        let p = TestProject::new("plan-batch-default");
        let plan = p.plan(&["macos"]).unwrap();

        let command = plan.batch_command(&p.project, Path::new("Unity"), Path::new("result.json"));

        assert_eq!(command.get_program(), "Unity");
        assert_eq!(
            command_args(&command),
            [
                "-projectPath",
                &path_arg(&p.project),
                "-buildTarget",
                "OSXUniversal",
                "-logFile",
                &path_arg(&plan.log_path),
                "-batchmode",
                "-quit",
                "-executeMethod",
                "Ucom.UnityBuilder.Build",
                "--ucom-result-file",
                "result.json",
                "--ucom-build-output",
                &path_arg(&plan.output_path),
                "--ucom-build-target",
                "StandaloneOSX",
            ]
        );
    }

    #[test]
    fn batch_command_with_options_and_extra_arguments() {
        let p = TestProject::new("plan-batch-options");
        let plan = p
            .plan(&[
                "android",
                "-d",
                "--pre-build-args",
                "v1.2",
                "--mode",
                "batch-nogfx",
                "--",
                "-extraFlag",
            ])
            .unwrap();

        let command = plan.batch_command(&p.project, Path::new("Unity"), Path::new("result.json"));

        assert_eq!(
            command_args(&command),
            [
                "-projectPath",
                &path_arg(&p.project),
                "-buildTarget",
                "Android",
                "-logFile",
                &path_arg(&plan.log_path),
                "-batchmode",
                "-nographics",
                "-quit",
                "-executeMethod",
                "Ucom.UnityBuilder.Build",
                "--ucom-result-file",
                "result.json",
                "--ucom-build-output",
                &path_arg(&plan.output_path),
                "--ucom-build-target",
                "Android",
                "--ucom-build-options",
                "1",
                "--ucom-pre-build-args",
                "v1.2",
                "-extraFlag",
            ]
        );
    }

    #[test]
    fn editor_mode_does_not_add_batch_flags() {
        let p = TestProject::new("plan-editor-mode");
        let plan = p.plan(&["macos", "--mode", "editor"]).unwrap();

        let args = command_args(&plan.batch_command(
            &p.project,
            Path::new("Unity"),
            Path::new("result.json"),
        ));

        assert!(!args.iter().any(|a| a == "-batchmode" || a == "-quit"));
        // The editor stays open, so it writes its own log, not the build log.
        let editor_log = p.project.join("Logs").join("Editor.log");
        assert_eq!(plan.unity_log_path, editor_log);
        assert!(args.contains(&path_arg(&editor_log)));

        let plan = p.plan(&["macos", "--mode", "editor-quit"]).unwrap();
        assert_eq!(plan.unity_log_path, plan.log_path);
        let args =
            command_args(&plan.batch_command(&p.project, Path::new("Unity"), Path::new("r")));
        assert!(args.iter().any(|a| a == "-quit"));
        assert!(!args.iter().any(|a| a == "-batchmode"));
    }

    #[test]
    fn the_open_editor_accepts_only_no_mode_or_editor() {
        let p = TestProject::new("plan-open-editor-mode");
        let allows = |args: &[&str]| {
            p.plan(args)
                .unwrap()
                .ensure_open_editor_allows_mode()
                .is_ok()
        };

        assert!(allows(&["macos"]));
        assert!(allows(&["macos", "--mode", "editor"]));
        assert!(!allows(&["macos", "--mode", "batch"]));
        assert!(!allows(&["macos", "--mode", "batch-nogfx"]));
        let error = p
            .plan(&["macos", "--mode", "editor-quit"])
            .unwrap()
            .ensure_open_editor_allows_mode()
            .unwrap_err()
            .to_string();
        assert!(error.contains("--mode editor-quit"), "{error}");
    }

    #[test]
    fn no_mode_is_batch() {
        let p = TestProject::new("plan-default-mode");
        assert_eq!(p.plan(&["macos"]).unwrap().mode, BuildMode::Batch);
    }
}
