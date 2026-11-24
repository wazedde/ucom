//! Highlighting option names and quoted values inside help texts.
//!
//! Clap styles the option and command names in its lists, but not the words inside help texts. This
//! colours them there too, in the literal style of `cli::HELP_STYLES`: option names such as
//! `--quiet` or `-y`, and values in single quotes such as `'auto'` (the quotes stay, so the text
//! reads the same without colour). Clap removes the styling when it writes without colour, and
//! when the text is read as plain text (completion scripts).

use clap::Command;
use clap::builder::styling::Style;

/// Returns `command` with option names and quoted values highlighted in every help text, of the
/// command itself, its arguments and its subcommands.
pub fn with_highlighted_help(command: Command, style: Style) -> Command {
    let command = match command.get_about().map(ToString::to_string) {
        Some(about) => command.about(highlight(&about, style)),
        None => command,
    };
    let command = match command.get_long_about().map(ToString::to_string) {
        Some(about) => command.long_about(highlight(&about, style)),
        None => command,
    };
    command
        .mut_args(|arg| {
            let arg = match arg.get_help().map(ToString::to_string) {
                Some(help) => arg.help(highlight(&help, style)),
                None => arg,
            };
            match arg.get_long_help().map(ToString::to_string) {
                Some(help) => arg.long_help(highlight(&help, style)),
                None => arg,
            }
        })
        .mut_subcommands(|sub| with_highlighted_help(sub, style))
}

/// Highlights option names and single-quoted values in `text` with `style`.
///
/// - An option name starts after whitespace, `(`, `[` or at the start: `--` and a letter, then
///   letters, digits and `-` (`--force-editor-build`), or `-` and one letter that is not followed
///   by another letter or digit (`-y`). Unity's own arguments (`-buildTarget`) are left alone.
/// - A quoted value opens with `'` after whitespace, `(` or at the start, and closes with `'`
///   before whitespace, punctuation or the end. So the apostrophe in "project's" or "don't" does not
///   count.
///
/// The style covers the whole word around a match, from whitespace to whitespace, quotes and
/// punctuation included (`'auto'`, `(--yes)`). Clap wraps help text where the style changes as
/// well as at spaces, so a style change inside a word would let a line end in a lone quote.
fn highlight(text: &str, style: Style) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() + 32);
    let mut written = 0;
    let mut i = 0;
    while i < chars.len() {
        let at_word_start = i == 0 || {
            let before = chars[i - 1];
            before.is_whitespace() || before == '(' || before == '['
        };
        let matched = at_word_start
            .then(|| {
                option_end(&chars, i).or_else(|| {
                    (chars[i] == '\'')
                        .then(|| closing_quote(&chars, i))
                        .flatten()
                        .map(|close| close + 1)
                })
            })
            .flatten();
        let Some(end) = matched else {
            i += 1;
            continue;
        };

        let word_start = (written..i)
            .rev()
            .find(|&j| chars[j].is_whitespace())
            .map_or(written, |j| j + 1);
        let word_end = (end..chars.len())
            .find(|&j| chars[j].is_whitespace())
            .unwrap_or(chars.len());
        out.extend(&chars[written..word_start]);
        push_styled(&mut out, &chars[word_start..word_end], style);
        written = word_end;
        i = word_end;
    }
    out.extend(&chars[written..]);
    out
}

/// The end of an option name that starts at `start`, if one does.
fn option_end(chars: &[char], start: usize) -> Option<usize> {
    let rest = &chars[start..];
    match rest {
        ['-', '-', first, ..] if first.is_ascii_alphabetic() => {
            let len = 2 + rest[2..]
                .iter()
                .take_while(|c| c.is_ascii_alphanumeric() || **c == '-')
                .count();
            // A name does not end in '-' (as in "--foo-" at a line break).
            let len = len - rest[..len].iter().rev().take_while(|c| **c == '-').count();
            Some(start + len)
        }
        ['-', letter, next, ..]
            if letter.is_ascii_alphabetic() && !next.is_ascii_alphanumeric() =>
        {
            Some(start + 2)
        }
        ['-', letter] if letter.is_ascii_alphabetic() => Some(start + 2),
        _ => None,
    }
}

/// The position of the quote that closes the one at `open`, if there is one.
fn closing_quote(chars: &[char], open: usize) -> Option<usize> {
    let first = *chars.get(open + 1)?;
    if first.is_whitespace() || first == '\'' {
        return None;
    }
    (open + 1..chars.len()).find(|&j| {
        chars[j] == '\''
            && !chars[j - 1].is_whitespace()
            && chars
                .get(j + 1)
                .is_none_or(|&c| c.is_whitespace() || ".,;:!?)]".contains(c))
    })
}

fn push_styled(out: &mut String, text: &[char], style: Style) {
    out.push_str(&style.render().to_string());
    out.extend(text);
    out.push_str(&style.render_reset().to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Marks highlighted text with `<>` instead of escape codes, for readable assertions.
    fn marked(text: &str) -> String {
        let style = Style::new().bold();
        highlight(text, style)
            .replace(&style.render().to_string(), "<")
            .replace(&style.render_reset().to_string(), ">")
    }

    #[test]
    fn option_names_are_highlighted() {
        assert_eq!(marked("See --quiet."), "See <--quiet.>");
        assert_eq!(
            marked("Use -y to skip (or --yes)"),
            "Use <-y> to skip (or <--yes)>"
        );
        assert_eq!(marked("(--yes)"), "<(--yes)>");
        assert_eq!(
            marked("with --force-editor-build"),
            "with <--force-editor-build>"
        );
        assert_eq!(marked("-n first"), "<-n> first");
    }

    #[test]
    fn other_dashes_are_left_alone() {
        assert_eq!(marked("Windows 32-bit"), "Windows 32-bit");
        assert_eq!(
            marked("pass -buildTarget to Unity"),
            "pass -buildTarget to Unity"
        );
        assert_eq!(marked("after -- the arguments"), "after -- the arguments");
        assert_eq!(marked("a - b"), "a - b");
    }

    #[test]
    fn quoted_values_are_highlighted_with_their_quotes() {
        assert_eq!(
            marked("'auto' colours; 'always' and 'never' ignore it"),
            "<'auto'> colours; <'always'> and <'never'> ignore it"
        );
        assert_eq!(
            marked("(e.g., 'ucom editor list')."),
            "(e.g., <'ucom editor list').>"
        );
        assert_eq!(marked("Use '!' prefix"), "Use <'!'> prefix");
    }

    #[test]
    fn the_style_covers_whole_words_so_wrapping_cannot_split_them() {
        // Clap may break a line where the style changes; that must never be inside a word.
        assert_eq!(
            marked("defaults to '<DIR>/Builds/<TARGET>': 'Debug' (or --yes),"),
            "defaults to <'<DIR>/Builds/<TARGET>':> <'Debug'> (or <--yes),>"
        );
    }

    #[test]
    fn apostrophes_are_not_quotes() {
        assert_eq!(
            marked("the project's active target, Hub's history"),
            "the project's active target, Hub's history"
        );
        assert_eq!(marked("don't 'stop' here"), "don't <'stop'> here");
        assert_eq!(marked("an ' unmatched quote"), "an ' unmatched quote");
    }
}
