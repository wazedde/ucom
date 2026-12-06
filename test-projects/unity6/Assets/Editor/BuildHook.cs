using System;
using UnityEngine;

/// <summary>
/// The pre-build hook that ucom runs before each build, with the --pre-build-args string.
/// Pass --pre-build-args fail to make it throw, which must fail the build.
/// It also logs whether the editor code was compiled with the scripting define of the
/// 'macOS Development' build profile, which shows that the profile was active from the start.
/// </summary>
/// <remarks>Needs the ucom builder script (`ucom add builder`), which defines the attribute.</remarks>
public static class BuildHook
{
    [Ucom.UcomPreProcessBuild]
    public static void PreProcessBuild(string args)
    {
#if UCOM_PROFILE_DEVELOPMENT
        const bool developmentProfile = true;
#else
        const bool developmentProfile = false;
#endif
        Debug.Log($"[Unity6Project] Pre-build hook ran with args: '{args}', development profile define: {developmentProfile}");
        if (args == "fail")
            throw new InvalidOperationException("The pre-build hook was asked to fail");
    }
}
