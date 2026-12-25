//! The command line.

use std::collections::HashSet;
use std::env;
use std::ffi::{OsStr, OsString};
use std::io::{self, IsTerminal, Read};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

use lexopt::{Arg, Parser};

use crate::error::{Error, Result};
use crate::external;
use crate::filter::{Cutoffs, Names};
use crate::package::Rules;
use crate::scan::Extras;

const DEFAULT_KEEP: usize = 3;

#[derive(Debug)]
pub enum Invocation {
    Run(Box<Config>),
    Help,
    Version,
}

#[derive(Debug)]
pub struct Config {
    pub operation: Operation,
    /// The cache directories to clean, or all those of yay if there are none.
    pub cache_dirs: Vec<PathBuf>,
    pub rules: Rules,
    pub extras: Extras,
    pub force: bool,
    pub output: Output,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Operation {
    DryRun,
    Remove,
    Move(PathBuf),
}

#[allow(clippy::struct_excessive_bools)] // they are independent switches
#[derive(Clone, Copy, Debug)]
pub struct Output {
    pub color: bool,
    pub quiet: bool,
    pub null: bool,
    pub verbosity: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opt {
    Arch,
    CacheDir,
    DryRun,
    Force,
    Help,
    Ignore,
    Keep,
    MinAtime,
    MinMtime,
    Move,
    NoColor,
    Null,
    Quiet,
    Remove,
    RemoveBuildFiles,
    RemoveUninstalledDirs,
    Uninstalled,
    Verbose,
    Version,
}

const OPTIONS: [(&str, Option<char>, Opt); 19] = [
    ("arch", Some('a'), Opt::Arch),
    ("cachedir", Some('c'), Opt::CacheDir),
    ("dryrun", Some('d'), Opt::DryRun),
    ("force", Some('f'), Opt::Force),
    ("help", Some('h'), Opt::Help),
    ("ignore", Some('i'), Opt::Ignore),
    ("keep", Some('k'), Opt::Keep),
    ("move", Some('m'), Opt::Move),
    ("nocolor", None, Opt::NoColor),
    ("quiet", Some('q'), Opt::Quiet),
    ("remove", Some('r'), Opt::Remove),
    ("uninstalled", Some('u'), Opt::Uninstalled),
    ("version", Some('V'), Opt::Version),
    ("verbose", Some('v'), Opt::Verbose),
    ("null", Some('z'), Opt::Null),
    ("min-atime", None, Opt::MinAtime),
    ("min-mtime", None, Opt::MinMtime),
    ("remove-build-files", None, Opt::RemoveBuildFiles),
    ("remove-uninstalled-dirs", None, Opt::RemoveUninstalledDirs),
];

impl Opt {
    fn takes_value(self) -> bool {
        matches!(
            self,
            Self::Arch
                | Self::CacheDir
                | Self::Ignore
                | Self::Keep
                | Self::MinAtime
                | Self::MinMtime
                | Self::Move
        )
    }

    fn from_short(short: char) -> Result<Self> {
        OPTIONS
            .iter()
            .find(|(_, candidate, _)| *candidate == Some(short))
            .map(|&(_, _, option)| option)
            .ok_or_else(|| Error::Usage(format!("invalid option -- '{short}'")))
    }

