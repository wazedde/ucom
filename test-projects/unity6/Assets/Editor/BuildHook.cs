using System;
using UnityEditor.Build;
using UnityEditor.Build.Reporting;
using UnityEngine;

/// <summary>
/// A standard pre-build hook that reads the --pre-build-args string, which ucom sets as the
/// UCOM_PRE_BUILD_ARGS environment variable while its builds run. Pass --pre-build-args fail to make
/// it fail the build.
/// It also logs whether the editor code was compiled with the scripting define of the
/// 'macOS Development' build profile, which shows that the profile was active from the start.
/// </summary>
public class BuildHook : IPreprocessBuildWithReport
{
    public int callbackOrder => 0;

    public void OnPreprocessBuild(BuildReport report)
    {
#if UCOM_PROFILE_DEVELOPMENT
        const bool developmentProfile = true;
#else
        const bool developmentProfile = false;
#endif
        var args = Environment.GetEnvironmentVariable("UCOM_PRE_BUILD_ARGS");
        Debug.Log($"[Unity6Project] Pre-build hook ran with args: '{args}', development profile define: {developmentProfile}");
        if (args == "fail")
            throw new BuildFailedException("The pre-build hook was asked to fail");
    }
}
