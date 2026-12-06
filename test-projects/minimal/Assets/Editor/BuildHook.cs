using System;
using UnityEditor.Build;
using UnityEditor.Build.Reporting;
using UnityEngine;

/// <summary>
/// A standard pre-build hook that reads the --pre-build-args string, which ucom sets as the
/// UCOM_PRE_BUILD_ARGS environment variable while its builds run. Pass --pre-build-args fail to make
/// it fail the build.
/// </summary>
public class BuildHook : IPreprocessBuildWithReport
{
    public int callbackOrder => 0;

    public void OnPreprocessBuild(BuildReport report)
    {
        var args = Environment.GetEnvironmentVariable("UCOM_PRE_BUILD_ARGS");
        Debug.Log($"[MinimalProject] Pre-build hook ran with args: '{args}'");
        if (args == "fail")
            throw new BuildFailedException("The pre-build hook was asked to fail");
    }
}
