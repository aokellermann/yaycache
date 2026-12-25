//! Built packages: file names, signatures and which versions to keep.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::filter::{Cutoffs, FileEntry, Names};
use crate::version;

const EXTENSION: &[u8] = b".pkg.tar";
const SIGNATURE_SUFFIX: &[u8] = b".sig";

/// How to choose the packages to remove.
#[derive(Debug)]
pub struct Rules {
    /// Versions to keep of each package and architecture.
    pub keep: usize,
    /// Consider only this architecture.
    pub arch: Option<OsString>,
    pub names: Names,
    pub cutoffs: Cutoffs,
}

/// Whether a file name is that of a package or of a package's signature.
pub fn is_package(file_name: &OsStr) -> bool {
    file_name
        .as_bytes()
        .windows(EXTENSION.len())
        .any(|window| window == EXTENSION)
}

/// The fields of `name-version-release-arch.pkg.tar.*`.
#[derive(Debug, PartialEq, Eq)]
struct FileName<'a> {
    name: &'a [u8],
    /// `version-release`, or empty if the file name has too few fields.
    version: &'a [u8],
    arch: &'a [u8],
}

impl<'a> FileName<'a> {
    fn parse(path: &'a Path) -> Self {
        let file_name = path.file_name().unwrap_or_default().as_bytes();
        let mut fields = file_name.rsplitn(4, |&byte| byte == b'-');
        let last = fields.next().unwrap_or_default();
        let arch = last.split(|&byte| byte == b'.').next().unwrap_or_default();

        if let (Some(release), Some(version), Some(name)) =
            (fields.next(), fields.next(), fields.next())
        {
            let start = name.len() + 1;
            let end = start + version.len() + 1 + release.len();
            Self {
                name,
                version: &file_name[start..end],
                arch,
            }
        } else {
            Self {
                name: file_name
                    .split(|&byte| byte == b'-')
                    .next()
                    .unwrap_or_default(),
                version: b"",
                arch,
            }
        }
    }
}

/// The path of the package that a signature belongs to.
fn signed_package(path: &Path) -> Option<&Path> {
    let package = path.as_os_str().as_bytes().strip_suffix(SIGNATURE_SUFFIX)?;
    let package = Path::new(OsStr::from_bytes(package));
    is_package(package.file_name()?).then_some(package)
}

/// Picks the packages to remove: of each package and architecture, all but the
/// newest `keep` versions, less those that the cutoffs protect.
///
/// A signature is not a version: it shares the fate of its package, and is left
/// alone if there is none.
pub fn select(files: Vec<FileEntry>, rules: &Rules) -> Vec<FileEntry> {
    let (signatures, packages): (Vec<_>, Vec<_>) = files
        .into_iter()
        .filter(|file| {
            let FileName { name, arch, .. } = FileName::parse(&file.path);
            rules.names.selects(OsStr::from_bytes(name))
                && rules
                    .arch
                    .as_ref()
                    .is_none_or(|only| only.as_bytes() == arch)
        })
        .partition(|file| signed_package(&file.path).is_some());

    let mut signatures: HashMap<_, _> = signatures
        .into_iter()
        .map(|file| (file.path.clone(), file))
        .collect();
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for package in packages {
        let mut signature = package.path.clone().into_os_string();
        signature.push(OsStr::from_bytes(SIGNATURE_SUFFIX));
        let signature = signatures.remove(Path::new(&signature));

        let FileName { name, arch, .. } = FileName::parse(&package.path);
        let group = groups.entry((name.to_vec(), arch.to_vec())).or_default();
        insert_by_version(group, (package, signature));
    }

    let mut selected = Vec::new();
    for mut group in groups.into_values() {
        group.truncate(group.len().saturating_sub(rules.keep));
        for (package, signature) in group {
            if rules.cutoffs.allow(&package) {
                selected.push(package);
                selected.extend(signature);
            }
        }
    }
    selected
}

type SignedPackage = (FileEntry, Option<FileEntry>);

/// Inserts a package into a list ordered from oldest to newest.
///
/// This takes the place of `sort_by`, which may panic because version ordering
/// is not transitive and the versions come from untrusted file names. Here such
/// versions merely end up in an unspecified order.
fn insert_by_version(group: &mut Vec<SignedPackage>, package: SignedPackage) {
    let index = group.partition_point(|other| compare(&other.0, &package.0).is_le());
    group.insert(index, package);
}

