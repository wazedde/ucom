// This file is part of the ucom command line tool (https://github.com/wazedde/ucom).
// Copyright 2022-2026 Jakko van Hunen
// SPDX-License-Identifier: Apache-2.0

#if UNITY_2021_3_OR_NEWER
using System;
using System.Collections.Generic;
using System.Diagnostics.CodeAnalysis;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using JetBrains.Annotations;
using UnityEditor;
using UnityEditor.Build.Reporting;
using UnityEditor.Compilation;
#if UNITY_6000_0_OR_NEWER
using UnityEditor.Build.Profile;
#endif
using UnityEngine;
using Debug = UnityEngine.Debug;
using Object = UnityEngine.Object;

// ReSharper disable once CheckNamespace
namespace Ucom
{
    /// <summary>Build companion script for ucom: builds, logs "[Builder]" lines for the build log and writes the result.</summary>
    public static class UnityBuilder
    {
        /// <summary>Script version; ucom refuses to build with older copies (BUILDER_SCRIPT_VERSION in commands/builder_script.rs).</summary>
        public const int ScriptVersion = 1;

        // Command line arguments that ucom passes to Build().
        private const string BuildOutputArg = "--ucom-build-output"; // The output directory.
        private const string BuildTargetArg = "--ucom-build-target"; // A BuildTarget name.
        private const string BuildOptionsArg = "--ucom-build-options"; // Combined BuildOptions as an int.
        private const string PreBuildArgs = "--ucom-pre-build-args"; // Passed to the UcomPreProcessBuild method.
        private const string AddDefinesArg = "--ucom-add-defines"; // Extra scripting define symbols, ';'-separated.
        private const string ResultFileArg = "--ucom-result-file"; // Where Build() writes its ResultFile.
        private const string BuildProfileArg = "--ucom-build-profile"; // The asset path of the build profile to build with.

        // The supported build targets: their directory in Builds/ and the extension of the build output.
        // A null extension means the output is a directory.
        private static readonly Dictionary<BuildTarget, (string Dir, string Extension)> Targets = new()
        {
            [BuildTarget.StandaloneWindows] = ("Win", ".exe"),
            [BuildTarget.StandaloneWindows64] = ("Win64", ".exe"),
            [BuildTarget.StandaloneOSX] = ("OSXUniversal", ".app"),
            [BuildTarget.StandaloneLinux64] = ("Linux64", ".x86_64"),
            [BuildTarget.Android] = ("Android", ".apk"),
            [BuildTarget.iOS] = ("iOS", null),
            [BuildTarget.WebGL] = ("WebGL", null),
        };

        /// <summary>This method is called by ucom to build the project in a new Unity process.</summary>
        /// <remarks>
        /// It always ends by writing a result to the file given with --ucom-result-file: that is how ucom knows
        /// the build has ended, also when Unity keeps running afterwards.
        /// </remarks>
        [UsedImplicitly]
        public static void Build()
        {
            var args = Environment.GetCommandLineArgs();
            var result = new ResultFile();
            var builderLines = new StringBuilder();
            BuildAndLog(result, builderLines, () => BuildFromArgs(args, result, builderLines));

            if (args.TryGetArgValue(ResultFileArg, out var resultPath))
                WriteJsonFile(result, resultPath);

            if (args.Contains("-quit"))
                EditorApplication.Exit(result.status == "success" ? 0 : 1);
        }

        /// <summary>Builds as the command line arguments ask, filling in <paramref name="result"/>.</summary>
        private static void BuildFromArgs(string[] args, ResultFile result, StringBuilder builderLines)
        {
            var active = EditorUserBuildSettings.activeBuildTarget;

            void Fail(string message) => SetFailed(result, builderLines, "INVALID_ARGUMENTS", message);

            if (!args.TryGetArgValue(BuildOutputArg, out var outputDirectory))
                Fail($"Output path '{BuildOutputArg} <path>' not specified.");

            if (!args.TryGetArgValue(BuildTargetArg, out var targetValue))
                Fail($"Build target '{BuildTargetArg} <target>' not specified.");
            else if (!Enum.TryParse(targetValue, out BuildTarget target))
                Fail($"Invalid build target: {BuildTargetArg} {targetValue}");
            else if (target != active)
                // ucom starts Unity with the requested build target, but that fails if it is not installed.
                Fail(IsTargetInstalled(target)
                    ? $"Build target '{target}' does not match active build target '{active}'"
                    : NotInstalledMessage(target));

            var options = BuildOptions.None;
            if (args.TryGetArgValue(BuildOptionsArg, out var optionsValue))
            {
                if (int.TryParse(optionsValue, out var bo))
                    options = (BuildOptions)bo;
                else
                    Fail($"Invalid build options: {BuildOptionsArg} {optionsValue}");
            }

            // ucom starts Unity with -activeBuildProfile, so the profile is active and the scripts compiled with it.
            Object buildProfile = null;
            if (args.TryGetArgValue(BuildProfileArg, out var profilePath))
            {
                if (!TryLoadBuildProfile(profilePath, out buildProfile, out var profileError))
                    Fail(profileError);
                else if (ActiveBuildProfile() != buildProfile)
                    Fail($"Build profile '{profilePath}' is not the active build profile.");
            }

            if (result.status == "failed")
                return;

            var scenes = ScenesToBuild(buildProfile);
            if (!TryGetBuildLocationPath(outputDirectory, Application.productName, active, out var path))
            {
                SetFailed(result, builderLines, "BUILD_FAILED", $"Build target '{active}' is not supported for building.");
                return;
            }

            var extraScriptingDefines = args.TryGetArgValue(AddDefinesArg, out var defines) ? defines.Split(';') : null;
            if (!args.TryGetArgValue(PreBuildArgs, out var preBuildArgs))
                preBuildArgs = "";
            args.TryGetArgValue("-logFile", out var logFile);

            BuildPlayer(path, scenes, active, buildProfile, options, extraScriptingDefines, preBuildArgs, logFile, result, builderLines);
        }

