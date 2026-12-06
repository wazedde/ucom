//! Progress of a build, read from Unity's log while Unity writes it: the stage Unity reports,
//! what it is doing in that stage, and errors as they appear.

use std::fmt::{self, Display, Formatter, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use super::build_log::{BUILDER_ERROR_PREFIX, line_is_build_error, same_error};
use crate::cli::Verbosity;
use crate::cli_build::BuildMode;
use crate::style_definitions::{Styled, Tone};
use crate::utils::native_progress::{NativeProgressBar, NativeProgressState};
use crate::utils::spawn_cmd::{EchoLog, LogSink};
use crate::utils::status_line::{Indented, StatusLine, print_line, print_status};

/// The stage before Unity reports one: starting, importing and compiling scripts.
const STARTING: &str = "Starting Unity";

/// The stage of a build in an open editor before the editor starts building.
const WAITING_FOR_EDITOR: &str = "Waiting for the editor";

/// Stages of a build in Unity with a window, from the lines Unity logs as it starts them.
const SWITCHING_PLATFORM: &str = "Switching platform";
const SWITCHING_PROFILE: &str = "Switching build profile";
const BUILDING_PLAYER: &str = "Building player";

/// How long the name of the last finished step is shown when no other step follows.
const STALE_STEP: Duration = Duration::from_secs(3);

/// Stages that took less than this are not listed among the slowest.
const SLOW_STAGE: Duration = Duration::from_secs(5);

/// Shows the progress of a build: a status line with the stage and the current step, the
/// terminal's progress indicator while Unity counts its steps, and each new error line. When
/// stdout is not a terminal, each stage is printed on a line of its own instead.
pub struct BuildProgress {
    /// Where the build runs, which decides what its log shows.
    build_in: BuildIn,
    stage: Option<String>,
    stage_started: Instant,
    /// How long each finished stage took, in the order they ran.
    stage_times: Vec<(String, Duration)>,
    /// The last finished step of the build graph Unity is running, and when it was logged.
    step: Option<(Step, Instant)>,
    /// What Unity started doing outside the build graph.
    activity: Option<Activity>,
    print_stages: bool,
    /// The errors printed so far, without the builder's prefix.
    errors: Vec<String>,
    status: StatusLine,
    indicator: NativeProgressBar,
}

/// What a build showed while it ran.
pub struct BuildSummary {
    pub stage_times: StageTimes,
    /// The errors printed while Unity built.
    pub errors: Vec<String>,
}

impl BuildProgress {
    /// Starts showing progress for a build. The status line is shown on a terminal; stages are
    /// printed on their own lines elsewhere, unless `quiet`.
    fn new(quiet: bool, build_in: BuildIn) -> Self {
        let status = StatusLine::new("Building", build_in.first_stage());
        Self {
            build_in,
            stage: None,
            stage_started: Instant::now(),
            stage_times: Vec::new(),
            step: None,
            activity: None,
            print_stages: !quiet && !status.is_shown(),
            errors: Vec::new(),
            status,
            indicator: NativeProgressBar::with_state(NativeProgressState::Indeterminate),
        }
    }

    /// Takes in one log line. Adds a line to print to `printed`.
    fn line(&mut self, line: &str, printed: &mut String) {
        let parsed = if self.build_in.has_window() {
            window_stage(line)
                .map(LogLine::Stage)
                .or_else(|| parse_line(line))
        } else {
            parse_line(line)
        };
        match parsed {
            Some(LogLine::Stage(stage)) => self.enter_stage(stage, printed),
            Some(LogLine::Step(step)) => {
                self.step = Some((step, Instant::now()));
                self.activity = None;
            }
            Some(LogLine::Importing(asset)) => {
                self.step = None;
                self.activity = Some(Activity::Importing(asset.to_owned()));
            }
            Some(LogLine::Shader { name, pass }) => {
                self.step = None;
                self.activity = Some(Activity::Shader {
                    name: name.to_owned(),
                    pass: pass.to_owned(),
                    variants: None,
                });
            }
            Some(LogLine::Variants(count)) => {
                if let Some(Activity::Shader { variants, .. }) = &mut self.activity {
                    *variants = Some(count);
                }
            }
            Some(LogLine::Error(error)) => {
                // Unity's own error line and the builder's copy of it are printed once.
                if !self.errors.iter().any(|e| same_error(e, error)) {
                    let _ = writeln!(printed, "{}", error.tone(Tone::Error));
                    self.errors.push(error.to_owned());
                }
            }
            None => {}
        }
    }

    /// Starts `stage`, and adds a line to print to `printed` if stages are printed. Unity can
    /// report the stage it is in again; that continues the stage.
    fn enter_stage(&mut self, stage: &str, printed: &mut String) {
        if self.stage.as_deref() == Some(stage) {
            return;
        }
        // A stage Unity returns to has an entry in `stage_times`: it was printed.
        if self.print_stages && !self.stage_times.iter().any(|(n, _)| n == stage) {
            let _ = writeln!(printed, "{}", Indented(stage));
        }
        self.end_stage(Instant::now());
        self.stage = Some(stage.to_owned());
        self.step = None;
        self.activity = None;
    }

    /// Ends the current stage at `now`, and notes how long it took.
    fn end_stage(&mut self, now: Instant) {
        let name = self.stage.as_deref().unwrap_or(self.build_in.first_stage());
        let took = now.saturating_duration_since(self.stage_started);
        match self.stage_times.iter_mut().find(|(n, _)| n == name) {
            Some((_, total)) => *total += took,
            None => self.stage_times.push((name.to_owned(), took)),
        }
        self.stage_started = now;
    }

    /// Stops showing progress, and returns what was shown.
    pub fn finish(mut self) -> BuildSummary {
        self.end_stage(Instant::now());
        BuildSummary {
            stage_times: StageTimes(self.stage_times),
            errors: self.errors,
        }
    }

    /// The status line at `now`: the stage, the step count and what Unity is doing, then how
    /// long the stage has run. The end of the line is kept when it is cut to the terminal width.
    fn status_message(&self, now: Instant) -> String {
        let mut msg = self
            .stage
            .as_deref()
            .unwrap_or(self.build_in.first_stage())
            .to_owned();
        if let Some((step, logged)) = &self.step {
            // Unity can add steps while it runs without logging a new total.
            if step.done <= step.total {
                let _ = write!(msg, " [{}/{}]", step.done, step.total);
            } else {
                let _ = write!(msg, " [{}]", step.done);
            }
            // Unity logs a step once it has finished. When no step has followed for a while,
            // Unity is doing something else, so the name would mislead.
            if let Some(name) = &step.name
                && now.saturating_duration_since(*logged) < STALE_STEP
            {
                let _ = write!(msg, " {name}");
            }
        }
        if let Some(activity) = &self.activity {
            let _ = write!(msg, " {activity}");
        }
        let elapsed = now.saturating_duration_since(self.stage_started);
        if elapsed >= Duration::from_secs(1) {
            let _ = write!(msg, " ({})", Elapsed(elapsed));
        }
        msg
    }

    /// Redraws the status line and the progress indicator; both skip what did not change.
    fn redraw(&mut self) {
        if self.status.is_shown() {
            self.status.update(self.status_message(Instant::now()));
        }
        self.indicator.update(match self.percent() {
            Some(p) => NativeProgressState::Determinate(p),
            None => NativeProgressState::Indeterminate,
        });
    }

    /// The share of steps done; none once the count has passed the total, which is then unknown.
    fn percent(&self) -> Option<u8> {
        let step = self
            .step
            .as_ref()
            .map(|(s, _)| s)
            .filter(|s| s.total > 0 && s.done <= s.total)?;
        Some((u64::from(step.done) * 100 / u64::from(step.total)) as u8)
    }
}

impl LogSink for BuildProgress {
    /// Takes in the lines of one read, then prints and redraws once.
    fn text(&mut self, text: &str) {
        let mut printed = String::new();
        for line in text.lines() {
            self.line(line, &mut printed);
        }
        if !printed.is_empty() {
            print_line(printed.trim_end_matches('\n'));
        }
        self.redraw();
    }

    /// Keeps the elapsed time moving while Unity logs nothing, as during a Gradle build.
    fn idle(&mut self) {
        self.redraw();
    }
}

/// What Unity is doing outside the build graph.
enum Activity {
    Importing(String),
    /// A shader pass, with its number of variants once Unity has logged it.
    Shader {
        name: String,
        pass: String,
        variants: Option<u32>,
    },
}

impl Display for Activity {
    /// `Importing Assets/A.png`, `Compiling shader TextMeshPro/Sprite (Default, 12 variants)`.
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Importing(asset) => write!(f, "Importing {asset}"),
            Self::Shader {
                name,
                pass,
                variants,
            } => {
                write!(f, "Compiling shader {name}")?;
                let variants = variants.map(|n| match n {
                    1 => "1 variant".to_owned(),
                    n => format!("{n} variants"),
                });
                let details: Vec<&str> = [pass.as_str(), variants.as_deref().unwrap_or_default()]
                    .into_iter()
                    .filter(|d| !d.is_empty())
                    .collect();
                if details.is_empty() {
                    Ok(())
                } else {
                    write!(f, " ({})", details.join(", "))
                }
            }
        }
    }
}

