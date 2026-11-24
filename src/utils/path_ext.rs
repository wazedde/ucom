use std::borrow::Cow;
use std::fmt::{Display, Formatter};
use std::path::Path;

/// An extension trait for paths that provides methods to normalize paths for the current platform.
pub trait PlatformConsistentPathExt {
    /// Returns a normalized path for the current platform.
    ///
    /// On Windows, this replaces `/` with `\` separators. If replacement occurs,
    /// a new `PathBuf` is allocated and returned via `Cow::Owned`.
    /// On non-Windows platforms, or on Windows if no `/` separators are present,
    /// this returns a `Cow::Borrowed` referencing the original path slice, performing no allocations.
    ///
    /// Note: Uses `to_string_lossy` internally on Windows, potentially replacing
    /// invalid UTF-8 sequences.
    fn normalized(&self) -> Cow<'_, Path>;

    /// Returns an object that implements `Display` for the normalized path.
    ///
    /// This allows displaying the path consistent with platform conventions
    /// without necessarily allocating a `String` if the path doesn't need changes.
    ///
    /// ```rust
    /// use std::path::Path;
    /// // Assuming PlatformConsistentPathExt is in scope
    /// let p = Path::new("foo/bar");
    /// // On Windows, prints "foo\bar"
    /// // On Linux/macOS, prints "foo/bar"
    /// println!("{}", p.normalized_display());
    /// ```
    fn normalized_display(&self) -> impl Display + '_ {
        struct PathDisplay<'a>(Cow<'a, Path>);

        impl Display for PathDisplay<'_> {
            fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
                self.0.display().fmt(f)
            }
        }

        PathDisplay(self.normalized())
    }

    /// Returns the normalized path for a suggested command, quoted when a shell would otherwise
    /// split or interpret it, so the command still works when pasted.
    fn command_arg(&self) -> String {
        shell_quoted(&self.normalized_display().to_string())
    }
}

/// Characters a shell leaves alone in an unquoted argument.
fn is_shell_safe(c: char) -> bool {
    c.is_ascii_alphanumeric() || "_-./:@+=,".contains(c) || (cfg!(windows) && c == '\\')
}

/// Quotes `arg` for the platform's usual shell if it has characters that shell treats specially.
/// On Unix in single quotes, with an embedded `'` written as `'\''`; on Windows in double quotes
/// (Windows paths cannot contain `"`).
fn shell_quoted(arg: &str) -> String {
    if !arg.is_empty() && arg.chars().all(is_shell_safe) {
        return arg.to_owned();
    }
    if cfg!(windows) {
        format!("\"{arg}\"")
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

impl PlatformConsistentPathExt for Path {
    fn normalized(&self) -> Cow<'_, Path> {
        #[cfg(target_os = "windows")]
        {
            let path = self.to_string_lossy();
            if path.contains('/') {
                return Cow::Owned(path.replace('/', "\\").into());
            }
        }

        Cow::Borrowed(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "windows")]
    fn normalized_display_uses_the_platform_separator() {
        let display = |path: &str| Path::new(path).normalized_display().to_string();
        assert_eq!(display("foo/bar"), "foo\\bar");
        assert_eq!(display("foo\\bar"), "foo\\bar");
        assert_eq!(display("foo\\bar/baz"), "foo\\bar\\baz");
    }

    #[test]
    fn command_arg_leaves_a_plain_path_alone() {
        assert_eq!(
            Path::new("Games/My-Game_2").command_arg(),
            "Games/My-Game_2"
        );
    }

    #[test]
    #[cfg(not(target_os = "windows"))]
    fn command_arg_quotes_shell_characters_on_unix() {
        assert_eq!(Path::new("My Game").command_arg(), "'My Game'");
        assert_eq!(Path::new("Foo&Bar").command_arg(), "'Foo&Bar'");
        assert_eq!(Path::new("a$b").command_arg(), "'a$b'");
        assert_eq!(Path::new("It's").command_arg(), "'It'\\''s'");
    }

    #[test]
    #[cfg(target_os = "windows")]
    fn command_arg_quotes_shell_characters_on_windows() {
        assert_eq!(Path::new("My Game").command_arg(), "\"My Game\"");
        assert_eq!(Path::new("Foo&Bar").command_arg(), "\"Foo&Bar\"");
        assert_eq!(Path::new(r"C:\Games\Foo").command_arg(), r"C:\Games\Foo");
    }

    #[test]
    #[cfg(not(target_os = "windows"))]
    fn normalized_display_uses_the_platform_separator() {
        assert_eq!(
            Path::new("foo/bar").normalized_display().to_string(),
            "foo/bar"
        );
    }
}