        /// <summary>Builds the application for the <see cref="EditorUserBuildSettings.activeBuildTarget"/>.</summary>
        /// <param name="locationPathName">The path where the application will be built.</param>
        /// <param name="scenes">The scenes to include in the build</param>
        /// <param name="options">Building options. Multiple options can be combined together.</param>
        /// <param name="extraScriptingDefines">User-specified preprocessor defines used while compiling assemblies for the player.</param>
        /// <param name="preBuildArgs">The pre-build arguments that are passed to methods with the <see cref="UcomPreProcessBuildAttribute"/>.</param>
        /// <returns><c>true</c> if the build succeeded; <c>false</c> otherwise.</returns>
        public static bool Build(string locationPathName,
            string[] scenes,
            BuildOptions options = BuildOptions.None,
            string[] extraScriptingDefines = null,
            string preBuildArgs = "")
        {
            var result = new ResultFile();
            var builderLines = new StringBuilder();
            BuildAndLog(result,
                builderLines,
                () => BuildPlayer(locationPathName,
                    scenes,
                    EditorUserBuildSettings.activeBuildTarget,
                    null,
                    options,
                    extraScriptingDefines,
                    preBuildArgs,
                    null,
                    result,
                    builderLines));
            return result.status == "success";
        }

        /// <summary>This method is called by ucom to deactivate a build profile left active in the project.</summary>
        /// <remarks>
        /// It changes the scripting defines, so the scripts compile again; ucom builds in a Unity run of its own
        /// afterwards. ucom checks the outcome in Library/EditorUserBuildSettings.asset.
        /// </remarks>
        [UsedImplicitly]
        public static void DeactivateBuildProfile()
        {
            if (ActiveBuildProfile() != null)
                SwitchBuildProfile(null);
        }

        /// <summary>Makes <paramref name="profile"/> the active build profile, or deactivates the active one for <c>null</c>.</summary>
        /// <returns><c>true</c> if it is active afterwards.</returns>
        internal static bool SwitchBuildProfile(Object profile)
        {
#if UNITY_6000_0_OR_NEWER
            // ucom shows this line as a progress stage.
            Log($"[Builder] Switching build profile from {DescribeProfile(ActiveBuildProfile())} to {DescribeProfile(profile)}");
            BuildProfile.SetActiveBuildProfile(profile as BuildProfile);
            // Unity notices the changed scripting defines only at an asset refresh of its own, which an editor in
            // the background leaves until it gets the focus; a build would run before that. (AssetDatabase.Refresh
            // does not notice them.)
            CompilationPipeline.RequestScriptCompilation();
#endif
            return ActiveBuildProfile() == profile;
        }

        /// <summary>Loads the build profile at the asset path <paramref name="path"/>.</summary>
        /// <returns><c>false</c>, with an error message, if it does not load or the Unity version has no build profiles.</returns>
        internal static bool TryLoadBuildProfile(string path, out Object profile, out string error)
        {
            profile = null;
            error = null;
#if UNITY_6000_0_OR_NEWER
            profile = AssetDatabase.LoadAssetAtPath<BuildProfile>(path);
            if (profile != null)
                return true;

            error = $"Build profile '{path}' could not be loaded.";
#else
            error = "Build profiles require Unity 6 or newer.";
#endif
            return false;
        }

        /// <summary>The active build profile, or <c>null</c> if there is none (always before Unity 6).</summary>
        internal static Object ActiveBuildProfile() =>
#if UNITY_6000_0_OR_NEWER
            BuildProfile.GetActiveBuildProfile();
#else
            null;
#endif

        /// <summary>Describes a build profile for messages: its asset path in quotes, or "none".</summary>
        internal static string DescribeProfile(Object profile) =>
            profile == null ? "none" : $"'{AssetDatabase.GetAssetPath(profile)}'";

        /// <summary>The scenes to build: those of <paramref name="buildProfile"/>, or the active scenes without one.</summary>
        internal static string[] ScenesToBuild(Object buildProfile) =>
#if UNITY_6000_0_OR_NEWER
            buildProfile is BuildProfile profile ? EnabledScenePaths(profile.GetScenesForBuild()) :
#endif
            GetActiveScenes();

        /// <summary>Runs <paramref name="build"/>, an exception failing the result, then logs the "[Builder]" lines.</summary>
        private static void BuildAndLog(ResultFile result, StringBuilder builderLines, Action build)
        {
            try
            {
                build();
            }
            catch (Exception e)
            {
                SetFailed(result, builderLines, "BUILD_FAILED", $"Build exception: {e.Message}", e.ToString());
            }

            LogBuilderLines(result, builderLines);
        }

