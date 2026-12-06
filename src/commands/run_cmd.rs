use crate::cli_run::RunArguments;
use crate::commands::unity_command_builder::UnityCommandBuilder;
use crate::commands::unity_command_builder::execute_unity_command;
use crate::unity::installations::Installations;
use crate::utils::spawn_cmd::build_command_line;

/// Runs the Unity Editor with the given arguments.
pub fn run_unity(arguments: RunArguments) -> anyhow::Result<()> {
    let verbosity = arguments.output.verbosity();
    let unity_version = Installations::latest_installed_version(Some(&arguments.version_pattern))?;
    let editor_exe = unity_version.editor_executable_path()?;

    let run_command = UnityCommandBuilder::new(editor_exe)
        .add_args(arguments.args.unwrap_or_default())
        .build();

    if arguments.dry_run {
        println!("{}", build_command_line(&run_command));
        return Ok(());
    }

    if !verbosity.is_quiet() {
        println!("Run Unity {unity_version}");
    }

    execute_unity_command(run_command, arguments.wait, verbosity)
}
