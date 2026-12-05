use crate::style_definitions::{Styled, Tone};
use std::borrow::Cow;
use std::fmt::{self, Display, Formatter};
use std::io::IsTerminal;
use yansi::Paint;
use yansi::hyperlink::HyperlinkExt;

/// Represents the level of a header.
#[allow(dead_code)]
pub enum HeaderLevel {
    H1 = 1,
    H2 = 2,
    H3 = 3,
    H4 = 4,
}

impl HeaderLevel {
    /// Returns the header level as a string.
    pub const fn as_str(&self) -> &str {
        match self {
            HeaderLevel::H1 => "#",
            HeaderLevel::H2 => "##",
            HeaderLevel::H3 => "###",
            HeaderLevel::H4 => "####",
        }
    }
}

/// A utility for printing messages to the terminal or in Markdown format.
pub enum Report {
    /// Prints to the terminal.
    Terminal,
    /// Prints in Markdown format.
    Markdown,
    /// Does not print anything.
    Null,
}

#[allow(dead_code)]
pub enum WrapMode {
    /// Wraps text to the terminal width.
    TerminalWidth,
    /// Wraps text to the given fixed width.
    FixedWidth(usize),
    /// Does not wrap text.
    None,
}

#[allow(dead_code)]
impl Report {
    /// Markdown for a command's `--report` option, which also turns colour off; the terminal
    /// otherwise.
    pub fn new(markdown: bool) -> Self {
        if markdown {
            yansi::disable();
            Report::Markdown
        } else {
            Report::Terminal
        }
    }

    /// Returns the `Report` instance based on the given condition.
    /// If the condition is true, it returns `self`, otherwise it returns `Report::Null`.
    pub const fn when(&self, condition: bool) -> &Self {
        if condition { self } else { &Report::Null }
    }

    /// Prints a header.
    pub fn header(&self, text: impl Display, level: HeaderLevel) -> &Self {
        match self {
            Report::Terminal => println!("{}", text.bold_all()),
            Report::Markdown => println!("{} {}\n", level.as_str(), text),
            Report::Null => {}
        }
        self
    }

    /// Prints a heading that starts one of several sections: an H1 header in Markdown, a rule with
    /// the title on the terminal, such as `── title ─────`.
    pub fn section(&self, title: impl Display) -> &Self {
        match self {
            Report::Terminal => println!("{}", Rule(title)),
            Report::Markdown => println!("# {title}\n"),
            Report::Null => {}
        }
        self
    }

    /// Text linked to a URL: a Markdown link in Markdown, otherwise [`Linked`].
    pub fn link<T: Display, U: Display>(&self, text: T, url: U) -> impl Display + use<T, U> {
        ReportLink {
            link: Linked { text, url },
            markdown: self.is_markdown(),
        }
    }

    /// Prints a list item.
    pub fn list_item(&self, text: impl Display) -> &Self {
        match self {
            Report::Terminal => println!("  {text}"),
            Report::Markdown => println!("- {text}"),
            Report::Null => {}
        }
        self
    }

    /// Prints a marked item.
    pub fn marked_item(&self, text: impl Display, mark: impl Display) -> &Self {
        match self {
            Report::Terminal => println!("{mark} {text}"),
            Report::Markdown => println!("- {text}"),
            Report::Null => {}
        }
        self
    }

    /// Prints a paragraph.
    pub fn paragraph(&self, text: impl Display) -> &Self {
        match self {
            Report::Markdown | Report::Terminal => println!("{text}"),
            Report::Null => {}
        }
        self
    }

    /// Prints a blank line.
    pub fn blank_line(&self) -> &Self {
        match self {
            Report::Markdown | Report::Terminal => println!(),
            Report::Null => {}
        }
        self
    }