        /// <summary>
        /// Builds the player: the build all ways of building share. Fills in <paramref name="result"/> and adds the
        /// "[Builder]" lines (errors and the build report) to <paramref name="builderLines"/>. Exceptions are left to
        /// the caller.
        /// </summary>
        /// <param name="buildProfile">
        /// The build profile (Unity 6 and newer) to build with, or <c>null</c>. It must be the active one; its own
        /// scenes are in <paramref name="scenes"/>, and <paramref name="extraScriptingDefines"/> is ignored.
        /// </param>
        /// <param name="logFile">The log file to mention in the build report, or <c>null</c>.</param>
        internal static void BuildPlayer(string locationPathName,
            string[] scenes,
            BuildTarget target,
            Object buildProfile,
            BuildOptions options,
            string[] extraScriptingDefines,
            string preBuildArgs,
            string logFile,
            ResultFile result,
            StringBuilder builderLines)
        {
            if (scenes.Length == 0)
            {
                SetFailed(result, builderLines, "BUILD_FAILED", "No scenes to build specified.");
                return;
            }

            var preBuildError = RunPreProcessBuildMethod(preBuildArgs ?? "");
            if (preBuildError != null)
            {
                SetFailed(result, builderLines, "BUILD_FAILED", preBuildError);
                return;
            }

            var buildStart = EditorApplication.timeSinceStartup;
            var report = RunBuildPipeline(locationPathName, scenes, target, buildProfile, options, extraScriptingDefines);

            var summary = report.summary;
            var succeeded = summary.result == BuildResult.Succeeded;
            result.build_time_seconds = (float)(EditorApplication.timeSinceStartup - buildStart);
            result.output_path = locationPathName;
            result.build_result = summary.result.ToString();
            result.platform = summary.platform.ToString();
            result.total_size = summary.totalSize;
            result.total_errors = summary.totalErrors;
            result.total_warnings = summary.totalWarnings;
            result.status = succeeded ? "success" : "failed";
            result.error_code = succeeded ? null : "BUILD_FAILED";
            result.message = succeeded ? "Build completed successfully" : "Build failed.";

            builderLines.Append(FormatBuildResult(report, logFile));
        }

        /// <summary>Builds with Unity's build pipeline: with the whole build profile if there is one.</summary>
        private static BuildReport RunBuildPipeline(string locationPathName,
            string[] scenes,
            BuildTarget target,
            Object buildProfile,
            BuildOptions options,
            string[] extraScriptingDefines)
        {
#if UNITY_6000_0_OR_NEWER
            // BuildPlayerOptions would follow the profile's scenes, but not its development and player settings.
            if (buildProfile is BuildProfile profile)
            {
                return BuildPipeline.BuildPlayer(new BuildPlayerWithProfileOptions
                {
                    buildProfile = profile,
                    locationPathName = locationPathName,
                    options = options,
                });
            }
#endif
            return BuildPipeline.BuildPlayer(new BuildPlayerOptions
            {
                scenes = scenes,
                extraScriptingDefines = extraScriptingDefines,
                options = options,
                locationPathName = locationPathName,
                target = target,
            });
        }

        /// <summary>Marks the result as failed and adds an error line for the build log.</summary>
        /// <remarks>The first failure gives the result its error code and message.</remarks>
        /// <param name="detail">The text for the log line, if it differs from <paramref name="message"/>.</param>
        internal static void SetFailed(ResultFile result,
            StringBuilder builderLines,
            string errorCode,
            string message,
            string detail = null)
        {
            if (result.status != "failed")
            {
                result.status = "failed";
                result.error_code = errorCode;
                result.message = message;
            }

            builderLines.AppendLine($"[Builder] Error: {detail ?? message}");
        }

        /// <summary>Logs the "[Builder]" lines of a build, as errors if it failed.</summary>
        internal static void LogBuilderLines(ResultFile result, StringBuilder builderLines)
        {
            var lines = builderLines.ToString();
            if (lines.Length > 0)
                Log(lines.TrimEnd(), result.status == "success" ? LogType.Log : LogType.Error);
        }

        /// <summary>Writes a file that ucom reads as JSON, through a temporary file, so ucom never reads half of it.</summary>
        /// <summary>True if the editor can build for the target: its platform support is installed.</summary>
        internal static bool IsTargetInstalled(BuildTarget target) =>
            BuildPipeline.IsBuildTargetSupported(BuildPipeline.GetBuildTargetGroup(target), target);

        internal static string NotInstalledMessage(BuildTarget target) => $"Build target '{target}' is not supported or installed.";

        internal static void WriteJsonFile(object value, string path)
        {
            try
            {
                var json = JsonUtility.ToJson(value, true);
                var tempPath = path + ".tmp";
                File.WriteAllText(tempPath, json);
                if (File.Exists(path))
                    File.Delete(path);
                File.Move(tempPath, path);
            }
            catch (Exception e)
            {
                Debug.LogError($"[Ucom] Failed to write {path}: {e.Message}");
            }
        }

        /// <summary>Formats the error lines and the "[Builder] Build Report" block that ucom reads.</summary>
        /// <param name="report">The report of the finished build.</param>
        /// <param name="logFile">The log file to mention in the report, or <c>null</c> to leave it out.</param>
        public static string FormatBuildResult(BuildReport report, string logFile)
        {
            var summary = report.summary;
            var sb = new StringBuilder();

            // Unity logs these in many different forms; ucom finds them by the "[Builder] Error:" prefix.
            foreach (var error in GetBuildErrors(report))
                sb.AppendLine($"[Builder] Error: {error}");

            var buildStartTime = summary.buildStartedAt.ToLocalTime().ToString(CultureInfo.InvariantCulture);
            sb.AppendLine(summary.result == BuildResult.Succeeded ? "[Builder] Build succeeded." : "[Builder] Build failed.")
                .AppendLine("[Builder] Build Report")
                .AppendLine($"    Build result: {summary.result}")
                .AppendLine($"    Platform:     {summary.platform}")
                .AppendLine($"    Output path:  {summary.outputPath}")
                .AppendLine($"    Size:         {summary.totalSize / 1024 / 1024} MB")
                .AppendLine($"    Start time:   {buildStartTime}")
                .AppendLine($"    Build time:   {summary.totalTime.TotalSeconds:0.00}s")
                .AppendLine($"    Errors:       {summary.totalErrors}")
                .AppendLine($"    Warnings:     {summary.totalWarnings}");

            if (!string.IsNullOrEmpty(logFile))
                sb.AppendLine($"    Log file:     {logFile}");

            // End of build report.
            return sb.AppendLine().ToString();
        }

