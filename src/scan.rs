//! Finding what can be removed from a cache directory.
//!
//! Everything in a cache directory is untrusted: `yay -S` clones the AUR
//! repository before anything is built, so its maintainer picks the names.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::ops::ControlFlow;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::external;
use crate::filter::{Cutoffs, FileEntry};
use crate::message::{Messenger, printable};
use crate::package::{self, Rules};
use crate::walk::walk;

/// What to look for besides old packages.
#[derive(Clone, Copy, Debug)]
pub struct Extras {
    pub build_files: bool,
    pub uninstalled_dirs: bool,
}

/// What can be removed from one cache directory. File paths are relative to
/// `path`.
#[derive(Debug)]
pub struct Scan {
    pub path: PathBuf,
    /// The whole directory can go. If so, the lists are empty.
    pub whole: bool,
    pub packages: Vec<FileEntry>,
    pub build_files: Vec<FileEntry>,
    /// Part of the directory could not be scanned, which has been reported.
    pub failed: bool,
}

impl Scan {
    pub fn is_empty(&self) -> bool {
        !self.whole && self.packages.is_empty() && self.build_files.is_empty()
    }
}

/// Scans a cache directory. If that fails, reports it and returns no
/// candidates of the kind that failed.
pub fn scan(path: PathBuf, rules: &Rules, extras: Extras, messenger: Messenger) -> Scan {
    let mut scan = Scan {
        whole: false,
        packages: Vec::new(),
        build_files: Vec::new(),
        failed: false,
        path,
    };
    let path = &scan.path;

    if extras.uninstalled_dirs {
        match is_uninstalled(path, rules, messenger) {
            Ok(true) => {
                scan.whole = true;
                return scan;
            }
            Ok(false) => {}
            Err(error) => {
                messenger.error(format_args!(
                    "failed to scan '{}', skipping it: {error}",
                    printable(path)
                ));
                scan.failed = true;
                return scan;
            }
        }
    }

    match find_packages(path, rules.cutoffs) {
        Ok(files) => scan.packages = package::select(files, rules),
        Err(error) => {
            messenger.error(format_args!(
                "failed to scan '{}' for packages, skipping it: {error}",
                printable(path)
            ));
            scan.failed = true;
        }
    }

    if extras.build_files {
        if !is_git_toplevel(path) {
            // From anywhere else git would report the files of an enclosing
            // repository, such as a home directory that is one, as untracked.
            messenger.warning(format_args!(
                "'{}' is not the top of a git clone, skipping its build files",
                printable(path)
            ));
        } else if rules.names.selects(path.file_name().unwrap_or_default()) {
            match find_build_files(path, rules.cutoffs) {
                Ok(files) => scan.build_files = files,
                Err(error) => {
                    messenger.error(format_args!(
                        "failed to scan '{}' for build files, skipping them: {error}",
                        printable(path)
                    ));
                    scan.failed = true;
                }
            }
        }
    }
    scan
}

/// Lists the packages at the top of a cache directory. If there are cutoffs,
/// lists those in its subdirectories as well.
fn find_packages(cache_dir: &Path, cutoffs: Cutoffs) -> io::Result<Vec<FileEntry>> {
    let mut files = Vec::new();
    if cutoffs.is_set() {
        // The final dot is for a cache directory that is itself a symlink.
        let _ = walk(&cache_dir.join("."), |path, _| {
            if path.file_name().is_some_and(package::is_package) && path != cache_dir {
                files.push(file_entry(cache_dir, path)?);
            }
            Ok(ControlFlow::Continue(()))
        })?;
    } else {
        for entry in fs::read_dir(cache_dir)? {
            let entry = entry?;
            let name = entry.file_name();
            if package::is_package(&name) && !name.as_bytes().starts_with(b".") {
                files.push(FileEntry::new(name.into(), &entry.metadata()?));
            }
        }
    }
    Ok(files)
}