    /// Wraps the given text to the specified wrap mode.
    pub fn wrap_text<'a>(&self, text: &'a str, wrap_mode: WrapMode) -> Cow<'a, str> {
        match (self, &wrap_mode) {
            (Report::Terminal, WrapMode::TerminalWidth) => word_wrap_to_terminal_width(text),
            (Report::Terminal, WrapMode::FixedWidth(width)) => word_wrap(text, *width),
            (Report::Markdown, WrapMode::FixedWidth(width)) => word_wrap(text, *width),
            _ => Cow::Borrowed(text),
        }
    }
    /// Formats links in the given text.
    pub fn format_links<'a>(&self, text: &'a str) -> Cow<'a, str> {
        match self {
            Report::Terminal => convert_html_links(text, |anchor, url| {
                format!("{}: {url}", trim_anchor(anchor))
            }),
            Report::Markdown => {
                convert_html_links(text, |anchor, url| format!("[{anchor}]({url})"))
            }
            Report::Null => Cow::Borrowed(text),
        }
    }

    /// Formats links in the given text using the given styles. On the terminal, pass the result
    /// through [`word_wrap`] (as [`wrap_text`](Self::wrap_text) does), which turns the unbreakable
    /// spaces in links into normal ones.
    pub fn render_links<'a>(
        &self,
        text: &'a str,
        anchor_tone: Tone,
        url_tone: Tone,
    ) -> Cow<'a, str> {
        match self {
            // The link's text and URL are joined by unbreakable spaces, so wrapping keeps them on
            // one line.
            Report::Terminal => convert_html_links(text, |anchor, url| {
                format!(
                    "{anchor}:{UNBREAKABLE_SPACE}{url}",
                    anchor = trim_anchor(anchor)
                        .replace(' ', UNBREAKABLE_SPACE.encode_utf8(&mut [0; 4]))
                        .tone(anchor_tone),
                    url = url.tone(url_tone)
                )
            }),
            Report::Markdown => {
                convert_html_links(text, |anchor, url| format!("[{anchor}]({url})"))
            }
            Report::Null => Cow::Borrowed(text),
        }
    }
}

#[allow(dead_code)]
impl Report {
    pub const fn is_markdown(&self) -> bool {
        matches!(self, Report::Markdown)
    }

    pub const fn is_terminal(&self) -> bool {
        matches!(self, Report::Terminal)
    }

    pub const fn is_null(&self) -> bool {
        matches!(self, Report::Null)
    }
}

/// Converts HTML anchor tags into a custom formatted link representation.
///
/// This function takes a string containing HTML content and converts
/// any anchor tags (`<a href="...">...</a>`) using a user-supplied formatter closure.
/// The formatter receives the anchor text and URL and returns the desired output format.
///
/// Example usage:
/// - Markdown: `convert_html_links(text, |anchor, url| format!("[{}]({})", anchor, url))`
/// - Plain text: `convert_html_links(text, |anchor, url| format!("{} ({})", anchor, url))`
///
/// Note:
/// - Uses regular expressions to find and replace anchor tags.
/// - Does not handle nested anchor tags or malformed HTML.
/// - Any content outside valid anchor tags remains unmodified.
///
/// # Arguments
/// * `text` - The input HTML string.
/// * `formatter` - A closure that takes anchor text and URL, returning the formatted string.
///
/// # Returns
/// A `Cow<str>` with anchor tags replaced by the formatter output.
pub fn convert_html_links<F>(text: &str, formatter: F) -> Cow<'_, str>
where
    F: Fn(&str, &str) -> String,
{
    use regex::Regex;
    use std::sync::LazyLock;
    static HTML_LINK_REGEX: LazyLock<Regex> = LazyLock::new(|| {
        // Match any anchor tag with a valid URL.
        // E.g. <a target="_blank" href="https://example.com">Example</a>
        Regex::new(r#"<a\s+[^>]*href="([^"]+)"[^>]*>([^<]+)</a>"#).expect("Invalid regex")
    });

    HTML_LINK_REGEX.replace_all(text, |caps: &regex::Captures| {
        let url = &caps[1];
        let anchor_text = &caps[2];
        formatter(anchor_text, url)
    })
}

/// Anchor text without trailing punctuation, which would clash with the `: url` after it.
fn trim_anchor(anchor: &str) -> &str {
    anchor.trim_end_matches(['.', ':', ' '])
}

/// Joins words that [`word_wrap`] keeps on one line, such as a link's text and its URL. The
/// wrapped text has a normal space in its place.
pub const UNBREAKABLE_SPACE: char = '\u{A0}';

/// Wraps text at spaces to lines of at most `width` characters; a longer word gets a line of
/// its own. Words joined by [`UNBREAKABLE_SPACE`] count as one.
pub fn word_wrap(text: &str, width: usize) -> Cow<'_, str> {
    if !text.contains(UNBREAKABLE_SPACE) && text.chars().count() <= width {
        return Cow::Borrowed(text);
    }

    let mut lines = Vec::new();
    let mut current_line = String::new();
    let mut current_len = 0;

    let words = text
        .split(|c: char| c.is_whitespace() && c != UNBREAKABLE_SPACE)
        .filter(|word| !word.is_empty());
    for word in words {
        let word_len = word.chars().count();
        if current_line.is_empty() {
            current_line.push_str(word);
            current_len = word_len;
        } else if current_len + 1 + word_len <= width {
            current_line.push(' ');
            current_line.push_str(word);
            current_len += 1 + word_len;
        } else {
            lines.push(std::mem::take(&mut current_line));
            current_line.push_str(word);
            current_len = word_len;
        }
    }
    if !current_line.is_empty() {
        lines.push(current_line);
    }

    Cow::Owned(lines.join("\n").replace(UNBREAKABLE_SPACE, " "))
}