        /// <summary>Returns the distinct error messages of a build, one line each.</summary>
        private static IEnumerable<string> GetBuildErrors(BuildReport report) => report.steps
            .SelectMany(step => step.messages)
            .Where(message => message.type is LogType.Error or LogType.Exception or LogType.Assert)
            .Select(message => FirstLine(message.content))
            .Where(line => line.Length > 0)
            .Distinct();

        /// <summary>Returns the first line of a message, without surrounding whitespace.</summary>
        private static string FirstLine(string message) =>
            string.IsNullOrEmpty(message) ? "" : message.Split('\n')[0].Trim();

        /// <summary>Tries to get the build location: <paramref name="buildRootPath"/> plus the app file name.</summary>
        /// <returns>True if the build target is supported; False otherwise.</returns>
        public static bool TryGetBuildLocationPath(string buildRootPath,
            string appName,
            BuildTarget buildTarget,
            out string fullOutputPath)
        {
            var supported = TryGetAppFileName(appName, buildTarget, out var appFileName);
            fullOutputPath = supported ? Path.Combine(buildRootPath, appFileName) : null;
            return supported;
        }

        /// <summary>Tries to get the app file name, without characters that are invalid in file names.</summary>
        /// <returns>True if the build target is supported; False otherwise.</returns>
        public static bool TryGetAppFileName(string appName, BuildTarget buildTarget, out string fileName)
        {
            if (!Targets.TryGetValue(buildTarget, out var target))
            {
                Log($"[Builder] Error: '{buildTarget}' build target not supported.", LogType.Error);
                fileName = null;
                return false;
            }

            fileName = string.Join("_", appName.Split(Path.GetInvalidFileNameChars()));
            fileName = target.Extension != null
                ? fileName + target.Extension
                : string.Join("_", fileName.Split(Path.GetInvalidPathChars())).Replace(" ", "_");
            return true;
        }

        /// <summary>Returns the paths of the active scenes in the build settings.</summary>
        [JetBrains.Annotations.NotNull]
        public static string[] GetActiveScenes() => EnabledScenePaths(EditorBuildSettings.scenes);

        /// <summary>Returns the paths of the enabled scenes among <paramref name="scenes"/>.</summary>
        internal static string[] EnabledScenePaths(IEnumerable<EditorBuildSettingsScene> scenes) =>
            scenes.Where(scene => scene.enabled).Select(scene => scene.path).ToArray();

        /// <summary>Tries to get <c>Builds/&lt;type&gt;/&lt;target&gt;</c> for the active build target.</summary>
        /// <returns>True if current build target is supported; False otherwise.</returns>
        public static bool TryGetDefaultBuildOutputPath(out string outputPath,
            OutputType outputTypeType = OutputType.Release)
        {
            outputPath = Targets.TryGetValue(EditorUserBuildSettings.activeBuildTarget, out var target)
                ? Path.Combine(GetBuildsDirectoryPath(), outputTypeType.ToString(), target.Dir)
                : null;
            return outputPath != null;
        }

        /// <summary>Returns the project root path.</summary>
        public static string GetProjectRootPath() => new DirectoryInfo(Application.dataPath).Parent?.FullName;

        /// <summary>Returns the builds directory path.</summary>
        public static string GetBuildsDirectoryPath() => Path.Combine(GetProjectRootPath(), "Builds");

        /// <summary>Logs a message to the Unity console without the stack trace.</summary>
        public static void Log(string message, LogType logType = LogType.Log) =>
            // The message is an argument, not the format string: it can contain braces (paths, exceptions).
            Debug.LogFormat(logType, LogOption.NoStacktrace, null, "{0}", message);

        /// <summary>Tries to get the value of the specified argument (the next argument in the array).</summary>
        /// <returns>True if the argument was found; False otherwise.</returns>
        public static bool TryGetArgValue(this string[] source, string arg, out string value)
        {
            var index = Array.IndexOf(source, arg);
            value = index >= 0 && index < source.Length - 1 ? source[index + 1] : null;
            return value != null;
        }

        /// <summary>Runs the method with the <see cref="UcomPreProcessBuildAttribute"/>, if there is one.</summary>
        /// <returns>An error message, or <c>null</c> if the method ran or there is none.</returns>
        internal static string RunPreProcessBuildMethod(string arg)
        {
            const string attribute = nameof(UcomPreProcessBuildAttribute);
            var methods = TypeCache.GetMethodsWithAttribute<UcomPreProcessBuildAttribute>()
                .Where(m => m.IsStatic)
                .ToList();
            if (methods.Count == 0)
                return null;

            if (methods.Count > 1)
            {
                var names = string.Join(", ", methods.Select(MethodName));
                return $"Multiple {attribute} methods found, there should only be one: {names}";
            }

            var method = methods[0];
            var parameters = method.GetParameters();
            if (parameters.Length != 1 || parameters[0].ParameterType != typeof(string))
                return $"Invalid method signature for {attribute}: {MethodName(method)}";

            try
            {
                method.Invoke(null, new object[] { arg });
                return null;
            }
            catch (Exception e)
            {
                // Invoke wraps what the method throws in a TargetInvocationException.
                // The stack trace goes to the log; the returned message is one line.
                var error = (e as TargetInvocationException)?.InnerException ?? e;
                Debug.LogException(error);
                return $"{MethodName(method)} failed: {error.GetType().Name}: {FirstLine(error.Message)}";
            }
        }