    /// Finds an option by its name or by an unambiguous prefix of it.
    fn from_long(long: &str) -> Result<(&'static str, Self)> {
        let matches: Vec<_> = OPTIONS
            .iter()
            .filter(|(name, ..)| name.starts_with(long))
            .collect();
        let exact = matches.iter().find(|(name, ..)| *name == long);
        match (exact, matches.as_slice()) {
            (Some(&&(name, _, option)), _) | (None, &[&(name, _, option)]) => Ok((name, option)),
            (None, []) => Err(Error::Usage(format!("invalid option '--{long}'"))),
            (None, several) => {
                let names: Vec<_> = several
                    .iter()
                    .map(|(name, ..)| format!("'{name}'"))
                    .collect();
                Err(Error::Usage(format!(
                    "option '--{long}' is ambiguous; possibilities: {}",
                    names.join(" ")
                )))
            }
        }
    }
}

/// Command line options as given, before looking at how they combine.
#[allow(clippy::struct_excessive_bools)] // they are independent switches
#[derive(Default)]
struct Arguments {
    dry_run: bool,
    remove: bool,
    move_to: Option<PathBuf>,
    cache_dirs: Vec<PathBuf>,
    arch: Option<OsString>,
    keep: Option<usize>,
    names: Names,
    cutoffs: Cutoffs,
    uninstalled: bool,
    build_files: bool,
    uninstalled_dirs: bool,
    force: bool,
    no_color: bool,
    quiet: bool,
    null: bool,
    verbosity: u8,
}

pub fn parse(arguments: impl IntoIterator<Item = OsString>) -> Result<Invocation> {
    let mut parser = Parser::from_args(arguments);
    parser.set_short_equals(false);
    let mut arguments = Arguments::default();

    while let Some(argument) = parser
        .next()
        .map_err(|error| Error::Usage(error.to_string()))?
    {
        // The option, and how to call it in an error message.
        let (option, missing_value) = match argument {
            Arg::Value(target) => {
                arguments.names.targets.insert(target);
                continue;
            }
            Arg::Short(short) => (
                Opt::from_short(short)?,
                format!("option requires an argument -- '{short}'"),
            ),
            Arg::Long(long) => {
                let (name, option) = Opt::from_long(long)?;
                if !option.takes_value() && parser.optional_value().is_some() {
                    return Err(Error::Usage(format!(
                        "option '--{name}' does not allow an argument"
                    )));
                }
                (option, format!("option '--{name}' requires an argument"))
            }
        };
        match option {
            Opt::Help => return Ok(Invocation::Help),
            Opt::Version => return Ok(Invocation::Version),
            _ if option.takes_value() => {
                let value = parser.value().map_err(|_| Error::Usage(missing_value))?;
                arguments.set_value(option, value)?;
            }
            _ => arguments.set_flag(option),
        }
    }
    arguments
        .validate()
        .map(|config| Invocation::Run(Box::new(config)))
}

impl Arguments {
    fn set_flag(&mut self, option: Opt) {
        match option {
            Opt::DryRun => self.dry_run = true,
            Opt::Force => self.force = true,
            Opt::NoColor => self.no_color = true,
            Opt::Null => self.null = true,
            Opt::Quiet => self.quiet = true,
            Opt::Remove => self.remove = true,
            Opt::RemoveBuildFiles => self.build_files = true,
            Opt::RemoveUninstalledDirs => self.uninstalled_dirs = true,
            Opt::Uninstalled => self.uninstalled = true,
            Opt::Verbose => self.verbosity = self.verbosity.saturating_add(1),
            _ => unreachable!("{option:?} is not a flag"),
        }
    }

    fn set_value(&mut self, option: Opt, value: OsString) -> Result<()> {
        match option {
            Opt::Arch => self.arch = Some(value).filter(|arch| !arch.is_empty()),
            Opt::CacheDir => self.cache_dirs.push(value.into()),
            Opt::Ignore => self.names.ignored.extend(ignored(&value)?),
            Opt::Keep => self.keep = Some(keep(&value)?),
            Opt::MinAtime => self.cutoffs.atime = Some(time("min-atime", &value)?),
            Opt::MinMtime => self.cutoffs.mtime = Some(time("min-mtime", &value)?),
            Opt::Move => self.move_to = Some(value.into()),
            _ => unreachable!("{option:?} does not take a value"),
        }
        Ok(())
    }

