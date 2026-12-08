# Unity Commander

Command-line interface for Unity projects, written in Rust.

## What It Is

`ucom` provides command-line access to Unity project operations that would typically require Unity Hub or manual editor
interaction. It handles project creation, builds, tests, and Unity version management from the terminal.

## Why Use It

- **Automation** - Script builds and tests for CI/CD pipelines without GUI interaction
- **Speed** - Build via open editor using IPC instead of waiting for batch mode startup
- **Developer workflow** - Cargo/dotnet-style CLI for Unity developers who prefer terminal tools
- **Less Hub dependency** - Manage Unity versions and projects without running Unity Hub

## Installation

Requires [Rust](https://www.rust-lang.org) v1.85.0+

```bash
cargo install --git https://github.com/wazedde/ucom
```

Or build from source:

```bash
git clone https://github.com/wazedde/ucom
cd ucom
cargo build --release
```

## Quick Reference

### Project Management

```bash
ucom new ~/Projects/MyGame -u 2022.3               # Create new project
ucom new MyGame -u 6000.6 --template universal-3d  # Create from a Unity project template
ucom new -u 6000.6 --template                      # List the templates for a Unity version
ucom editor templates                              # List the templates for the newest of each installed Unity series
ucom open                                          # Open current project
ucom open -t ios                                   # Open with iOS target
ucom open --profile "iOS Release"                  # Open with a build profile active (Unity 6)
ucom open --upgrade                                # Open and upgrade to latest matching major.minor
ucom open --upgrade=6000.2                         # Open and upgrade to specific version
ucom info                                          # Show project info, build target and build profiles
ucom updates                                       # Check for Unity updates
```

### Building

```bash
ucom build webgl                                   # Build for WebGL
ucom build webgl -p ~/Projects/MyGame              # Build another project
ucom build android -d                              # Development build
ucom build ios --mode editor-quit                  # Build in editor, then quit
ucom build android --force                         # Allow platform switch in open editor
ucom build --profile "iOS Release"                 # Build with a build profile (Unity 6)
```

### Testing

```bash
ucom test editmode                                 # Run EditMode tests
ucom test playmode                                 # Run PlayMode tests
ucom test android                                  # Run on Android
ucom test playmode --categories "!Slow;UI"         # Filter by category
ucom test playmode --profile "iOS Release"         # With a build profile's platform and defines
```

### Unity Version Management

```bash
ucom list                                          # List installed versions and their platforms
ucom list --status                                 # Check installed versions for updates
ucom list --latest                                 # Show latest releases
ucom list --available -u '2022.3.*'                # Show all 2022.3 releases
ucom install 2022.3.5f1                            # Install specific version
ucom install 2022.3                                # Install latest 2022.3 release
ucom install                                       # Install the project's Unity version
ucom install --latest                              # Install the newest release in the project's major.minor
ucom install 2022.3 -y                             # Install without asking (needed in scripts)
ucom install 2022.3 --module android --module ios  # Add modules to the newest installed 2022.3
ucom install 2022.3 --module                       # List its modules
```

### Version Patterns

Commands that take a Unity version (`new -u`, `run -u`, `list -u`, `install`, `open --upgrade=`) accept a full version
or a pattern. A pattern selects the latest matching version, or filters the list for `list`.

| Pattern      | Matches                                                  |
|--------------|----------------------------------------------------------|
| `2022.3.5f1` | Exactly 2022.3.5f1                                       |
| `2022.3.5`   | 2022.3.5 with any build (`f1`, `f2`, ...), not 2022.3.50 |
| `2022.3`     | Any 2022.3 release                                       |
| `2022.3.62f` | 2022.3.62 final builds (`f1`, `f2`, ...)                 |
| `2022.3.*`   | Any 2022.3 release (same as `2022.3`)                    |
| `2022.3.6*`  | 2022.3.6 and 2022.3.60 to 2022.3.69                      |
| `202*`       | Any 2020 to 2029 release                                 |

Each number must match as a whole: `2022.3.1` does not match `2022.3.10f1`, and `202` does not match `2022`. Use `*` to
match any digits, or `*`/`x` as a whole component to match any value. Quote patterns that contain `*` so the shell does
not expand them.

### Helper Scripts

```bash
ucom add builder                                   # Add build script (required for builds)
ucom add gitignore                                 # Add Unity .gitignore
ucom add gitattributes                             # Add Git LFS attributes
```

## Building with Open Editor

When a project is open in Unity, `ucom build` automatically detects this and uses file-based IPC instead of launching
batch mode. This is faster and doesn't interrupt your workflow.

Requirements:

- Run `ucom add builder` to install the required script
- After updating ucom, run `ucom add builder --force` to update the script in your project

Flags:

- `-f, --force` - Allow switching the platform or build profile and exiting Play Mode, and wait for script compilation
- `--pre-build-args` - Set as the `UCOM_PRE_BUILD_ARGS` environment variable while the build runs, as in batch builds;
  without it, or with an empty value, the variable is not set
- `--dry-run` - Show the command that would be sent to the editor, without building
- `--clean` - Clean the output directory after a successful build
- `-q, --quiet` - Hide ucom's progress and informational messages; results and errors are still shown

Not applicable when building via the open editor:

- `--inject` - The build runs in the open editor, which needs the persistent build script
- `--mode` - Leave it out, or use `editor`: the other modes cannot be honoured by the open editor (it does not quit,
  and Unity cannot open the project a second time in batch mode), so ucom refuses them and builds nothing
- Extra Unity arguments after `--` - Not supported over IPC; ucom prints a warning when they are set

### What Happens in the Editor

`UnityBuilder.cs` contains a command watcher that starts when the editor loads the project's scripts. `ucom build`
writes a build command to `Temp/ucom-commands/`; the watcher checks for commands about once a second, also while Unity
is in the background, and writes the result to `Temp/ucom-results/`. Both folders are in `Temp/`, so they are not
part of the project and Unity removes them when it quits.

The build itself runs as a build from the Build Settings window does: on the editor's main thread, with Unity's
progress bar, for the scenes that are enabled in the Build Settings and with the project's Player Settings. The editor
cannot be used until the build has finished. The build log (`--log-file`) is a copy of everything the editor logs
for the build, so the Console and `Editor.log` show the build too.

Before building, the watcher checks the editor's state. Without `--force`, a build is refused when the editor is in
Play Mode, is compiling scripts, or is set to another platform or build profile. With `--force`, the watcher:

1. Exits Play Mode, and waits until it has exited
2. Waits until script compilation has finished
3. Switches to the build's platform or build profile, and waits until the editor has recompiled and reloaded its
   scripts for it
4. Builds

Because the build waits for the reload, build callbacks (`IPreprocessBuildWithReport` and the like) run with code
compiled for the new platform, so `#if UNITY_ANDROID` and similar blocks behave as they do in a batch build. The editor stays on the new platform after the build.

Good to know:

- Builds run one at a time: a second `ucom build` waits until the editor has finished the first
- Ctrl+C before the editor has started the build cancels it; a build that has started finishes in the editor
- The watcher only runs once Unity has compiled `UnityBuilder.cs`. After `ucom add builder` (or `--force` to update
  it), switch to Unity so it compiles the script; while the project has compile errors, Unity keeps running the
  previously compiled scripts. Until the watcher runs, or while a dialog in the editor is waiting for an answer,
  `ucom build` waits; it has no timeout, because builds can take a long time

## Build Profiles

In Unity 6 and newer, `build`, `test` and `open` take `--profile <NAME|PATH>` instead of a platform: a profile's
name or asset file name (case ignored), or its path in the project. Profiles can be anywhere in `Assets`; `ucom info`
lists them and shows which one is active.

- `build` uses the whole profile: its platform, scenes, scripting defines, player settings and development setting. A
  development profile builds into `Builds/Debug`
- `test` uses the profile's platform and scripting defines. For player tests the Unity Test Framework builds the
  player its own way, without the profile's scenes and player settings; the profile's platform must match the test
  platform
- `open` opens the project with the profile active

Unity keeps a profile active after the command, as it keeps a platform switch. A command without `--profile` (for
`open`, only with `-t`) would then run with that profile's platform and scripting defines, so ucom refuses it.
`-f, --force` deactivates the profile first: in a Unity run of its own, or, for a build in an open editor, in that
editor. `test` and `open` cannot deactivate a profile while the project is open in the editor.

## Build Options

### Platforms

`webgl`, `android`, `ios`, `win32`, `win64`, `macos`, `linux64`

### Output

While Unity builds, ucom shows the stage Unity is in, what it is doing (compiling C#, IL2CPP, C++, shaders with their
pass and variant count) and how long the stage has run. Errors are printed as soon as Unity logs them, and the build
report ends with the slowest stages. When the output is not a terminal, each stage is printed on a line of its own.
Use `-v` to see Unity's log instead; it is always kept in the log file.

### Modes

- `batch` - Headless, quit after build (default)
- `batch-nogfx` - Headless without graphics
- `editor-quit` - GUI build, quit after
- `editor` - GUI build, stay open: ucom ends when the build has finished and leaves the editor open; Ctrl+C stops
  waiting without closing the editor. The editor writes its own log (`Logs/Editor.log`), as when opened any other way;
  the build log is a copy of it, so later builds in that editor work as in any open editor. Because the editor stays open for later builds,
  this mode needs the build script installed in the project (`ucom add builder`, or `--inject persistent`)

In every mode, and in an open editor, the build script writes the build's result to a file when it has finished.
The result decides the outcome, not Unity's exit code. If Unity exits without a result, for example because the
project's scripts do not compile in batch mode, ucom reports the errors from Unity's log. With a window (`editor`,
`editor-quit`), Unity opens a project whose scripts do not compile in Safe Mode instead, and does not build; ucom then
waits until you close the editor.

### Common Flags

- `-d, --development` - Development build
- `--run` - Run after build
- `--show` - Open output folder
- `--allow-debugging` - Enable remote debugging
- `--profiling` - Enable profiler
- `--clean-cache` - Discard Unity's build cache and rebuild scripts and player data (`-O CleanBuildCache`); imported
  assets are kept
- `-o, --output <DIR>` - Custom output path
- Without `-o`, builds go to `Builds/Release/<target>`, or `Builds/Debug/<target>` for a development build

### Build Options

Use `-O, --options` to set Unity BuildOptions:

```bash
ucom build webgl -O Development,AllowDebugging
```

Available options: `Development`, `AllowDebugging`, `ConnectWithProfiler`, `ShowBuiltPlayer`, `AutoRunPlayer`,
`CleanBuildCache`, `StrictMode`, `DetailedBuildReport`, and more. See `ucom help build` for complete list.

## Testing Options

### Platforms

`editmode`, `playmode`, `webgl`, `android`, `ios`, `win32`, `win64`, `macos`, `linux64`

### Filtering

```bash
--categories "Integration;UI"                      # Include categories
--categories "!Slow"                               # Exclude category
--tests "MyClass.MyTest"                           # Filter by name (regex supported)
--assemblies "MyTests"                             # Filter by assembly (without .dll)
```

### Flags

- `--results <classes|all|errors|none>` - Result detail: totals per test class and the tests that did not pass (default),
  every test with its time, only the tests that did not pass, or only the result of the run
- `--show-categories`, `--show-assemblies` - After the run, list the categories or assemblies of the tests in it
- `--mode <batch|editor>` - `editor` runs with a window and graphics (dialogs can interrupt the run)
- `-t, --target <PLATFORM>` - Override build target
- `--profile <NAME|PATH>` - Run with a build profile instead (see [Build Profiles](#build-profiles))
- `-f, --force` - Deactivate a build profile left active in the project before the run

## Common Options

These work with every command, before or after the command name:

- `--color <auto|always|never>` - When to use colour (see `NO_COLOR` and `CLICOLOR_FORCE` below)

These work after the name of a command they apply to:

- `-q, --quiet` - Hide ucom's progress and informational messages; results and errors are still shown
  (`build`, `test`, `open`, `new`, `run`, `info`, `add`)
- `-v, --verbose` - Show more detail: the Unity command line that ucom runs, and Unity's own log instead of the
  progress of builds and test runs (`build`, `test`, `open`, `new`, `run`)

## Environment Variables

- `UCOM_EDITOR_DIR` - Override Unity editor installation path
- `UCOM_PACKAGE_LEVEL` - Package info detail level (none, custom, registry, all)
- `NO_COLOR` - Non-empty: no colour with `--color auto` (the default)
- `CLICOLOR_FORCE` - Non-empty: colour also in pipes and files with `--color auto`; `NO_COLOR` still wins

`--color always` and `--color never` override both variables.

## Additional Commands

### Run

Execute Unity with custom arguments:

```bash
ucom run -u 2022.3 -- -createProject ~/path/to/project -quit
```

### Cache

```bash
ucom cache clear                                   # Clear cached release data
ucom cache list                                    # List cached files
```

Project templates that ucom downloads stay in the cache until it is cleared.

Release data and release notes are cached and refreshed after one hour. Use `ucom list --refresh` to force a full refresh of
the release data. A cache file that cannot be parsed is discarded and downloaded again when needed. If the cache
directory is not writable, ucom continues without caching and prints a warning; only a template that must be downloaded
needs the cache.

## Build Script Templates

Every build runs `UnityBuilder.cs`. If the project does not have it, the `build` command injects it. Control this
behavior with `--inject`:

- `auto` (default) - Inject temporarily, remove after build
- `persistent` - Inject and leave in project

## Shell Completions

`ucom completions <SHELL>` prints a completion script for `bash`, `zsh`, `fish`, `powershell` or `elvish`.
Write it to where your shell loads completions, and run it again after updating ucom:

```bash
# bash
ucom completions bash > ~/.local/share/bash-completion/completions/ucom

# zsh: ~/.zfunc must be in fpath before compinit runs (fpath+=~/.zfunc in ~/.zshrc)
ucom completions zsh > ~/.zfunc/_ucom

# fish
ucom completions fish > ~/.config/fish/completions/ucom.fish
```

PowerShell: add `ucom completions powershell | Out-String | Invoke-Expression` to your `$PROFILE`.
Elvish: add `eval (ucom completions elvish | slurp)` to `~/.config/elvish/rc.elv`.

The fish script completes commands and options, but not the values of positional arguments such as
the platform in `ucom build`.

## Command Aliases

Most commands have short aliases:

- `ucom o` = `ucom open`
- `ucom b` = `ucom build`
- `ucom t` = `ucom test`
- `ucom ls` = `ucom list` = `ucom editor list`
- `ucom i` = `ucom install` = `ucom editor install`
- `ucom u` = `ucom updates`
- `ucom r` = `ucom run`

## Limitations

- macOS and Windows only
- Unity must be in default location or set via `UCOM_EDITOR_DIR`
- Project templates (`new --template`, `editor templates`) require Unity 6 or newer
- Git required for `ucom new` with version control
- iOS builds export Xcode project but don't compile it
- Editor IPC builds require `UnityBuilder.cs` in project
- The build script (`UnityBuilder.cs`) requires Unity 2021.3 or newer; `build`, `add builder` and `new --add builder` refuse
  older versions
- A `UnityBuilder.cs` in the project that is older than ucom's must be updated (`ucom add builder --force`) before ucom
  builds with it

## Help

Run `ucom help` or `ucom help <command>` for detailed usage information.