        private static string MethodName(MethodBase method) => $"{method.ReflectedType?.FullName}.{method.Name}";
    }

    /// <summary>Names the Builds subdirectory for a build; it does not change the build itself.</summary>
    public enum OutputType
    {
        /// <summary>Build will be outputted to the <c>Builds/Release</c> directory.</summary>
        Release,

        /// <summary>Build will be outputted to the <c>Builds/Debug</c> directory.</summary>
        Debug,
    }

    /// <summary>Marks the method that runs just before each build, with the --pre-build-args string.</summary>
    /// <remarks>There can be only one such method; it must be static and take a single string.</remarks>
    /// <example><c>[UcomPreProcessBuild] public static void PreProcessBuild(string args) { }</c></example>
    [AttributeUsage(AttributeTargets.Method)]
    public class UcomPreProcessBuildAttribute : Attribute { }

    /// <summary>Runs ucom's command files, so ucom can build in an already open Unity editor.</summary>
    [InitializeOnLoad]
    public class EditorCommandWatcher
    {
        // Command and result files are named <prefix><uuid>.json; ucom uses the same names (build_cmd/editor.rs).
        private const string CommandFilePrefix = "build-";
        private const string StartedFileSuffix = "-started.json"; // build-<uuid>-started.json, next to the result.
        private const double PollIntervalSeconds = 1.0;
        private const double CleanupIntervalSeconds = 3600.0;
        private static readonly string CommandDir = Path.Combine(Application.dataPath, "..", "Temp", "ucom-commands");
        private static readonly string ResultDir = Path.Combine(Application.dataPath, "..", "Temp", "ucom-results");
        private static FileSystemWatcher _watcher;
        private static double _lastPollTime;
        private static double _lastCleanupTime;

        // Command files whose read failure has been logged, so a file that stays unreadable
        // is logged once instead of on every poll.
        private static readonly HashSet<string> UnreadableCommandFiles = new();

        // Command files that are answered but could not be deleted; skipped from then on.
        private static readonly HashSet<string> RejectedCommandFiles = new();

        // Commands whose platform this domain has switched, by uuid, with the time of the switch.
        // The domain reload that follows the switch clears it.
        private static readonly Dictionary<string, double> SwitchedAt = new();

        // How long a command waits after a switch for compilation and the domain reload to begin.
        private const double SwitchSettleSeconds = 5.0;

        static EditorCommandWatcher()
        {
            Directory.CreateDirectory(CommandDir);
            Directory.CreateDirectory(ResultDir);

            try
            {
                _watcher = new FileSystemWatcher(CommandDir, "*.json")
                {
                    NotifyFilter = NotifyFilters.FileName | NotifyFilters.LastWrite,
                    EnableRaisingEvents = true
                };

                _watcher.Created += OnCommandFileChanged;
                _watcher.Changed += OnCommandFileChanged;
                // ucom writes command files to a temporary name and renames them into place.
                _watcher.Renamed += OnCommandFileChanged;
            }
            catch (Exception e)
            {
                Debug.LogError($"[Ucom] Failed to initialize command watcher: {e.Message}");
            }

            // Commands written before the editor loaded, or waiting for a domain reload (compilation, a platform
            // switch). Not here: a build during [InitializeOnLoad] runs while the domain is still loading.
            EditorApplication.delayCall += CheckForCommands;
            CleanupOldFiles();

            // Polling also picks up commands while Unity is in the background.
            EditorApplication.update += PollForCommands;
            _lastPollTime = EditorApplication.timeSinceStartup;
            _lastCleanupTime = _lastPollTime;
        }

        private static void OnCommandFileChanged(object sender, FileSystemEventArgs e)
        {
            // Processed on the main thread.
            if (e.FullPath.EndsWith(".json", StringComparison.OrdinalIgnoreCase))
                EditorApplication.delayCall += () => ProcessCommandFile(e.FullPath);
        }

        private static void PollForCommands()
        {
            var now = EditorApplication.timeSinceStartup;
            if (now - _lastPollTime < PollIntervalSeconds)
                return;

            _lastPollTime = now;
            CheckForCommands();

            // An editor can stay open for days without a domain reload.
            if (now - _lastCleanupTime >= CleanupIntervalSeconds)
            {
                _lastCleanupTime = now;
                CleanupOldFiles();
            }
        }

        private static void CheckForCommands()
        {
            if (!Directory.Exists(CommandDir))
                return;

            foreach (var file in Directory.GetFiles(CommandDir, "*.json"))
                ProcessCommandFile(file);
        }

        private static void CleanupOldFiles()
        {
            // Removes leftovers older than one hour: commands that were never processed,
            // results and build logs that ucom stopped waiting for (e.g. after Ctrl+C), and
            // temporary files from interrupted writes.
            var cutoff = DateTime.UtcNow.AddHours(-1);
            var extensions = new[] { ".json", ".log", ".tmp" };

            foreach (var dir in new[] { CommandDir, ResultDir })
            {
                try
                {
                    if (!Directory.Exists(dir))
                        continue;

                    foreach (var file in Directory.GetFiles(dir))
                    {
                        if (extensions.Contains(Path.GetExtension(file), StringComparer.OrdinalIgnoreCase)
                            && File.GetLastWriteTimeUtc(file) < cutoff)
                            File.Delete(file);
                    }
                }
                catch (Exception e)
                {
                    Debug.LogError($"[Ucom] Failed to clean up old files in {dir}: {e.Message}");
                }
            }
        }