    fn validate(mut self) -> Result<Config> {
        if self.uninstalled_dirs && !self.uninstalled {
            return Err(Error::fatal("option --remove-uninstalled-dirs requires -u"));
        }
        let operation = match (self.dry_run, self.remove, self.move_to) {
            (true, false, None) => Operation::DryRun,
            (false, true, None) => Operation::Remove,
            (false, false, Some(destination)) => Operation::Move(destination),
            (false, false, None) => {
                return Err(Error::fatal("no operation specified (use -h for help)"));
            }
            _ => return Err(Error::fatal("only one operation may be used at a time")),
        };
        if self.uninstalled {
            let installed = external::installed_packages()
                .ok_or_else(|| Error::fatal("failed to retrieve the list of installed packages"))?;
            self.names.ignored.extend(installed);
        }

        Ok(Config {
            operation,
            cache_dirs: self.cache_dirs,
            rules: Rules {
                keep: self.keep.unwrap_or(DEFAULT_KEEP),
                arch: self.arch,
                names: self.names,
                cutoffs: self.cutoffs,
            },
            extras: Extras {
                build_files: self.build_files,
                uninstalled_dirs: self.uninstalled_dirs,
            },
            force: self.force,
            output: Output {
                color: !self.no_color,
                quiet: self.quiet,
                null: self.null,
                verbosity: self.verbosity,
            },
        })
    }
}

/// Parses a number of versions to keep. One too large to represent keeps
/// everything.
fn keep(value: &OsStr) -> Result<usize> {
    value
        .to_str()
        .filter(|digits| !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .map(|digits| digits.parse().unwrap_or(usize::MAX))
        .ok_or_else(|| Error::fatal("argument to option -k must be a non-negative integer"))
}

fn time(option: &str, value: &OsStr) -> Result<i64> {
    external::parse_time(value).ok_or_else(|| {
        Error::fatal(format!(
            "argument to option --{option} must be of the form described by \
             'info \"Date input formats\" '."
        ))
    })
}

/// Parses a comma-separated list of package names, or reads one name per line
/// from standard input if the value is `-`.
fn ignored(value: &OsStr) -> Result<HashSet<OsString>> {
    let split = |bytes: &[u8], separator: u8| {
        bytes
            .split(|&byte| byte == separator)
            .filter(|name| !name.is_empty())
            .map(|name| OsStr::from_bytes(name).to_owned())
            .collect()
    };
    if value != "-" {
        return Ok(split(value.as_bytes(), b','));
    }
    let mut stdin = io::stdin().lock();
    if stdin.is_terminal() {
        return Ok(HashSet::new());
    }
    let mut names = Vec::new();
    stdin
        .read_to_end(&mut names)
        .map_err(|error| Error::fatal(format!("failed to read standard input: {error}")))?;
    Ok(split(&names, b'\n'))
}

/// yay's cache: `$XDG_CACHE_HOME/yay` or `~/.cache/yay`.
pub fn default_cache() -> Option<PathBuf> {
    let base = match env::var_os("XDG_CACHE_HOME") {
        Some(cache) => PathBuf::from(cache),
        None => PathBuf::from(env::var_os("HOME")?).join(".cache"),
    };
    Some(base.join("yay"))
}

pub const VERSION: &str = concat!(
    "yaycache ",
    env!("CARGO_PKG_VERSION"),
    "
Copyright (C) 2011 Dave Reisner <dreisner@archlinux.org>
Copyright (C) 2023 Antony Kellermann <antony@aokellermann.dev>
"
);

pub const USAGE: &str = concat!(
    "yaycache v",
    env!("CARGO_PKG_VERSION"),
    r#"

Flexible yay cache cleaning utility.

Usage: yaycache <operation> [options] [target ...]

Operations:
  -d, --dryrun      perform a dry run, only finding candidate packages
  -m, --move <dir>  move candidate packages to "dir" (build files not supported)
  -r, --remove      remove candidate packages

Options:
  -a, --arch <arch>       	scan for "arch". will not apply to build files. (default: all architectures)
  -c, --cachedir <dir>    	scan "dir" for packages. can be used more than once
                          	(default: '$XDG_CACHE_HOME/yay/*/'. if $XDG_CACHE_HOME is unset, the config directory will fall back to '$HOME/.cache/yay/*/')
  -f, --force             	apply force to mv(1) and rm(1) operations
  -i, --ignore <pkgs>     	ignore "pkgs", comma-separated. Alternatively, specify
                          	"-" to read package names from stdin, newline-
                          	delimited
  -k, --keep <num>        	keep "num" of each package in the cache (default: 3)
      --remove-build-files	remove package source build files
      --remove-uninstalled-dirs
                          	remove the whole cache directory of packages that
                          	are no longer installed, instead of individual
                          	files (requires -u)
      --min-atime <time>
      --min-mtime <time>  	keep packages with an atime/mtime that is not older
                          	than the time given, even if this means keeping more
                          	than specified through the '--keep' option. Accepts
                          	arguments according to 'info "Date input formats"',
                          	e.g. '30 days ago'
      --nocolor           	do not colorize output
  -z, --null              	use null delimiters for candidate names (only with -v
                          	and -vv)
  -q, --quiet             	minimize output
  -u, --uninstalled       	target uninstalled packages
  -v, --verbose           	increase verbosity. specify up to 3 times
  -h, --help              	display this help message and exit
  -V, --version           	display version information and exit
"#
);

#[cfg(test)]
mod tests {
    use super::*;

    fn config(arguments: &[&str]) -> Config {
        match parse(arguments.iter().map(OsString::from)) {
            Ok(Invocation::Run(config)) => *config,
            other => panic!("{arguments:?}: {other:?}"),
        }
    }

    fn error(arguments: &[&str]) -> String {
        match parse(arguments.iter().map(OsString::from)) {
            Err(Error::Usage(message) | Error::Fatal(message)) => message,
            other => panic!("{arguments:?}: {other:?}"),
        }
    }

    #[test]
    fn has_the_documented_defaults() {
        let config = config(&["-d"]);
        assert_eq!(config.operation, Operation::DryRun);
        assert_eq!(config.rules.keep, 3);
        assert!(config.cache_dirs.is_empty());
        assert!(!config.rules.cutoffs.is_set());
        assert!(!config.extras.build_files && !config.extras.uninstalled_dirs);
    }

    #[test]
    fn accepts_clusters_abbreviations_and_attached_values() {
        let config = config(&[
            "-rfvvk1",
            "--cache=/a",
            "-c",
            "/b",
            "--remove-b",
            "foo",
            "--",
            "-x",
        ]);
        assert_eq!(config.operation, Operation::Remove);
        assert!(config.force && config.extras.build_files);
        assert_eq!(config.output.verbosity, 2);
        assert_eq!(config.rules.keep, 1);
        assert_eq!(config.cache_dirs, ["/a", "/b"].map(PathBuf::from));
        assert_eq!(
            config.rules.names.targets,
            HashSet::from(["foo".into(), "-x".into()])
        );
    }

    #[test]
    fn an_exact_name_is_not_ambiguous() {
        assert_eq!(config(&["--remove"]).operation, Operation::Remove);
    }

    #[test]
    fn parses_the_number_to_keep() {
        assert_eq!(config(&["-dk003"]).rules.keep, 3);
        assert_eq!(
            config(&["-dk99999999999999999999999"]).rules.keep,
            usize::MAX
        );
        for value in ["", "-1", "+1", "a", "1 ", "=1"] {
            assert!(
                error(&["-d", "-k", value]).contains("non-negative integer"),
                "{value}"
            );
        }
    }

    #[test]
    fn splits_ignored_packages() {
        assert_eq!(
            config(&["-d", "-i", "a,b", "--ignore=c,"])
                .rules
                .names
                .ignored,
            HashSet::from(["a".into(), "b".into(), "c".into()])
        );
    }

    #[test]
    fn explains_mistakes() {
        for (arguments, expected) in [
            (&["-Z"][..], "invalid option -- 'Z'"),
            (&["--nope"], "invalid option '--nope'"),
            (&["-k"], "option requires an argument -- 'k'"),
            (&["--keep"], "option '--keep' requires an argument"),
            (&["--dry=1"], "option '--dryrun' does not allow an argument"),
            (
                &["--re"],
                "option '--re' is ambiguous; possibilities: \
                 'remove' 'remove-build-files' 'remove-uninstalled-dirs'",
            ),
            (&[], "no operation specified (use -h for help)"),
            (&["-dr"], "only one operation may be used at a time"),
            (
                &["-r", "-m", "/"],
                "only one operation may be used at a time",
            ),
            (
                &["-r", "--remove-uninstalled-dirs"],
                "option --remove-uninstalled-dirs requires -u",
            ),
        ] {
            assert_eq!(error(arguments), expected, "{arguments:?}");
        }
    }
}