fn compare(a: &FileEntry, b: &FileEntry) -> Ordering {
    let (version_a, version_b) = (FileName::parse(&a.path), FileName::parse(&b.path));
    version::compare(version_a.version, version_b.version).then_with(|| a.path.cmp(&b.path))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn file(path: &str) -> FileEntry {
        FileEntry {
            path: path.into(),
            size: 1,
            atime: 0,
            mtime: 0,
        }
    }

    fn rules(keep: usize) -> Rules {
        Rules {
            keep,
            arch: None,
            names: Names::default(),
            cutoffs: Cutoffs::default(),
        }
    }

    fn selected(paths: &[&str], rules: &Rules) -> Vec<String> {
        let files = paths.iter().map(|path| file(path)).collect();
        let mut selected: Vec<_> = select(files, rules)
            .into_iter()
            .map(|file| file.path.into_os_string().into_string().unwrap())
            .collect();
        selected.sort();
        selected
    }

    #[test]
    fn parses_file_names() {
        for (path, name, version, arch) in [
            ("foo-1.0-1-any.pkg.tar.zst", "foo", "1.0-1", "any"),
            (
                "a-b-c-1:2.0-3-x86_64.pkg.tar.xz",
                "a-b-c",
                "1:2.0-3",
                "x86_64",
            ),
            ("src/foo-1-1-any.pkg.tar", "foo", "1-1", "any"),
            ("foo-1-1-any.pkg.tar.zst\nbar", "foo", "1-1", "any"),
            ("a-b.pkg.tar.zst", "a", "", "b"),
            ("foo.pkg.tar.zst", "foo.pkg.tar.zst", "", "foo"),
        ] {
            let expected = FileName {
                name: name.as_bytes(),
                version: version.as_bytes(),
                arch: arch.as_bytes(),
            };
            assert_eq!(FileName::parse(Path::new(path)), expected, "{path}");
        }
    }

    #[test]
    fn removes_the_oldest_versions_of_each_name_and_arch() {
        let paths = [
            "a-10-1-any.pkg.tar.zst",
            "a-2-1-any.pkg.tar.zst",
            "a-1-1-x86_64.pkg.tar.zst",
            "a-b-1-1-any.pkg.tar.zst",
        ];
        assert_eq!(selected(&paths, &rules(1)), ["a-2-1-any.pkg.tar.zst"]);
        assert_eq!(selected(&paths, &rules(0)).len(), 4);
        assert!(selected(&paths, &rules(usize::MAX)).is_empty());
    }

    #[test]
    fn restricts_to_an_architecture() {
        let rules = Rules {
            arch: Some("any".into()),
            ..rules(0)
        };
        let paths = ["a-1-1-any.pkg.tar.zst", "a-1-1-x86_64.pkg.tar.zst"];
        assert_eq!(selected(&paths, &rules), ["a-1-1-any.pkg.tar.zst"]);
    }

    #[test]
    fn signatures_follow_their_package_and_are_not_versions() {
        let paths = [
            "a-1-1-any.pkg.tar.zst",
            "a-1-1-any.pkg.tar.zst.sig",
            "a-2-1-any.pkg.tar.zst",
            "a-2-1-any.pkg.tar.zst.sig",
        ];
        assert_eq!(selected(&paths, &rules(1)), paths[..2]);
        assert!(selected(&paths, &rules(2)).is_empty());
    }

    #[test]
    fn a_signature_without_a_package_is_left_alone() {
        let paths = ["a-1-1-any.pkg.tar.zst", "a-2-1-any.pkg.tar.zst.sig"];
        assert!(selected(&paths, &rules(1)).is_empty());
    }

    #[test]
    fn versions_without_a_consistent_order_are_harmless() {
        let versions = ["1.", "1.1", "1..a"];
        let files: Vec<_> = (0..300)
            .map(|n| file(&format!("a-{}-{n}-any.pkg.tar.zst", versions[n % 3])))
            .collect();
        assert_eq!(select(files, &rules(100)).len(), 200);
    }

    proptest! {
        #[test]
        fn parsing_never_panics(name in any::<Vec<u8>>()) {
            let _ = FileName::parse(Path::new(OsStr::from_bytes(&name)));
        }

        #[test]
        fn keeps_exactly_the_newest(
            versions in prop::collection::hash_set(0u32..1000, 0..20).prop_map(Vec::from_iter),
            keep in 0usize..25,
        ) {
            let path = |version: &u32| format!("a-{version}-1-any.pkg.tar.zst");
            let paths: Vec<_> = versions.iter().map(path).collect();
            let paths: Vec<_> = paths.iter().map(String::as_str).collect();

            let mut oldest = versions.clone();
            oldest.sort_unstable();
            oldest.truncate(versions.len().saturating_sub(keep));
            let mut expected: Vec<_> = oldest.iter().map(path).collect();
            expected.sort();
            prop_assert_eq!(selected(&paths, &rules(keep)), expected);
        }
    }
}
