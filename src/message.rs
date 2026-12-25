//! Messages in the style of makepkg.

use std::ffi::OsStr;
use std::fmt::Display;
use std::io::{self, IsTerminal, Write};

/// A path or name as shown in messages. Control characters are escaped: names
/// are not trusted and could otherwise send commands to the terminal.
pub fn printable(name: impl AsRef<OsStr>) -> String {
    let mut shown = String::new();
    for character in name.as_ref().to_string_lossy().chars() {
        if character.is_control() {
            shown.extend(character.escape_default());
        } else {
            shown.push(character);
        }
    }
    shown
}

/// Prints messages according to `--quiet` and `--nocolor`.
#[derive(Clone, Copy, Debug)]
pub struct Messenger {
    quiet: bool,
    color: bool,
}

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const RED: &str = "\x1b[1;31m";
const GREEN: &str = "\x1b[1;32m";
const YELLOW: &str = "\x1b[1;33m";

impl Messenger {
    pub fn new(quiet: bool, color: bool) -> Self {
        Self {
            quiet,
            color: color && io::stderr().is_terminal(),
        }
    }

    pub fn is_quiet(self) -> bool {
        self.quiet
    }

    /// Prints an informational message to standard output, unless quiet.
    pub fn info(self, message: impl Display) -> io::Result<()> {
        if self.quiet {
            return Ok(());
        }
        writeln!(io::stdout(), "{}", self.format(GREEN, "", message))
    }

    pub fn warning(self, message: impl Display) {
        self.diagnostic(YELLOW, " WARNING:", message);
    }

    pub fn error(self, message: impl Display) {
        self.diagnostic(RED, " ERROR:", message);
    }

    fn diagnostic(self, color: &str, label: &str, message: impl Display) {
        // There is nowhere left to report a failure to write to stderr.
        let _ = writeln!(io::stderr(), "{}", self.format(color, label, message));
    }

    fn format(self, color: &str, label: &str, message: impl Display) -> String {
        if self.color {
            format!("{color}==>{label}{RESET}{BOLD} {message}{RESET}")
        } else {
            format!("==>{label} {message}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_control_characters_in_names() {
        assert_eq!(printable("a b'é"), "a b'é");
        assert_eq!(printable("a\x1b[2J\nb"), "a\\u{1b}[2J\\nb");
    }

    #[test]
    fn formats_messages() {
        let plain = Messenger {
            quiet: false,
            color: false,
        };
        assert_eq!(plain.format(RED, " ERROR:", "oops"), "==> ERROR: oops");
        let colored = Messenger {
            color: true,
            ..plain
        };
        assert_eq!(
            colored.format(RED, " ERROR:", "oops"),
            "\x1b[1;31m==> ERROR:\x1b[0m\x1b[1m oops\x1b[0m"
        );
    }
}
