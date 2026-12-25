//! Every program that yaycache runs.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::io::{self, BufWriter, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::error::{Error, Result};
use crate::message::Messenger;

/// The names of all installed packages, or `None` if pacman fails or
/// reports none.
pub fn installed_packages() -> Option<HashSet<OsString>> {
    let output = Command::new("pacman")
        .arg("-Qq")
        .stderr(Stdio::inherit())
        .output()
        .ok()
        // A partial list would make installed packages look uninstalled.
        .filter(|output| output.status.success())?;
    let names: HashSet<_> = output
        .stdout
        .split(|&byte| byte == b'\n')
        .filter(|name| !name.is_empty())
        .map(|name| OsStr::from_bytes(name).to_owned())
        .collect();
    (!names.is_empty()).then_some(names)
}

/// Converts a time such as `30 days ago` to seconds since the epoch.
pub fn parse_time(time: &OsStr) -> Option<i64> {
    let output = Command::new("date")
        .arg("-d")
        .arg(time)
        .arg("+%s")
        .stderr(Stdio::inherit())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    std::str::from_utf8(&output.stdout)
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// The top of the git work tree that contains the directory, if any.
pub fn git_toplevel(directory: &Path) -> Option<PathBuf> {
    let output = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(directory)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let mut path = output.stdout;
    (output.status.success() && path.pop() == Some(b'\n'))
        .then(|| PathBuf::from(OsString::from_vec(path)))
}

/// The untracked files of a git work tree, relative to its top. A nested
/// repository is listed as a single directory.
pub fn git_untracked(directory: &Path) -> io::Result<Vec<PathBuf>> {
    let output = Command::new("git")
        .args(["ls-files", "-z", "--others"])
        .current_dir(directory)
        .stderr(Stdio::inherit())
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!("git ls-files: {}", output.status)));
    }
    Ok(output
        .stdout
        .split(|&byte| byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| PathBuf::from(OsStr::from_bytes(path)))
        .collect())
}

/// Runs commands that change the file system, as root if need be.
#[derive(Clone, Copy, Debug)]
pub enum Runner {
    Direct,
    Sudo,
}

impl Runner {
    /// Makes sure that sudo works before anything is changed.
    pub fn escalate(messenger: Messenger) -> Result<Self> {
        messenger.info("Escalating privileges using sudo")?;
        let sudo = |option| {
            Command::new("sudo")
                .arg(option)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        };
        if sudo("-v") && sudo("-l") {
            Ok(Self::Sudo)
        } else {
            Err(Error::fatal("Failed to escalate"))
        }
    }

    /// Runs a command that reads NUL-terminated paths from standard input. The
    /// command reports its own errors.
    pub fn run_with_paths<S: AsRef<OsStr>>(
        self,
        command: &[S],
        paths: impl IntoIterator<Item = impl AsRef<Path>>,
    ) -> Result<()> {
        let command = command.iter().map(AsRef::as_ref);
        let mut arguments = match self {
            Self::Direct => vec![],
            Self::Sudo => vec![OsStr::new("sudo")],
        };
        arguments.extend(command);
        let program = arguments[0];

        let failed = |error: io::Error| {
            Error::fatal(format!("failed to run {}: {error}", program.display()))
        };
        let mut child = Command::new(program)
            .args(&arguments[1..])
            .stdin(Stdio::piped())
            .spawn()
            .map_err(failed)?;
        let written = child.stdin.take().map_or(Ok(()), |stdin| {
            let mut stdin = BufWriter::new(stdin);
            for path in paths {
                stdin.write_all(path.as_ref().as_os_str().as_bytes())?;
                stdin.write_all(b"\0")?;
            }
            stdin.flush()
        });
        let status = child.wait().map_err(failed)?;
        if !status.success() {
            return Err(Error::Reported);
        }
        written.map_err(failed)
    }
}