        private static void ProcessCommandFile(string commandFilePath)
        {
            if (RejectedCommandFiles.Contains(commandFilePath) || !File.Exists(commandFilePath))
                return;

            string json;
            try
            {
                json = File.ReadAllText(commandFilePath);
                UnreadableCommandFiles.Remove(commandFilePath);
            }
            catch (Exception e)
            {
                // For example locked by another process; tried again on the next poll.
                if (UnreadableCommandFiles.Add(commandFilePath))
                    Debug.LogWarning($"[Ucom] Cannot read command file {commandFilePath}, will retry: {e.Message}");
                return;
            }

            CommandFile command = null;
            string parseError;
            try
            {
                command = JsonUtility.FromJson<CommandFile>(json);
                parseError = command == null ? "The file is empty." : null;
            }
            catch (Exception e) // JsonUtility throws ArgumentException for invalid JSON.
            {
                parseError = e.Message;
            }

            if (parseError != null)
            {
                // Removed rather than tried again: it would fail on every poll,
                // and ucom would wait for a result that never comes.
                Debug.LogError($"[Ucom] Invalid command file {commandFilePath}: {parseError}");
                RejectCommand(commandFilePath,
                    UuidFromCommandFileName(commandFilePath),
                    $"The editor could not read the build command: {parseError}");
                return;
            }

            // A command that waits stays on disk and is tried again on the next poll. Keeping it in
            // memory instead would lose it in the domain reload that follows compilation or a platform switch.
            // MustWait may switch platform, so it is guarded as the build is: ucom waits for a result.
            bool mustWait;
            try
            {
                mustWait = command.command == "build" && MustWait(command);
            }
            catch (Exception e)
            {
                Debug.LogException(e);
                RejectCommand(commandFilePath, command.uuid, $"Unexpected error while preparing the build command: {e.Message}");
                return;
            }

            if (mustWait)
                return;

            // Removed before it runs, so it runs only once: a file that stays would run on every poll.
            if (!TryDeleteFile(commandFilePath))
            {
                RejectCommand(commandFilePath, command.uuid, $"The editor could not remove the command file {commandFilePath}.");
                return;
            }

            if (command.command == "build")
                ProcessBuildCommand(command);
            else
                WriteErrorResult(command.uuid, "UNKNOWN_COMMAND", $"Unknown command: {command.command}");
        }

        /// <summary>True if the command has to wait for play mode to exit, compilation to end or a platform switch.</summary>
        private static bool MustWait(CommandFile cmd)
        {
            if (EditorApplication.isPlaying && cmd.force_play_mode_exit)
            {
                // Play mode exits at the end of the frame.
                EditorApplication.isPlaying = false;
                return true;
            }

            if (EditorApplication.isCompiling && cmd.wait_for_compilation)
                return true;

            return cmd.force_platform_switch && Switching(cmd);
        }

        /// <summary>
        /// Switches to the command's build profile and platform if needed; true while the build has to wait for the
        /// switch.
        /// </summary>
        /// <remarks>
        /// The build runs on a later poll, after the domain reload that follows the switch. In the same call as the
        /// switch, the build would run editor code (build callbacks, the UcomPreProcessBuild method) compiled for the
        /// old platform or scripting defines, and Unity would not reload the domain afterwards either. A command
        /// with a build profile gets that profile active, which brings its platform; a command without one gets
        /// the active profile deactivated, and then its platform. A switch that cannot be made is left to
        /// ValidateAndBuild, which reports it.
        /// </remarks>
        private static bool Switching(CommandFile cmd)
        {
            if (SwitchedAt.TryGetValue(cmd.uuid, out var switchedAt))
                return EditorApplication.isCompiling
                       || EditorApplication.timeSinceStartup - switchedAt < SwitchSettleSeconds;

            if (EditorApplication.isPlaying || EditorApplication.isCompiling
                || !Enum.TryParse(cmd.platform, out BuildTarget target)
                || !TryGetCommandProfile(cmd, out var profile, out _))
                return false;

            // A profile for a platform that is not installed is left to ValidateAndBuild, which reports it.
            var switchProfile = UnityBuilder.ActiveBuildProfile() != profile
                                && (profile == null || UnityBuilder.IsTargetInstalled(target));
            if (!switchProfile && !NeedsPlatformSwitch(profile, target))
                return false;

            // Before the switch, so that ucom shows it and the build log includes it.
            StartBuildLog(cmd, out _, out _);
            if (switchProfile && !UnityBuilder.SwitchBuildProfile(profile))
                return false;

            // Deactivating a profile returns to the platform it was for, which need not be the command's. After a
            // profile switch the command waits for the compilation it requested, also if this switch fails.
            var platformSwitched = NeedsPlatformSwitch(profile, target)
                                   && EditorUserBuildSettings.SwitchActiveBuildTarget(BuildPipeline.GetBuildTargetGroup(target), target);
            if (!switchProfile && !platformSwitched)
                return false;

            SwitchedAt[cmd.uuid] = EditorApplication.timeSinceStartup;
            return true;
        }

        /// <summary>True if a command without a build profile needs a platform switch that can be made.</summary>
        private static bool NeedsPlatformSwitch(Object profile, BuildTarget target) =>
            profile == null && target != EditorUserBuildSettings.activeBuildTarget && UnityBuilder.IsTargetInstalled(target);

        /// <summary>The build profile the command builds with, or <c>null</c> for none.</summary>
        /// <returns><c>false</c>, with an error message, if the command's profile does not load.</returns>
        private static bool TryGetCommandProfile(CommandFile cmd, out Object profile, out string error)
        {
            profile = null;
            error = null;
            return string.IsNullOrEmpty(cmd.build_profile)
                   || UnityBuilder.TryLoadBuildProfile(cmd.build_profile, out profile, out error);
        }

