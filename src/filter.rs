//! Which packages and files the user asked to consider.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs::Metadata;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

/// A file found in a cache directory. The path is relative to that directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub path: PathBuf,
    pub size: u64,
    pub atime: i64,
    pub mtime: i64,
}

impl FileEntry {
    pub fn new(path: PathBuf, metadata: &Metadata) -> Self {
        Self {
            path,
            size: metadata.size(),
            atime: metadata.atime(),
            mtime: metadata.mtime(),
        }
    }
}

/// Package names given as targets, and names to leave alone.
#[derive(Debug, Default)]
pub struct Names {
    /// Consider only these packages, unless empty.
    pub targets: HashSet<OsString>,
    /// Never consider these packages.
    pub ignored: HashSet<OsString>,
}

impl Names {
    pub fn selects(&self, name: &OsStr) -> bool {
        self.is_target(name) && !self.ignored.contains(name)
    }

    pub fn is_target(&self, name: &OsStr) -> bool {
        self.targets.is_empty() || self.targets.contains(name)
    }
}

/// Points in time, in seconds since the epoch, that protect anything used
/// since then.
#[derive(Clone, Copy, Debug, Default)]
pub struct Cutoffs {
    pub atime: Option<i64>,
    pub mtime: Option<i64>,
}

impl Cutoffs {
    pub fn is_set(self) -> bool {
        self.atime.is_some() || self.mtime.is_some()
    }

    /// Whether the file was last used before every cutoff.
    pub fn allow(self, file: &FileEntry) -> bool {
        self.atime.is_none_or(|cutoff| file.atime < cutoff)
            && self.mtime.is_none_or(|cutoff| file.mtime < cutoff)
    }

    /// Whether the file was used after any cutoff.
    pub fn protect(self, metadata: &Metadata) -> bool {
        self.atime
            .is_some_and(|cutoff| (metadata.atime(), metadata.atime_nsec()) > (cutoff, 0))
            || self
                .mtime
                .is_some_and(|cutoff| (metadata.mtime(), metadata.mtime_nsec()) > (cutoff, 0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(names: &[&str]) -> HashSet<OsString> {
        names.iter().map(OsString::from).collect()
    }

    #[test]
    fn selects_everything_by_default() {
        assert!(Names::default().selects(OsStr::new("foo")));
    }

    #[test]
    fn ignoring_wins_over_targeting() {
        let names = Names {
            targets: names(&["foo", "bar"]),
            ignored: names(&["bar"]),
        };
        assert!(names.selects(OsStr::new("foo")));
        assert!(!names.selects(OsStr::new("bar")));
        assert!(!names.selects(OsStr::new("baz")));
    }

    #[test]
    fn a_file_must_be_older_than_every_cutoff() {
        let file = FileEntry {
            path: PathBuf::new(),
            size: 0,
            atime: 10,
            mtime: 20,
        };
        let allowed = |atime, mtime| Cutoffs { atime, mtime }.allow(&file);
        assert!(allowed(None, None));
        assert!(allowed(Some(11), Some(21)));
        assert!(!allowed(Some(10), Some(21)));
        assert!(!allowed(Some(11), Some(20)));
        assert!(!allowed(Some(0), None));
    }
}