/// A finished step of the build graph, with a readable name for the steps that take time.
#[derive(Debug, PartialEq)]
struct Step {
    done: u32,
    total: u32,
    name: Option<StepName>,
}

/// How long each stage of a build took.
pub struct StageTimes(Vec<(String, Duration)>);

impl StageTimes {
    /// The stages that took at least [`SLOW_STAGE`], slowest first, at most three.
    /// None if Unity reported no stage: then everything would count as the first stage.
    fn slowest(&self) -> Vec<&(String, Duration)> {
        if self.0.len() < 2 {
            return Vec::new();
        }
        let mut slow: Vec<_> = self.0.iter().filter(|(_, d)| *d >= SLOW_STAGE).collect();
        slow.sort_by_key(|(_, took)| std::cmp::Reverse(*took));
        slow.truncate(3);
        slow
    }

    /// Prints the slowest stages as a line of the build report, if any stage was slow.
    pub fn print_slowest(&self, tone: Tone) {
        let slowest = self.slowest();
        if slowest.is_empty() {
            return;
        }
        let list = slowest
            .iter()
            .map(|(name, took)| format!("{name} {}", Took(*took)))
            .collect::<Vec<_>>()
            .join(", ");
        print_status(tone, "Slowest", list);
    }
}

/// A running time on the status line: `45s`, `1m 05s`.
struct Elapsed(Duration);

