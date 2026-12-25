//! Version comparison compatible with libalpm's `alpm_pkg_vercmp`.
//!
//! The ordering is not transitive for some odd but legal versions: `1.` is
//! older than `1.1`, which is older than `1..a`, which is older than `1.`.
//! Never hand it to `slice::sort_by`, which may panic on such input; see
//! [`crate::package::select`].

use std::cmp::Ordering;

/// Compares two `[epoch:]version[-release]` strings.
///
/// The release is ignored unless both versions have one.
pub fn compare(a: &[u8], b: &[u8]) -> Ordering {
    if a == b {
        return Ordering::Equal;
    }
    let (a, b) = (Parts::parse(a), Parts::parse(b));
    compare_segments(a.epoch, b.epoch)
        .then_with(|| compare_segments(a.version, b.version))
        .then_with(|| match (a.release, b.release) {
            (Some(a), Some(b)) => compare_segments(a, b),
            _ => Ordering::Equal,
        })
}

struct Parts<'a> {
    epoch: &'a [u8],
    version: &'a [u8],
    release: Option<&'a [u8]>,
}

impl<'a> Parts<'a> {
    fn parse(full: &'a [u8]) -> Self {
        let (digits, rest) = split_while(full, u8::is_ascii_digit);
        let (epoch, rest) = match rest.strip_prefix(b":") {
            Some(rest) if digits.is_empty() => (b"0".as_slice(), rest),
            Some(rest) => (digits, rest),
            None => (b"0".as_slice(), full),
        };
        match rest.iter().rposition(|&byte| byte == b'-') {
            Some(dash) => Self {
                epoch,
                version: &rest[..dash],
                release: Some(&rest[dash + 1..]),
            },
            None => Self {
                epoch,
                version: rest,
                release: None,
            },
        }
    }
}

/// `rpmvercmp`: compares alternating runs of digits and letters.
fn compare_segments(mut a: &[u8], mut b: &[u8]) -> Ordering {
    if a == b {
        return Ordering::Equal;
    }

    while !a.is_empty() && !b.is_empty() {
        let (separator_a, rest_a) = split_while(a, |byte| !byte.is_ascii_alphanumeric());
        let (separator_b, rest_b) = split_while(b, |byte| !byte.is_ascii_alphanumeric());
        (a, b) = (rest_a, rest_b);
        let Some(first) = a.first().filter(|_| !b.is_empty()) else {
            break;
        };

        // Only the length of a separator matters, not what it is made of.
        let separators = separator_a.len().cmp(&separator_b.len());
        if separators.is_ne() {
            return separators;
        }

        let numeric = first.is_ascii_digit();
        let in_run: fn(&u8) -> bool = if numeric {
            u8::is_ascii_digit
        } else {
            u8::is_ascii_alphabetic
        };
        let (run_a, rest_a) = split_while(a, in_run);
        let (run_b, rest_b) = split_while(b, in_run);
        if run_b.is_empty() {
            // Different kinds: a number is newer than letters.
            return if numeric {
                Ordering::Greater
            } else {
                Ordering::Less
            };
        }

        let ordering = if numeric {
            compare_numbers(run_a, run_b)
        } else {
            run_a.cmp(run_b)
        };
        if ordering.is_ne() {
            return ordering;
        }
        (a, b) = (rest_a, rest_b);
    }

    // Whichever has something left is newer, unless what is left starts with a
    // letter: 1.0 is newer than 1.0rc1.
    match (a.first(), b.first()) {
        (None, None) => Ordering::Equal,
        (Some(byte), _) if byte.is_ascii_alphabetic() => Ordering::Less,
        (None, Some(byte)) if !byte.is_ascii_alphabetic() => Ordering::Less,
        _ => Ordering::Greater,
    }
}

/// Compares runs of digits of any length without converting them.
fn compare_numbers(a: &[u8], b: &[u8]) -> Ordering {
    let (_, a) = split_while(a, |&byte| byte == b'0');
    let (_, b) = split_while(b, |&byte| byte == b'0');
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

fn split_while(bytes: &[u8], predicate: impl Fn(&u8) -> bool) -> (&[u8], &[u8]) {
    let end = bytes
        .iter()
        .position(|byte| !predicate(byte))
        .unwrap_or(bytes.len());
    bytes.split_at(end)
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use proptest::prelude::*;

    use super::*;

    #[test]
    fn orders_versions_like_pacman() {
        // Each entry is newer than the one before it.
        let ascending = [
            "0.9-1",
            "1.0a-1",
            "1.0beta-1",
            "1.0rc1-1",
            "1.0-1",
            "1.0-2",
            "1.0-10",
            "1.0.1-1",
            "1.2-1",
            "1.10-1",
            "2.0-1",
            "10.0-1",
            "1:0.1-1",
            "2:0.0-1",
        ];
        for pair in ascending.windows(2) {
            let (old, new) = (pair[0].as_bytes(), pair[1].as_bytes());
            assert_eq!(compare(old, new), Ordering::Less, "{pair:?}");
            assert_eq!(compare(new, old), Ordering::Greater, "{pair:?}");
        }
    }

    #[test]
    fn treats_equivalent_spellings_as_equal() {
        for (a, b) in [
            ("1.0", "1.0-3"),
            ("1.01", "1.1"),
            ("0:1", "1"),
            (":1", "1"),
            ("1.0", "1_0"),
        ] {
            assert_eq!(
                compare(a.as_bytes(), b.as_bytes()),
                Ordering::Equal,
                "{a} {b}"
            );
        }
    }

    #[test]
    fn compares_numbers_too_large_for_an_integer() {
        let small = [b'9'; 60];
        let mut large = vec![b'1'];
        large.extend([b'0'; 60]);
        assert_eq!(compare(&small, &large), Ordering::Less);
    }

    #[test]
    fn ordering_has_a_cycle() {
        // Documents why these versions must not reach `sort_by`.
        assert_eq!(compare(b"1.", b"1.1"), Ordering::Less);
        assert_eq!(compare(b"1.1", b"1..a"), Ordering::Less);
        assert_eq!(compare(b"1..a", b"1."), Ordering::Less);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(3000))]

        #[test]
        fn agrees_with_vercmp(
            a in "([0-2]?:)?[01a-c._+]{1,7}(-[0-2]{1,2})?",
            b in "([0-2]?:)?[01a-c._+]{1,7}(-[0-2]{1,2})?",
        ) {
            let output = Command::new("vercmp").args([&a, &b]).output().unwrap();
            let expected: i32 = String::from_utf8(output.stdout).unwrap().trim().parse().unwrap();
            prop_assert_eq!(compare(a.as_bytes(), b.as_bytes()), expected.cmp(&0));
        }

        #[test]
        fn never_panics(a in any::<Vec<u8>>(), b in any::<Vec<u8>>()) {
            let _ = compare(&a, &b);
        }
    }
}
