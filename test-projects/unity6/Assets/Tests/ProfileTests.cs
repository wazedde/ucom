using NUnit.Framework;
using UnityEngine;

/// <summary>
/// Checks whether the code was compiled with the scripting define of the 'macOS Development' build profile.
/// A run selects the test that applies with --categories: 'DevelopmentProfile' with that profile active,
/// 'NoProfile' without one.
/// </summary>
public class ProfileTests
{
#if UCOM_PROFILE_DEVELOPMENT
    private const bool Defined = true;
#else
    private const bool Defined = false;
#endif

    [Test]
    [Category("DevelopmentProfile")]
    public void HasTheDevelopmentProfileDefine()
    {
        Log();
        Assert.IsTrue(Defined, "UCOM_PROFILE_DEVELOPMENT is not defined");
    }

    [Test]
    [Category("NoProfile")]
    public void HasNoProfileDefine()
    {
        Log();
        Assert.IsFalse(Defined, "UCOM_PROFILE_DEVELOPMENT is defined");
    }

    private static void Log() =>
        Debug.Log($"[Unity6Project] UCOM_PROFILE_DEVELOPMENT defined: {Defined}, editor: {Application.isEditor}, development build: {Debug.isDebugBuild}");
}