impl Display for Elapsed {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let secs = self.0.as_secs();
        if secs < 60 {
            write!(f, "{secs}s")
        } else {
            write!(f, "{}m {:02}s", secs / 60, secs % 60)
        }
    }
}

/// How long a finished stage took: `69.7s`, `1m 24s`.
struct Took(Duration);

impl Display for Took {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        if self.0 < Duration::from_secs(60) {
            write!(f, "{:.1}s", self.0.as_secs_f64())
        } else {
            Elapsed(self.0).fmt(f)
        }
    }
}

//
// Log lines
//

#[derive(Debug, PartialEq)]
enum LogLine<'a> {
    /// A build stage, as Unity names it in its progress bar.
    Stage(&'a str),
    /// A finished step of the build graph Unity runs to compile scripts and build the player,
    /// with a readable name for the steps that take time.
    Step(Step),
    /// An asset Unity starts to import.
    Importing(&'a str),
    /// A shader pass Unity starts to compile. The pass is empty for an unnamed pass.
    Shader { name: &'a str, pass: &'a str },
    /// The number of variants of the shader pass that is compiled, after stripping.
    Variants(u32),
    /// An error, without the builder's prefix.
    Error(&'a str),
}

/// Where a build runs, which decides what its log shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildIn {
    /// A new Unity process in batch mode, which logs its progress bars (`DisplayProgressbar:`).
    Batch,
    /// A new Unity process with a window.
    NewEditor,
    /// The editor that has the project open, which starts the build once it reads the command.
    OpenEditor,
}

impl From<BuildMode> for BuildIn {
    /// Where a build in a new Unity process runs.
    fn from(mode: BuildMode) -> Self {
        if mode.has_window() {
            Self::NewEditor
        } else {
            Self::Batch
        }
    }
}

impl BuildIn {
    /// Whether Unity has a window. Unity shows its progress bars there instead of logging them,
    /// so the stages come from other lines Unity logs (`window_stage`).
    fn has_window(self) -> bool {
        self != Self::Batch
    }

    /// The stage before Unity reports one.
    fn first_stage(self) -> &'static str {
        match self {
            Self::Batch | Self::NewEditor => STARTING,
            Self::OpenEditor => WAITING_FOR_EDITOR,
        }
    }
}