        private static void ProcessBuildCommand(CommandFile cmd)
        {
            // Always answer with a result: ucom waits until one arrives while the editor is running.
            try
            {
                ValidateAndBuild(cmd);
            }
            catch (Exception e)
            {
                Debug.LogException(e);
                WriteErrorResult(cmd.uuid, "INTERNAL_ERROR", $"Unexpected error while processing the build command: {e.Message}");
            }
        }

        private static void ValidateAndBuild(CommandFile cmd)
        {
            // Commands that may wait for these do not get here (MustWait).
            if (EditorApplication.isPlaying)
            {
                WriteErrorResult(cmd.uuid,
                    "IN_PLAY_MODE",
                    "Unity editor is in Play Mode. Use --force to exit play mode.");
                return;
            }

            if (EditorApplication.isCompiling)
            {
                WriteErrorResult(cmd.uuid,
                    "COMPILING",
                    "Unity editor is compiling. Use --force to wait for compilation.");
                return;
            }

            if (!Enum.TryParse(cmd.platform, out BuildTarget target))
            {
                WriteErrorResult(cmd.uuid, "INVALID_PLATFORM", $"Invalid build platform: {cmd.platform}");
                return;
            }

            if (!TryGetCommandProfile(cmd, out var profile, out var profileError))
            {
                WriteErrorResult(cmd.uuid, "INVALID_PROFILE", profileError);
                return;
            }

            // ucom has checked the active profile, so this is a switch that failed (with --force, MustWait has
            // tried it) or a change in the editor since.
            var activeProfile = UnityBuilder.ActiveBuildProfile();
            if (activeProfile != profile)
            {
                WriteErrorResult(cmd.uuid,
                    "PROFILE_MISMATCH",
                    profile != null && !UnityBuilder.IsTargetInstalled(target)
                        ? UnityBuilder.NotInstalledMessage(target)
                        : $"The active build profile in the editor is {UnityBuilder.DescribeProfile(activeProfile)}, not {UnityBuilder.DescribeProfile(profile)}.");
                return;
            }

            // With a profile, the profile decides the platform.
            var active = EditorUserBuildSettings.activeBuildTarget;
            if (profile == null && target != active && !cmd.force_platform_switch)
            {
                WriteErrorResult(cmd.uuid,
                    "PLATFORM_MISMATCH",
                    $"Editor is in {active} mode, but build target is {target}. Use --force to switch platforms.");
                return;
            }

            // With --force, MustWait has switched already, so the switch failed.
            if (profile == null && target != active)
            {
                WriteErrorResult(cmd.uuid,
                    "PLATFORM_SWITCH_FAILED",
                    UnityBuilder.IsTargetInstalled(target)
                        ? $"Failed to switch from {active} to {target}. This may happen if the user cancelled the operation."
                        : UnityBuilder.NotInstalledMessage(target));
                return;
            }

            ExecuteBuild(cmd, active);
        }

        private static void ExecuteBuild(CommandFile cmd, BuildTarget target)
        {
            // Everything the editor logs from where StartBuildLog noted it (before a platform switch, if there
            // was one) is copied to the log file that ucom asked for.
            var hasConsoleLog = StartBuildLog(cmd, out var consoleLogPath, out var logStart);

            var result = new ResultFile { uuid = cmd.uuid, editor_log_path = consoleLogPath };

            // The "[Builder]" lines are appended to the log file directly instead of being read back
            // from the editor log: the editor may write error-level messages to its log only after
            // the build has returned, which is after the log has been copied.
            var builderLines = new StringBuilder();
            try
            {
                Build(cmd, target, result, builderLines);
            }
            catch (Exception e)
            {
                UnityBuilder.SetFailed(result, builderLines, "BUILD_FAILED", $"Build exception: {e.Message}", e.ToString());
            }

            // ucom reads the log only after the result has been written, so it is written in place.
            result.log_written = hasConsoleLog
                                 && TryCopyLogSince(consoleLogPath, logStart, builderLines.ToString(), cmd.log_path);

            // Logged after the copy, so the lines appear in the log file only once.
            UnityBuilder.LogBuilderLines(result, builderLines);

            WriteResult(result);
        }

        /// <summary>Builds for the active platform and build profile (ValidateAndBuild has checked them), filling in <paramref name="result"/>.</summary>
        /// <param name="builderLines">Receives the "[Builder]" lines for the log: errors and the build report.</param>
        private static void Build(CommandFile cmd, BuildTarget target, ResultFile result, StringBuilder builderLines)
        {
            if (!UnityBuilder.TryGetBuildLocationPath(cmd.output_path, Application.productName, target, out var path))
            {
                UnityBuilder.SetFailed(result, builderLines, "BUILD_FAILED", $"Build target '{target}' is not supported for building.");
                return;
            }

            // The log file is left out of the report: ucom prints its path once it has moved the log into place.
            var buildProfile = UnityBuilder.ActiveBuildProfile();
            UnityBuilder.BuildPlayer(path,
                UnityBuilder.ScenesToBuild(buildProfile),
                target,
                buildProfile,
                (BuildOptions)cmd.build_options,
                null,
                cmd.pre_build_args,
                null,
                result,
                builderLines);
        }