pub fn word_wrap_to_terminal_width(text: &str) -> Cow<'_, str> {
    word_wrap(text, terminal_width())
}

/// The terminal's width in columns, or 80 when it is unknown.
pub fn terminal_width() -> usize {
    crossterm::terminal::size()
        .ok()
        .map(|(w, _)| usize::from(w))
        .filter(|&w| w > 0)
        .unwrap_or(80)
}

/// Whether hyperlinks are written: only to a terminal (forced colour must not put link codes in
/// logs), and only while styling is on (yansi writes no link codes without it).
pub fn links_enabled() -> bool {
    yansi::is_enabled() && std::io::stdout().is_terminal()
}

/// Text linked to a URL. A hyperlink when [`links_enabled`]; otherwise the text, ` - ` and the
/// URL, so the URL is kept in a pipe, a file, or a terminal without colour.
pub struct Linked<T, U> {
    pub text: T,
    pub url: U,
}

impl<T: Display, U: Display> Display for Linked<T, U> {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        if links_enabled() {
            write!(f, "{}", self.text.link(&self.url))
        } else {
            write!(f, "{} - {}", self.text, self.url.tone(Tone::Link))
        }
    }
}

/// A [`Linked`] that is a Markdown link in a Markdown report.
struct ReportLink<T, U> {
    link: Linked<T, U>,
    markdown: bool,
}

impl<T: Display, U: Display> Display for ReportLink<T, U> {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        if self.markdown {
            write!(f, "[{}]({})", self.link.text, self.link.url)
        } else {
            self.link.fmt(f)
        }
    }
}

/// A rule with a title, such as `── title ─────`. As wide as the terminal, at most 120 columns,
/// or 72 columns when output is not a terminal.
struct Rule<T>(T);

impl<T: Display> Display for Rule<T> {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        let width = if std::io::stdout().is_terminal() {
            terminal_width().min(120)
        } else {
            72
        };
        let title = self.0.to_string();
        // "── " before the title and a space after it.
        let fill = width.saturating_sub(title.chars().count() + 4).max(3);
        write!(
            f,
            "{} {} {}",
            "──".tone(Tone::Muted),
            title.bold(),
            "─".repeat(fill).tone(Tone::Muted)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_wrap_keeps_words_joined_by_unbreakable_spaces_together() {
        let text = format!(
            "Please update. Read{UNBREAKABLE_SPACE}more:{UNBREAKABLE_SPACE}https://example.com/a/long/path"
        );
        assert_eq!(
            word_wrap(&text, 30),
            "Please update.\nRead more: https://example.com/a/long/path"
        );
    }

    #[test]
    fn word_wrap_leaves_short_text_alone() {
        assert_eq!(word_wrap("Short text.", 30), "Short text.");
        assert_eq!(word_wrap("a b c d", 3), "a b\nc d");
    }
}