/// What is shown of Unity's log while it builds: the log as it is with `--verbose`, otherwise
/// the progress read from it.
pub enum LogView {
    /// The log as it is, with the terminal's progress indicator.
    Echo {
        _indicator: NativeProgressBar,
    },
    Progress(Box<BuildProgress>),
}

impl LogView {
    /// Starts showing the log of a build that runs as `build_in` says.
    pub fn new(verbosity: Verbosity, build_in: BuildIn) -> Self {
        if verbosity.is_verbose() {
            Self::Echo {
                _indicator: NativeProgressBar::with_state(NativeProgressState::Indeterminate),
            }
        } else {
            Self::Progress(Box::new(BuildProgress::new(verbosity.is_quiet(), build_in)))
        }
    }

    /// Stops showing the log, and returns the progress that was shown, if any.
    pub fn finish(self) -> Option<BuildSummary> {
        match self {
            Self::Echo { .. } => None,
            Self::Progress(progress) => Some(progress.finish()),
        }
    }
}

impl LogSink for LogView {
    fn text(&mut self, text: &str) {
        match self {
            Self::Echo { .. } => EchoLog.text(text),
            Self::Progress(progress) => progress.text(text),
        }
    }

    fn idle(&mut self) {
        if let Self::Progress(progress) = self {
            progress.idle();
        }
    }
}

/// A stage of a build in Unity with a window, from a line Unity logs as it starts the stage.
fn window_stage(line: &str) -> Option<&'static str> {
    if line.starts_with("BuildPlayer: start building target") {
        Some(BUILDING_PLAYER)
    } else if line.contains("Requested script compilation because: Switching to platform") {
        Some(SWITCHING_PLATFORM)
    } else if line.starts_with("[Builder] Switching build profile") {
        Some(SWITCHING_PROFILE)
    } else {
        None
    }
}

fn parse_line(line: &str) -> Option<LogLine<'_>> {
    let line = line.trim_end();
    if let Some(stage) = line.strip_prefix("DisplayProgressbar: ") {
        return Some(LogLine::Stage(stage.trim()));
    }
    if line_is_build_error(line) {
        let error = line
            .strip_prefix(BUILDER_ERROR_PREFIX)
            .unwrap_or(line)
            .trim();
        // An empty error line is no error to print.
        return (!error.is_empty()).then_some(LogLine::Error(error));
    }
    if let Some(step) = parse_step(line) {
        return Some(step);
    }
    // Compiling shader "TextMeshPro/Sprite" pass "Default" (vp)
    if let Some(rest) = line.strip_prefix("Compiling shader \"") {
        let mut parts = rest.split('"');
        let name = parts.next().unwrap_or(rest);
        let pass = match (parts.next(), parts.next()) {
            (Some(" pass "), Some(pass)) => pass,
            _ => "",
        };
        return Some(LogLine::Shader { name, pass });
    }
    // The last of the variant counts Unity logs for a shader pass.
    if let Some(count) = line
        .trim_start()
        .strip_prefix("After scriptable stripping:")
    {
        return count.trim().parse().ok().map(LogLine::Variants);
    }
    if let Some(rest) = line.strip_prefix("Start importing ") {
        let asset = rest.split(" using ").next().unwrap_or(rest);
        return Some(LogLine::Importing(asset));
    }
    None
}