/// Lists the untracked files of an AUR clone other than packages. Directories
/// are not listed: they are pruned after removal if nothing is left in them.
fn find_build_files(cache_dir: &Path, cutoffs: Cutoffs) -> io::Result<Vec<FileEntry>> {
    let mut files = Vec::new();
    for untracked in external::git_untracked(cache_dir)? {
        let _ = walk(&cache_dir.join(untracked), |path, file_type| {
            if !file_type.is_dir() && !path.file_name().is_some_and(package::is_package) {
                let file = file_entry(cache_dir, path)?;
                if cutoffs.allow(&file) {
                    files.push(file);
                }
            }
            Ok(ControlFlow::Continue(()))
        })?;
    }
    Ok(files)
}

fn file_entry(cache_dir: &Path, path: &Path) -> io::Result<FileEntry> {
    let relative = path.strip_prefix(cache_dir).map_err(io::Error::other)?;
    Ok(FileEntry::new(
        relative.to_owned(),
        &fs::symlink_metadata(path)?,
    ))
}

fn is_git_toplevel(directory: &Path) -> bool {
    let identity = |path: &Path| {
        fs::metadata(path)
            .ok()
            .map(|metadata| (metadata.dev(), metadata.ino()))
    };
    external::git_toplevel(directory)
        .and_then(|toplevel| identity(&toplevel))
        .is_some_and(|toplevel| identity(directory) == Some(toplevel))
}

/// Whether an AUR clone builds only packages that are not installed, is among
/// the targets, and has not been used since the cutoffs.
fn is_uninstalled(cache_dir: &Path, rules: &Rules, messenger: Messenger) -> io::Result<bool> {
    let names = built_packages(cache_dir, messenger)?;
    if names.iter().any(|name| rules.names.ignored.contains(name))
        || !names.iter().any(|name| rules.names.is_target(name))
    {
        return Ok(false);
    }
    if !rules.cutoffs.is_set() {
        return Ok(true);
    }
    let used = walk(&cache_dir.join("."), |path, _| {
        let metadata = fs::symlink_metadata(path)?;
        Ok(if rules.cutoffs.protect(&metadata) {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        })
    })?;
    Ok(used.is_continue())
}

/// The packages an AUR clone builds, according to its `.SRCINFO`, or else the
/// name of its directory.
fn built_packages(cache_dir: &Path, messenger: Messenger) -> io::Result<Vec<OsString>> {
    let srcinfo = cache_dir.join(".SRCINFO");
    // Guessing after any other failure could select an installed package.
    let contents = match fs::symlink_metadata(&srcinfo) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error),
        Ok(metadata) if metadata.is_file() => fs::read(&srcinfo)?,
        // Do not follow a link, which could lead to /dev/zero.
        Ok(_) => return Err(io::Error::other(".SRCINFO is not a regular file")),
    };

    let mut names = Vec::new();
    for line in contents.split(|&byte| byte == b'\n') {
        let Some(name) = line.strip_prefix(b"pkgname = ") else {
            continue;
        };
        let name = OsStr::from_bytes(name);
        if is_valid_package_name(name) {
            names.push(name.to_owned());
        } else {
            messenger.warning(format_args!(
                "ignoring invalid package name '{}' in '{}'",
                printable(name),
                printable(&srcinfo)
            ));
        }
    }
    if names.is_empty() {
        names.push(cache_dir.file_name().unwrap_or_default().to_owned());
    }
    Ok(names)
}

/// Whether makepkg would accept the name.
fn is_valid_package_name(name: &OsStr) -> bool {
    let name = name.as_bytes();
    name.first().is_some_and(|first| !b"-.".contains(first))
        && name
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || b"+_.@-".contains(byte))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_package_names() {
        for name in ["foo", "gtk2+extra", "lib32-foo_bar.baz@1"] {
            assert!(is_valid_package_name(OsStr::new(name)), "{name}");
        }
        for name in ["", "-rf", ".foo", "*", "a b", "../x", "a\r"] {
            assert!(!is_valid_package_name(OsStr::new(name)), "{name}");
        }
    }

    #[test]
    fn a_srcinfo_that_cannot_be_trusted_is_an_error() {
        let cache = tempfile::tempdir().unwrap();
        let clone = cache.path().join("foo");
        fs::create_dir(&clone).unwrap();
        let packages = || built_packages(&clone, Messenger::new(true, false));
        assert_eq!(packages().unwrap(), ["foo"]);
        std::os::unix::fs::symlink("/dev/zero", clone.join(".SRCINFO")).unwrap();
        assert!(packages().is_err());
    }
}
