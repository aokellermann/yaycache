//! Directory traversal that never follows symbolic links.

use std::fs::{self, FileType};
use std::io;
use std::ops::ControlFlow;
use std::path::Path;

/// Calls `visit` for `root` and everything below it, parents first, until it
/// breaks. Any error ends the traversal: a partial result must not pass for a
/// complete one.
///
/// Uses a list rather than recursion, so depth cannot overflow the stack.
pub fn walk(
    root: &Path,
    mut visit: impl FnMut(&Path, FileType) -> io::Result<ControlFlow<()>>,
) -> io::Result<ControlFlow<()>> {
    let file_type = fs::symlink_metadata(root)?.file_type();
    if visit(root, file_type)?.is_break() {
        return Ok(ControlFlow::Break(()));
    }

    let mut pending = Vec::new();
    if file_type.is_dir() {
        pending.push(root.to_owned());
    }
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(directory)? {
            let entry = entry?;
            let (path, file_type) = (entry.path(), entry.file_type()?);
            if visit(&path, file_type)?.is_break() {
                return Ok(ControlFlow::Break(()));
            }
            if file_type.is_dir() {
                pending.push(path);
            }
        }
    }
    Ok(ControlFlow::Continue(()))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn visits_symlinks_but_does_not_follow_them() {
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret"), "").unwrap();
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("a/b")).unwrap();
        symlink(outside.path(), root.path().join("a/link")).unwrap();

        let mut seen = Vec::new();
        let _ = walk(root.path(), |path, _| {
            seen.push(path.strip_prefix(root.path()).unwrap().to_owned());
            Ok(ControlFlow::Continue(()))
        })
        .unwrap();
        seen.sort();
        assert_eq!(
            seen,
            ["", "a", "a/b", "a/link"].map(std::path::PathBuf::from)
        );
    }

    #[test]
    fn reports_a_missing_root() {
        let root = tempfile::tempdir().unwrap();
        let missing = root.path().join("missing");
        assert!(walk(&missing, |_, _| Ok(ControlFlow::Continue(()))).is_err());
    }
}
