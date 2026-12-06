using NUnit.Framework;
using UnityEngine;

/// <summary>Reports whether the code was compiled with the define of the 'macOS Development' build profile.</summary>
public class ProfileTests
{
    [Test]
    public void ReportsProfileDefine()
    {
#if UCOM_PROFILE_DEVELOPMENT
        const bool defined = true;
#else
        const bool defined = false;
#endif
        Debug.Log($"[Unity6Project] UCOM_PROFILE_DEVELOPMENT defined: {defined}, editor: {Application.isEditor}, development build: {Debug.isDebugBuild}");
        Assert.Pass();
    }
}
