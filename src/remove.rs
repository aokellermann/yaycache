//! Removing files without leaving the directory they were found in.
//!
//! A path is checked long before it is removed, and in the meantime part of it
//! may have been replaced by a symlink. So files are not removed by path:
//! each directory is opened relative to its parent, refusing symlinks, and the
//! file is unlinked relative to the last one.

use std::ffi::OsStr;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use rustix::fs::{AtFlags, CWD, Dir, FileType, Mode, OFlags, openat, unlinkat};
use rustix::io::Errno;

/// A directory whose files are being removed.
pub struct Root {
    fd: OwnedFd,
    /// The last subdirectory used: files tend to come grouped by directory.
    last: Option<(PathBuf, OwnedFd)>,
}

impl Root {
    pub fn open(path: &Path) -> io::Result<Self> {
        // The path was given by the user, so here symlinks are fine.
        let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC;
        let fd = openat(CWD, path, flags, Mode::empty())?;
        Ok(Self { fd, last: None })
    }

    /// Removes a file or symlink, but not a directory. The path is relative to
    /// the root.
    pub fn remove_file(&mut self, path: &Path) -> io::Result<()> {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let directory = match self.last.take() {
            Some((last, fd)) if last == parent => fd,
            _ => self.open_directory(parent)?,
        };
        let result = unlinkat(&directory, name, AtFlags::empty());
        self.last = Some((parent.to_owned(), directory));
        Ok(result?)
    }

    /// Removes the empty directories below the root, including those that only
    /// contain empty directories. Leaves the root's own `.git` alone, since git
    /// needs some of its empty directories.
    pub fn prune_empty_directories(&self) -> io::Result<()> {
        prune(&self.open_directory(Path::new(""))?, OsStr::new(".git"))?;
        Ok(())
    }

    fn open_directory(&self, path: &Path) -> io::Result<OwnedFd> {
        let mut directory = open_beneath(&self.fd, OsStr::new("."), OFlags::PATH)?;
        for component in path.components() {
            let Component::Normal(name) = component else {
                return Err(io::ErrorKind::InvalidInput.into());
            };
            directory = open_beneath(&directory, name, OFlags::PATH)?;
        }
        Ok(directory)
    }
}

/// Opens a subdirectory, failing if it is a symlink.
fn open_beneath(parent: impl AsFd, name: &OsStr, access: OFlags) -> rustix::io::Result<OwnedFd> {
    let flags = access | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    openat(parent, name, flags, Mode::empty())
}

/// Removes the empty subdirectories of a directory, apart from `except`.
/// Returns whether the directory itself is now empty.
fn prune(directory: &OwnedFd, except: &OsStr) -> rustix::io::Result<bool> {
    let mut names = Vec::new();
    let mut empty = true;
    let listing = open_beneath(directory, OsStr::new("."), OFlags::RDONLY)?;
    for entry in Dir::new(listing)? {
        let entry = entry?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name == "." || name == ".." {
            continue;
        }
        // Some file systems do not report types. If so, just try to open it.
        if name != except && matches!(entry.file_type(), FileType::Directory | FileType::Unknown) {
            names.push(name.to_owned());
        } else {
            empty = false;
        }
    }
    for name in names {
        let subdirectory = match open_beneath(directory, &name, OFlags::PATH) {
            Err(Errno::NOTDIR) => {
                empty = false;
                continue;
            }
            result => result?,
        };
        if prune(&subdirectory, OsStr::new(""))? {
            unlinkat(directory, &name, AtFlags::REMOVEDIR)?;
        } else {
            empty = false;
        }
    }
    Ok(empty)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn removes_files_and_symlinks_but_not_directories() {
        let root = tempfile::tempdir().unwrap();
        let path = |name| root.path().join(name);
        fs::create_dir_all(path("a/directory")).unwrap();
        fs::write(path("a/file"), "").unwrap();
        fs::write(path("kept"), "").unwrap();
        symlink(path("kept"), path("a/link")).unwrap();

        let mut opened = Root::open(root.path()).unwrap();
        opened.remove_file(Path::new("a/file")).unwrap();
        opened.remove_file(Path::new("a/link")).unwrap();
        let error = opened.remove_file(Path::new("a/directory")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::IsADirectory);
        assert!(path("kept").exists());
        assert!(path("a/directory").exists());
        assert_eq!(fs::read_dir(path("a")).unwrap().count(), 1);
    }

    #[test]
    fn a_parent_replaced_by_a_symlink_is_not_followed() {
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir_all(outside.path().join("b/empty")).unwrap();
        fs::write(outside.path().join("file"), "").unwrap();
        fs::write(outside.path().join("b/file"), "").unwrap();
        let root = tempfile::tempdir().unwrap();
        symlink(outside.path(), root.path().join("a")).unwrap();

        let mut opened = Root::open(root.path()).unwrap();
        assert!(opened.remove_file(Path::new("a/file")).is_err());
        assert!(opened.remove_file(Path::new("a/b/file")).is_err());
        opened.prune_empty_directories().unwrap();
        assert!(outside.path().join("file").exists());
        assert!(outside.path().join("b/file").exists());
        assert!(outside.path().join("b/empty").exists());
    }

    #[test]
    fn rejects_paths_that_lead_out_of_the_root() {
        let parent = tempfile::tempdir().unwrap();
        fs::write(parent.path().join("file"), "").unwrap();
        fs::create_dir(parent.path().join("root")).unwrap();

        let mut root = Root::open(&parent.path().join("root")).unwrap();
        assert!(root.remove_file(Path::new("../file")).is_err());
        assert!(root.remove_file(&parent.path().join("file")).is_err());
        assert!(root.remove_file(Path::new("..")).is_err());
        assert!(parent.path().join("file").exists());
    }

    #[test]
    fn prunes_nested_empty_directories_except_git() {
        let root = tempfile::tempdir().unwrap();
        let path = |name| root.path().join(name);
        for directory in [".git/refs/tags", "src/a/b/.git/refs", "src/c", "kept/empty"] {
            fs::create_dir_all(path(directory)).unwrap();
        }
        fs::write(path("kept/file"), "").unwrap();

        Root::open(root.path())
            .unwrap()
            .prune_empty_directories()
            .unwrap();
        assert!(path(".git/refs/tags").exists());
        assert!(!path("src").exists());
        assert!(path("kept/file").exists());
        assert!(!path("kept/empty").exists());
    }
}