        /// <summary>Notes where the command's part of the editor log starts, and tells ucom (the started file).</summary>
        /// <remarks>
        /// Done once per command: before a platform switch, if there is one; the build after the domain reload reads
        /// the started file back, so that ucom's progress and the build log include the switch.
        /// </remarks>
        /// <returns><c>false</c> if the editor writes no log file.</returns>
        private static bool StartBuildLog(CommandFile cmd, out string logPath, out long logStart)
        {
            var startedPath = Path.Combine(ResultDir, $"{CommandFilePrefix}{cmd.uuid}{StartedFileSuffix}");
            try
            {
                if (File.Exists(startedPath))
                {
                    var started = JsonUtility.FromJson<StartedFile>(File.ReadAllText(startedPath));
                    logPath = started.editor_log_path;
                    logStart = started.log_start;
                    return !string.IsNullOrEmpty(logPath);
                }
            }
            catch (Exception e)
            {
                Debug.LogWarning($"[Ucom] Cannot read {startedPath}, starting the build log anew: {e.Message}");
            }

            var hasLog = TryGetConsoleLogEnd(out logPath, out logStart);
            UnityBuilder.WriteJsonFile(new StartedFile { uuid = cmd.uuid, editor_log_path = logPath, log_start = logStart }, startedPath);
            return hasLog;
        }

        /// <summary>Gets the path and current length of the log file the editor writes to.</summary>
        /// <returns><c>false</c> if the editor does not write a log file, or its length is unknown.</returns>
        private static bool TryGetConsoleLogEnd(out string path, out long length)
        {
            path = null;
            length = 0;
            try
            {
                var info = new FileInfo(Application.consoleLogPath);
                if (!info.Exists)
                    return false;

                path = info.FullName;
                length = info.Length;
                return true;
            }
            catch (Exception)
            {
                // No log file (e.g. -logFile -), or an invalid path.
                return false;
            }
        }

        /// <summary>Copies the log after <paramref name="startOffset"/> to the destination, then the trailer.</summary>
        private static bool TryCopyLogSince(string sourcePath, long startOffset, string trailer, string destinationPath)
        {
            if (string.IsNullOrEmpty(destinationPath))
                return false;

            try
            {
                // The editor keeps the log open for writing, so it has to be shared.
                using var source = new FileStream(sourcePath,
                    FileMode.Open,
                    FileAccess.Read,
                    FileShare.ReadWrite | FileShare.Delete);
                using var destination = new FileStream(destinationPath, FileMode.Create, FileAccess.Write);

                // Start from the beginning if the log was truncated or replaced during the build.
                source.Seek(startOffset <= source.Length ? startOffset : 0, SeekOrigin.Begin);
                source.CopyTo(destination);

                var trailerBytes = Encoding.UTF8.GetBytes(trailer);
                destination.Write(trailerBytes, 0, trailerBytes.Length);
                return true;
            }
            catch (Exception e)
            {
                Debug.LogWarning($"[Ucom] Failed to write build log to {destinationPath}: {e.Message}");
                return false;
            }
        }

        /// <summary>Returns the uuid in a command file name (<c>build-&lt;uuid&gt;.json</c>), or <c>null</c>.</summary>
        private static string UuidFromCommandFileName(string commandFilePath)
        {
            var name = Path.GetFileNameWithoutExtension(commandFilePath);
            if (!name.StartsWith(CommandFilePrefix, StringComparison.Ordinal))
                return null;

            var uuid = name.Substring(CommandFilePrefix.Length);
            return Guid.TryParse(uuid, out _) ? uuid : null;
        }

        /// <summary>Removes a command file that will not run, and answers it, so that ucom stops waiting.</summary>
        /// <remarks>A file that cannot be removed is skipped from then on; without a uuid there is no one to answer.</remarks>
        private static void RejectCommand(string commandFilePath, string uuid, string message)
        {
            if (!TryDeleteFile(commandFilePath))
                RejectedCommandFiles.Add(commandFilePath);
            if (uuid != null)
                WriteErrorResult(uuid, "INTERNAL_ERROR", message);
        }

        private static bool TryDeleteFile(string path)
        {
            try
            {
                File.Delete(path);
                return true;
            }
            catch (Exception e)
            {
                Debug.LogError($"[Ucom] Failed to delete {path}: {e.Message}");
                return false;
            }
        }

        private static void WriteErrorResult(string uuid, string errorCode, string message) =>
            WriteResult(new ResultFile { uuid = uuid, status = "error", error_code = errorCode, message = message });

        private static void WriteResult(ResultFile result) =>
            UnityBuilder.WriteJsonFile(result, Path.Combine(ResultDir, $"{CommandFilePrefix}{result.uuid}.json"));
    }

    // The command ucom sends (EditorCommand in build_cmd/editor.rs). Its timestamp and
    // development_build fields are not used here; JsonUtility skips fields this class does not have.
    [Serializable]
    [SuppressMessage("ReSharper", "InconsistentNaming")]
    public class CommandFile
    {
        public string command;
        public string uuid;
        public string platform;
        public string output_path;
        public string log_path;
        public int build_options;
        public bool force_platform_switch;
        public bool force_play_mode_exit;
        public bool wait_for_compilation;
        public string pre_build_args;
        public string build_profile; // Asset path; empty for none.
    }

    // Written when the editor starts a build command (StartedFile in build_cmd/editor.rs): the log ucom follows meanwhile.
    [Serializable]
    [SuppressMessage("ReSharper", "InconsistentNaming")]
    public class StartedFile
    {
        public string uuid;
        public string editor_log_path; // Empty if the editor writes no log file.
        public long log_start;
    }

    // The result ucom reads (BuildResult in build_cmd/result.rs), for builds in a new Unity process and in an open editor.
    [Serializable]
    [SuppressMessage("ReSharper", "InconsistentNaming")]
    public class ResultFile
    {
        public string uuid;
        public string status;
        public string message;
        public string error_code;
        public float build_time_seconds;
        public string output_path;
        public string build_result;
        public string platform;
        public ulong total_size;
        public int total_errors;
        public int total_warnings;
        public bool log_written;
        public string editor_log_path;
    }
}
#else
#error "Ucom command line building is not supported for this version of Unity; version 2021.3 or newer is required."
#endif // UNITY_2021_3_OR_NEWER