/// Reads a build graph step, such as `[ 38/662    0s] WriteText Library/Bee/…`.
fn parse_step(line: &str) -> Option<LogLine<'_>> {
    let (counter, action) = line.strip_prefix('[')?.split_once(']')?;
    let (done, total) = counter.split_whitespace().next()?.split_once('/')?;
    Some(LogLine::Step(Step {
        done: done.parse().ok()?,
        total: total.parse().ok()?,
        name: step_name(action.trim()),
    }))
}

/// A readable name for a kind of build graph step that takes time.
#[derive(Debug, PartialEq)]
enum StepName {
    /// Compiling a C# assembly, by its name.
    CSharp(String),
    Il2Cpp,
    Stripping,
    Cpp,
    Linking,
}

impl Display for StepName {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::CSharp(assembly) => write!(f, "Compiling C# {assembly}"),
            Self::Il2Cpp => f.write_str("Converting C# to C++ (IL2CPP)"),
            Self::Stripping => f.write_str("Stripping code"),
            Self::Cpp => f.write_str("Compiling C++"),
            Self::Linking => f.write_str("Linking"),
        }
    }
}

/// The name of a build graph step that takes time, such as `Cpp` for
/// `C_WebGL_wasm Library/Bee/…/5kyizk02gwc8.o`. `None` for quick steps such as copying files.
fn step_name(action: &str) -> Option<StepName> {
    let (kind, target) = action.split_once(' ').unwrap_or((action, ""));
    Some(match kind {
        "Csc" => {
            // Csc Library/Bee/artifacts/…/UnityEngine.TestRunner.dll (+2 others)
            let file = target.split(" (+").next().unwrap_or(target);
            let assembly = Path::new(file.trim()).file_stem()?;
            StepName::CSharp(assembly.to_string_lossy().into_owned())
        }
        "IL2CPP_CodeGen" => StepName::Il2Cpp,
        "UnityLinker" => StepName::Stripping,
        _ if kind.starts_with("C_") => StepName::Cpp,
        _ if kind.starts_with("Link_") || kind.starts_with("Lib_") => StepName::Linking,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_stages_steps_and_activities() {
        assert_eq!(
            parse_line("DisplayProgressbar: Compiling Scripts"),
            Some(LogLine::Stage("Compiling Scripts"))
        );
        assert_eq!(
            parse_line("[ 38/662    0s] WriteText Library/Bee/a.rsp\r"),
            Some(LogLine::Step(Step {
                done: 38,
                total: 662,
                name: None
            }))
        );
        assert_eq!(
            parse_line(r#"Compiling shader "TextMeshPro/Sprite" pass "Default" (vp)"#),
            Some(LogLine::Shader {
                name: "TextMeshPro/Sprite",
                pass: "Default"
            })
        );
        assert_eq!(
            parse_line(r#"Compiling shader "Skybox/Procedural" pass "" (vp)"#),
            Some(LogLine::Shader {
                name: "Skybox/Procedural",
                pass: ""
            })
        );
        assert_eq!(
            parse_line("    After scriptable stripping: 12"),
            Some(LogLine::Variants(12))
        );
        assert_eq!(
            parse_line("Start importing Assets/A.png using Guid(0123) Importer(-1,00000)"),
            Some(LogLine::Importing("Assets/A.png"))
        );
    }

    #[test]
    fn reads_errors_without_the_builder_prefix() {
        assert_eq!(
            parse_line("Assets/A.cs(1,2): error CS0103: The name 'x' does not exist"),
            Some(LogLine::Error(
                "Assets/A.cs(1,2): error CS0103: The name 'x' does not exist"
            ))
        );
        assert_eq!(
            parse_line("[Builder] Error: Build failed"),
            Some(LogLine::Error("Build failed"))
        );
    }

    #[test]
    fn ignores_other_lines() {
        for line in [
            "",
            "[Performance] InitializeOnLoad MenuItems : 2 samples",
            "[Licensing::Client] Successfully resolved entitlements",
            "Assets/A.cs(1,2): warning CS0618: 'X' is obsolete",
        ] {
            assert_eq!(parse_line(line), None, "{line}");
        }
    }

    #[test]
    fn an_error_and_the_builders_copy_are_printed_once() {
        let mut p = BuildProgress::new(true, BuildIn::Batch);
        let mut printed = String::new();
        p.line("Assets/A.cs(1,2): error CS0103: oops", &mut printed);
        p.line(
            "[Builder] Error: Assets/A.cs(1,2): error CS0103: oops",
            &mut printed,
        );
        p.line("Assets/B.cs(1,2): error CS0103: oops", &mut printed);
        assert_eq!(printed.lines().count(), 2, "{printed}");
    }

    #[test]
    fn an_empty_error_does_not_hide_later_errors() {
        let mut p = BuildProgress::new(true, BuildIn::Batch);
        let mut printed = String::new();
        p.line("[Builder] Error: ", &mut printed);
        p.line("Assets/A.cs(1,2): error CS0103: oops", &mut printed);
        assert_eq!(printed.lines().count(), 1, "{printed}");
    }

    #[test]
    fn only_certain_build_errors_are_printed_while_building() {
        assert_eq!(parse_line("System.Exception: handled by a plugin"), None);
        assert_eq!(parse_line("curl error: retrying"), None);
    }

    #[test]
    fn a_repeated_stage_keeps_its_time() {
        let mut p = BuildProgress::new(true, BuildIn::Batch);
        let mut printed = String::new();
        p.line("DisplayProgressbar: Building Player", &mut printed);
        let started = p.stage_started;
        p.line("DisplayProgressbar: Building Player", &mut printed);
        assert_eq!(p.stage_started, started);
    }

    #[test]
    fn no_slowest_stages_without_a_stage_from_unity() {
        let times = StageTimes(vec![(STARTING.to_owned(), Duration::from_secs(120))]);
        assert!(times.slowest().is_empty());
    }

    #[test]
    fn an_editor_build_takes_its_stages_from_unitys_lines() {
        let mut p = BuildProgress::new(false, BuildIn::OpenEditor);
        p.print_stages = true;
        let mut printed = String::new();
        assert_eq!(p.status_message(p.stage_started), WAITING_FOR_EDITOR);
        p.line(
            "[Builder] Switching build profile from none to 'Assets/Profiles/macOS.asset'",
            &mut printed,
        );
        assert_eq!(p.stage.as_deref(), Some(SWITCHING_PROFILE));
        p.line(
            "[ScriptCompilation] Requested script compilation because: Switching to platform MacStandaloneSupport:2",
            &mut printed,
        );
        p.line("[ 3/5  0s] CopyFiles a.dll", &mut printed);
        assert_eq!(p.stage.as_deref(), Some(SWITCHING_PLATFORM));
        p.line("BuildPlayer: start building target 2", &mut printed);
        p.line("[ 1/4  0s] CopyFiles a.dll", &mut printed);
        assert_eq!(p.status_message(p.stage_started), "Building player [1/4]");
        let stages: Vec<&str> = printed.lines().map(str::trim).collect();
        assert_eq!(
            stages,
            [SWITCHING_PROFILE, SWITCHING_PLATFORM, BUILDING_PLAYER]
        );
    }

    #[test]
    fn a_batch_build_ignores_the_editor_stage_lines() {
        let mut p = BuildProgress::new(true, BuildIn::Batch);
        let mut printed = String::new();
        p.line("DisplayProgressbar: Compiling Scripts", &mut printed);
        p.line("BuildPlayer: start building target 2", &mut printed);
        assert_eq!(p.stage.as_deref(), Some("Compiling Scripts"));
    }

    #[test]
    fn the_status_shows_the_shader_pass_and_its_variants() {
        let mut p = BuildProgress::new(true, BuildIn::Batch);
        let mut printed = String::new();
        p.line(
            r#"Compiling shader "UI/Default" pass "Default" (vp)"#,
            &mut printed,
        );
        assert_eq!(
            p.status_message(p.stage_started),
            "Starting Unity Compiling shader UI/Default (Default)"
        );
        p.line("    Full variant space:         4", &mut printed);
        p.line("    After scriptable stripping: 12", &mut printed);
        assert_eq!(
            p.status_message(p.stage_started),
            "Starting Unity Compiling shader UI/Default (Default, 12 variants)"
        );
        p.line(
            r#"Compiling shader "Skybox/Procedural" pass "" (fp)"#,
            &mut printed,
        );
        p.line("    After scriptable stripping: 1", &mut printed);
        assert_eq!(
            p.status_message(p.stage_started),
            "Starting Unity Compiling shader Skybox/Procedural (1 variant)"
        );
    }

    #[test]
    fn the_status_shows_the_stage_and_the_step() {
        let mut p = BuildProgress::new(true, BuildIn::Batch);
        let mut printed = String::new();
        p.line("DisplayProgressbar: Incremental Player Build", &mut printed);
        p.line("[ 1/4  0s] CopyFiles a.dll", &mut printed);
        p.line(
            "[ 2/4 12s] C_WebGL_wasm Library/Bee/artifacts/WebGL/il2cpp/a.o",
            &mut printed,
        );
        // Right after the step, its name; once no step has followed for a while, only the count.
        let logged = p.step.as_ref().unwrap().1;
        assert_eq!(
            p.status_message(logged),
            "Incremental Player Build [2/4] Compiling C++"
        );
        let later = p.stage_started + Duration::from_secs(75);
        assert_eq!(
            p.status_message(later),
            "Incremental Player Build [2/4] (1m 15s)"
        );
        assert_eq!(p.percent(), Some(50));
    }

    #[test]
    fn a_count_past_its_total_is_shown_without_it() {
        let mut p = BuildProgress::new(true, BuildIn::Batch);
        let mut printed = String::new();
        p.line("DisplayProgressbar: Compiling Scripts", &mut printed);
        p.line(
            "[767/716    0s] CopyFiles Library/ScriptAssemblies/A.pdb",
            &mut printed,
        );
        assert_eq!(p.status_message(p.stage_started), "Compiling Scripts [767]");
        assert_eq!(p.percent(), None);
    }

    #[test]
    fn steps_that_take_time_get_a_readable_name() {
        for (action, name) in [
            (
                "Csc Library/Bee/artifacts/2000b0aE.dag/UnityEngine.TestRunner.dll (+2 others)",
                Some("Compiling C# UnityEngine.TestRunner"),
            ),
            (
                "IL2CPP_CodeGen Library/Bee/artifacts/x",
                Some("Converting C# to C++ (IL2CPP)"),
            ),
            (
                "UnityLinker /x/unitylinker_ber2.traceevents",
                Some("Stripping code"),
            ),
            ("C_WebGL_wasm Library/Bee/a.o", Some("Compiling C++")),
            (
                "Link_WebGL_wasm Library/Bee/build.js (+wasm)",
                Some("Linking"),
            ),
            ("CopyFiles Library/ScriptAssemblies/A.dll", None),
            ("MovedFromExtractor Library/Bee/a.mvfrm", None),
        ] {
            assert_eq!(
                step_name(action).map(|n| n.to_string()).as_deref(),
                name,
                "{action}"
            );
        }
    }

    #[test]
    fn the_slowest_stages_are_timed_by_name() {
        let mut p = BuildProgress::new(true, BuildIn::Batch);
        let start = p.stage_started;
        let at = |secs| start + Duration::from_secs(secs);
        p.end_stage(at(12));
        p.stage = Some("Detecting Android SDK".into());
        p.end_stage(at(18));
        p.stage = Some("Building Gradle project".into());
        p.end_stage(at(88));
        p.stage = Some("Detecting Android SDK".into());
        p.end_stage(at(89));
        let times = StageTimes(p.stage_times.clone());
        let slowest: Vec<_> = times
            .slowest()
            .iter()
            .map(|(n, d)| format!("{n} {}", Took(*d)))
            .collect();
        assert_eq!(
            slowest,
            [
                "Building Gradle project 1m 10s",
                "Starting Unity 12.0s",
                "Detecting Android SDK 7.0s"
            ]
        );
    }
}
