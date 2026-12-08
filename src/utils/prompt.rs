//! Asking the user a question in the terminal.

use std::io::{BufRead, IsTerminal, Write};

use anyhow::{Context, bail};

/// Whether the user can be asked a question: stdin is a terminal.
pub fn can_ask() -> bool {
    std::io::stdin().is_terminal()
}

/// Asks a yes/no question on stderr and reads the answer from stdin. Only `y` or `yes` (any
/// case) is a yes; anything else, including an empty line, is a no.
///
/// Fails when the user cannot be asked ([`can_ask`]), so a script never waits for an answer that cannot come;
/// commands offer `-y` for that.
pub fn confirm(question: &str) -> anyhow::Result<bool> {
    if !can_ask() {
        bail!("Cannot ask \"{question}\": input is not a terminal. Add -y to answer yes");
    }

    let mut stderr = std::io::stderr();
    write!(stderr, "{question} [y/N] ")?;
    stderr.flush()?;

    let mut answer = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut answer)
        .context("Cannot read the answer")?;
    Ok(is_yes(&answer))
}

fn is_yes(answer: &str) -> bool {
    matches!(answer.trim().to_lowercase().as_str(), "y" | "yes")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_y_or_yes_is_a_yes() {
        assert!(is_yes("y\n"));
        assert!(is_yes(" YES \n"));
        assert!(!is_yes("\n"));
        assert!(!is_yes("n\n"));
        assert!(!is_yes("yep\n"));
    }
}
