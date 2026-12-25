//! Removing files without leaving the directory they were found in.
//!
//! A path is checked long before it is removed, and in the meantime part of it
//! may have been replaced by a symlink. So files are not removed by path:
//! each directory is opened relative to its parent, refusing symlinks, and the
//! file is unlinked relative to the last one.

use std::ffi::{OsStr, OsString};
use std::io;
use std::mem;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use rustix::fs::{AtFlags, CWD, Dir, FileType, Mode, OFlags, openat, statat, unlinkat};
use rustix::io::Errno;
use rustix::process::{Resource, getrlimit, setrlimit};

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
    pub fn prune_empty_directories(&self, mut report: impl FnMut(&Path, io::Error)) {
        match open_beneath(&self.fd, OsStr::new("."), OFlags::RDONLY) {
            Ok(directory) => {
                clear(directory, Clear::EmptyDirectories, report);
            }
            Err(error) => report(Path::new(""), error.into()),
        }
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

/// Removes a directory with everything in it, or a symlink to one but not what
/// it points to. Carries on after a failure, passing the path of whatever could
/// not be removed to `report`.
pub fn remove_tree(path: &Path, mut report: impl FnMut(&Path, io::Error)) {
    let mut remove = || -> io::Result<()> {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let parent = Root::open(parent)?.fd;
        match open_beneath(&parent, name, OFlags::RDONLY) {
            Err(Errno::NOTDIR) => unlinkat(&parent, name, AtFlags::empty())?,
            directory => {
                let below = |below: &Path, error| report(&path.join(below), error);
                if clear(directory?, Clear::Everything, below) {
                    unlinkat(&parent, name, AtFlags::REMOVEDIR)?;
                }
            }
        }
        Ok(())
    };
    if let Err(error) = remove() {
        report(path, error);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Clear {
    Everything,
    /// Except for `.git` at the top.
    EmptyDirectories,
}

/// A directory being cleared, whose files have been dealt with.
struct Level {
    fd: OwnedFd,
    /// Subdirectories that have yet to be cleared.
    pending: Vec<OsString>,
    /// Whether nothing is left in it apart from those.
    empty: bool,
}

/// Clears a directory, passing the relative path of whatever could not be
/// removed to `report`. Returns whether the directory is empty now.
///
/// Uses a list rather than recursion, so depth cannot overflow the stack. It
/// does take an open file per level: see [`allow_many_open_files`].
fn clear(root: OwnedFd, what: Clear, mut report: impl FnMut(&Path, io::Error)) -> bool {
    let mut path = PathBuf::new();
    let mut parents = Vec::new();
    let mut level = match clear_files(root, &path, what, &mut report) {
        Ok(level) => level,
        Err(error) => {
            report(&path, error);
            return false;
        }
    };
    loop {
        if let Some(name) = level.pending.pop() {
            path.push(&name);
            let child = open_beneath(&level.fd, &name, OFlags::RDONLY)
                .map_err(io::Error::from)
                .and_then(|fd| clear_files(fd, &path, what, &mut report));
            match child {
                Ok(child) => parents.push(mem::replace(&mut level, child)),
                Err(error) => {
                    report(&path, error);
                    level.empty = false;
                    path.pop();
                }
            }
            continue;
        }

        // Nothing left to do here, so go back up.
        let Some(mut parent) = parents.pop() else {
            return level.empty;
        };
        if level.empty {
            let name = path.file_name().unwrap_or_default();
            if let Err(error) = unlinkat(&parent.fd, name, AtFlags::REMOVEDIR) {
                report(&path, error.into());
                parent.empty = false;
            }
        } else {
            parent.empty = false;
        }
        path.pop();
        level = parent;
    }
}

/// Deals with the files in a directory and lists its subdirectories. The path
/// is relative to the directory being cleared, and empty for that one itself.
fn clear_files(
    fd: OwnedFd,
    path: &Path,
    what: Clear,
    report: &mut impl FnMut(&Path, io::Error),
) -> io::Result<Level> {
    let mut entries = Vec::new();
    for entry in Dir::read_from(&fd)? {
        let entry = entry?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name != "." && name != ".." {
            entries.push((name.to_owned(), entry.file_type()));
        }
    }

    let top = path.as_os_str().is_empty();
    let mut pending = Vec::new();
    let mut empty = true;
    for (name, mut file_type) in entries {
        if file_type == FileType::Unknown {
            // Not every file system reports types in listings.
            let stat = statat(&fd, &name, AtFlags::SYMLINK_NOFOLLOW)?;
            file_type = FileType::from_raw_mode(stat.st_mode);
        }
        match what {
            Clear::EmptyDirectories if top && name == ".git" => empty = false,
            _ if file_type.is_dir() => pending.push(name),
            Clear::EmptyDirectories => empty = false,
            Clear::Everything => {
                if let Err(error) = unlinkat(&fd, &name, AtFlags::empty()) {
                    report(&path.join(name), error.into());
                    empty = false;
                }
            }
        }
    }
    Ok(Level { fd, pending, empty })
}

/// Raises the limit on open files as far as allowed, since clearing a directory
/// takes one per level and whoever made the files decides on the depth.
pub fn allow_many_open_files() {
    let mut limit = getrlimit(Resource::Nofile);
    limit.current = limit.maximum;
    // If this fails, very deep directories are reported as failures later on.
    let _ = setrlimit(Resource::Nofile, limit);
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
        opened.prune_empty_directories(|path, error| panic!("{path:?}: {error}"));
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
            .prune_empty_directories(|path, error| panic!("{path:?}: {error}"));
        assert!(path(".git/refs/tags").exists());
        assert!(!path("src").exists());
        assert!(path("kept/file").exists());
        assert!(!path("kept/empty").exists());
    }

    #[test]
    fn removes_a_tree_without_following_symlinks() {
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("file"), "").unwrap();
        let parent = tempfile::tempdir().unwrap();
        let tree = parent.path().join("tree");
        fs::create_dir_all(tree.join("a/b")).unwrap();
        fs::write(tree.join("a/file"), "").unwrap();
        symlink(outside.path(), tree.join("a/link")).unwrap();
        let link = parent.path().join("link");
        symlink(outside.path(), &link).unwrap();

        for path in [&tree, &link] {
            remove_tree(path, |path, error| panic!("{path:?}: {error}"));
        }
        assert_eq!(fs::read_dir(parent.path()).unwrap().count(), 0);
        assert!(outside.path().join("file").exists());
    }

    #[test]
    fn removing_a_tree_carries_on_after_a_failure() {
        use std::os::unix::fs::PermissionsExt;
        if rustix::process::geteuid().is_root() {
            return;
        }
        let parent = tempfile::tempdir().unwrap();
        let tree = parent.path().join("tree");
        for directory in ["a", "b/locked", "c"] {
            fs::create_dir_all(tree.join(directory)).unwrap();
            fs::write(tree.join(directory).join("file"), "").unwrap();
        }
        let locked = tree.join("b/locked");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();

        let mut failures = Vec::new();
        remove_tree(&tree, |path, _| {
            failures.push(path.to_owned());
        });
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(failures, [locked.join("file")]);
        assert!(!tree.join("a").exists() && !tree.join("c").exists());
    }

    #[test]
    fn removing_a_missing_tree_is_reported_once() {
        let parent = tempfile::tempdir().unwrap();
        let mut failures = Vec::new();
        remove_tree(&parent.path().join("x"), |_, error| {
            failures.push(error.kind());
        });
        assert_eq!(failures, [io::ErrorKind::NotFound]);
    }
}
