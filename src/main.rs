//! yaycache removes old packages and build files from the cache of yay.
//!
//! A run has three steps: [`cli`] turns the command line into a [`Config`],
//! [`scan`] finds the candidates in each cache directory, and this module
//! lists, removes or moves them. Nothing is changed until every directory has
//! been scanned.

mod cli;
mod error;
mod external;
mod filter;
mod message;
mod package;
mod remove;
mod scan;
mod size;
mod version;
mod walk;

use std::collections::HashSet;
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, BufWriter, Write};
use std::ops::ControlFlow;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

use rustix::fs::Access;

use cli::{Config, Invocation, Operation};
use error::{Error, Result};
use external::Runner;
use message::{Messenger, printable};
use remove::Root;
use scan::Scan;
use walk::walk;

fn main() -> ExitCode {
    remove::allow_many_open_files();
    let mut messenger = Messenger::new(false, false);
    let result = cli::parse(env::args_os().skip(1)).and_then(|invocation| match invocation {
        Invocation::Help => Ok(io::stdout().write_all(cli::USAGE.as_bytes())?),
        Invocation::Version => Ok(io::stdout().write_all(cli::VERSION.as_bytes())?),
        Invocation::Run(config) => {
            messenger = Messenger::new(config.output.quiet, config.output.color);
            run(&config, messenger)
        }
    });

    match result {
        Ok(()) => return ExitCode::SUCCESS,
        Err(Error::Usage(message)) => {
            let _ = writeln!(io::stderr(), "yaycache: {message}");
        }
        Err(Error::Fatal(message)) => messenger.error(message),
        // Whoever was reading the output is not interested in more of it.
        Err(Error::Output(error)) if error.kind() == io::ErrorKind::BrokenPipe => {}
        Err(Error::Output(error)) => messenger.error(format_args!("failed to write: {error}")),
        Err(Error::Reported) => {}
    }
    ExitCode::FAILURE
}

fn run(config: &Config, messenger: Messenger) -> Result<()> {
    if let Operation::Move(destination) = &config.operation
        && !destination.is_dir()
    {
        return Err(Error::fatal(format!(
            "destination directory '{}' does not exist or is not a directory",
            printable(destination)
        )));
    }

    let mut scans = Vec::new();
    let mut failed = false;
    for path in cache_dirs(&config.cache_dirs)? {
        let scan = scan::scan(path, &config.rules, config.extras, messenger);
        failed |= scan.failed;
        if !scan.is_empty() {
            scans.push(scan);
        }
    }

    if scans.is_empty() {
        messenger.info("no candidate packages found for pruning")?;
    } else {
        if matches!(config.operation, Operation::Move(_)) {
            // Moving build files is not supported.
            for scan in &mut scans {
                scan.build_files.clear();
            }
        }
        // Before there is nothing left to measure.
        let saved = total_size(&scans);
        match &config.operation {
            Operation::DryRun => {
                if config.output.verbosity > 0 && !messenger.is_quiet() {
                    messenger.info("Candidate files:")?;
                    list(&scans, config)?;
                }
            }
            Operation::Remove => remove(&scans, config, messenger)?,
            Operation::Move(destination) => move_to(destination, &scans, config, messenger)?,
        }
        summarize(&config.operation, scans.len(), saved, messenger)?;
    }

    if failed { Err(Error::Reported) } else { Ok(()) }
}

/// The absolute paths of the cache directories to scan, each listed once.
fn cache_dirs(given: &[PathBuf]) -> Result<Vec<PathBuf>> {
    if given.is_empty() {
        let Some(cache) = cli::default_cache() else {
            return Ok(Vec::new());
        };
        return default_cache_dirs(&cache).map_err(|error| {
            Error::fatal(format!("failed to read '{}': {error}", printable(&cache)))
        });
    }

    let mut directories = Vec::new();
    for path in given {
        if !path.is_dir() {
            return Err(Error::fatal(format!(
                "cachedir '{}' does not exist or is not a directory",
                printable(path)
            )));
        }
        let path = absolute(path).map_err(|error| {
            Error::fatal(format!("failed to resolve '{}': {error}", printable(path)))
        })?;
        if !directories.contains(&path) {
            directories.push(path);
        }
    }
    Ok(directories)
}

/// The directories in yay's cache. There are none if it does not exist.
fn default_cache_dirs(cache: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(absolute(cache)?) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut directories = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if !entry.file_name().as_bytes().starts_with(b".") && path.is_dir() {
            directories.push(path);
        }
    }
    directories.sort();
    Ok(directories)
}

/// Makes a path absolute and removes `.` and `..` from it, as `cd` does: a
/// symlink stays in the path.
fn absolute(path: &Path) -> io::Result<PathBuf> {
    let mut absolute = PathBuf::new();
    for component in std::path::absolute(path)?.components() {
        if component == Component::ParentDir {
            absolute.pop();
        } else {
            absolute.push(component);
        }
    }
    Ok(absolute)
}

/// The disk space taken up by all candidates.
fn total_size(scans: &[Scan]) -> u64 {
    let files: u64 = files(scans).map(|(_, file)| file.size).sum();
    let mut seen = HashSet::new();
    let directories: u64 = whole_directories(scans)
        .map(|path| directory_size(path, &mut seen))
        .sum();
    files + directories
}

/// The size of the files in a directory, counting hard links once. This is only
/// informative, so whatever cannot be read is left out.
fn directory_size(path: &Path, seen: &mut HashSet<(u64, u64)>) -> u64 {
    let mut size = 0;
    let _ = walk(path, |path, file_type| {
        if (file_type.is_file() || file_type.is_symlink())
            && let Ok(metadata) = fs::symlink_metadata(path)
            && (metadata.nlink() == 1 || seen.insert((metadata.dev(), metadata.ino())))
        {
            size += metadata.size();
        }
        Ok(ControlFlow::Continue(()))
    });
    size
}

/// All candidate files with the directory they belong to: packages first.
fn files(scans: &[Scan]) -> impl Iterator<Item = (&Scan, &filter::FileEntry)> {
    let packages = scans
        .iter()
        .flat_map(|scan| scan.packages.iter().map(move |file| (scan, file)));
    let build_files = scans
        .iter()
        .flat_map(|scan| scan.build_files.iter().map(move |file| (scan, file)));
    packages.chain(build_files)
}

fn file_paths(scans: &[Scan]) -> impl Iterator<Item = PathBuf> {
    files(scans).map(|(scan, file)| scan.path.join(&file.path))
}

fn whole_directories(scans: &[Scan]) -> impl Iterator<Item = &Path> {
    scans
        .iter()
        .filter(|scan| scan.whole)
        .map(|scan| scan.path.as_path())
}

/// Lists the candidates in as much detail as the verbosity asks for.
fn list(scans: &[Scan], config: &Config) -> io::Result<()> {
    let mut candidates: Vec<_> = files(scans)
        .map(|(scan, file)| (scan.path.join(&file.path), Some(&scan.path)))
        .chain(whole_directories(scans).map(|path| (path.to_owned(), None)))
        .collect();
    // By bytes: comparing paths would compare them component by component.
    candidates.sort_unstable_by(|(a, _), (b, _)| a.as_os_str().cmp(b.as_os_str()));

    let delimiter = if config.output.null { b"\0" } else { b"\n" };
    let mut stdout = BufWriter::new(io::stdout().lock());
    let mut current = None;
    for (path, cache_dir) in &candidates {
        match config.output.verbosity {
            1 => {
                stdout.write_all(path.file_name().unwrap_or_default().as_bytes())?;
                stdout.write_all(delimiter)?;
            }
            2 => {
                stdout.write_all(path.as_os_str().as_bytes())?;
                stdout.write_all(delimiter)?;
            }
            _ => {
                if cache_dir.is_some() && *cache_dir != current {
                    current = *cache_dir;
                    let name = cache_dir.and_then(|path| path.file_name());
                    stdout.write_all(name.unwrap_or_default().as_bytes())?;
                    stdout.write_all(b":\n")?;
                }
                stdout.write_all(b"  ")?;
                stdout.write_all(path.as_os_str().as_bytes())?;
                stdout.write_all(b"\n")?;
            }
        }
    }
    stdout.flush()
}

fn remove(scans: &[Scan], config: &Config, messenger: Messenger) -> Result<()> {
    if removal_needs_root(scans) {
        remove_as_root(scans, config, Runner::escalate(messenger)?)
    } else {
        remove_directly(scans, config, messenger)
    }
}

/// Removes files, then whole directories, then the directories left empty. If
/// anything in one step fails, still finishes that step but skips the rest.
fn remove_directly(scans: &[Scan], config: &Config, messenger: Messenger) -> Result<()> {
    let removal = Removal {
        messenger,
        verbose: config.output.verbosity > 0,
        force: config.force,
    };
    removal.remove_files(scans)?;
    removal.remove_whole_directories(scans)?;
    removal.prune(scans)
}

struct Removal {
    messenger: Messenger,
    verbose: bool,
    force: bool,
}

impl Removal {
    fn remove_files(&self, scans: &[Scan]) -> Result<()> {
        let mut stdout = BufWriter::new(io::stdout().lock());
        let mut result = Ok(());
        for scan in scans.iter().filter(|scan| !scan.whole) {
            let mut root = match Root::open(&scan.path) {
                Ok(root) => root,
                Err(error) => {
                    result = Err(self.report(&scan.path, &error));
                    continue;
                }
            };
            for file in scan.packages.iter().chain(&scan.build_files) {
                let path = scan.path.join(&file.path);
                match root.remove_file(&file.path) {
                    Ok(()) if self.verbose => writeln!(stdout, "removed '{}'", printable(path))?,
                    Ok(()) => {}
                    Err(error) if self.force && error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => result = Err(self.report(&path, &error)),
                }
            }
        }
        stdout.flush()?;
        result
    }

    fn remove_whole_directories(&self, scans: &[Scan]) -> Result<()> {
        let mut result = Ok(());
        for directory in whole_directories(scans) {
            let mut removed = true;
            remove::remove_tree(directory, |path, error| {
                removed = false;
                if !(self.force && error.kind() == io::ErrorKind::NotFound) {
                    result = Err(self.report(path, &error));
                }
            });
            if removed && self.verbose {
                writeln!(io::stdout(), "removed directory '{}'", printable(directory))?;
            }
        }
        result
    }

    fn prune(&self, scans: &[Scan]) -> Result<()> {
        let mut result = Ok(());
        for scan in scans.iter().filter(|scan| !scan.build_files.is_empty()) {
            match Root::open(&scan.path) {
                Ok(root) => root.prune_empty_directories(|path, error| {
                    result = Err(self.report(&scan.path.join(path), &error));
                }),
                Err(error) => result = Err(self.report(&scan.path, &error)),
            }
        }
        result
    }

    fn report(&self, path: &Path, error: &io::Error) -> Error {
        self.messenger
            .error(format_args!("cannot remove '{}': {error}", printable(path)));
        Error::Reported
    }
}

/// Leaves the work to well-known tools rather than run any of ours as root.
fn remove_as_root(scans: &[Scan], config: &Config, runner: Runner) -> Result<()> {
    let options = tool_options(config);
    if files(scans).next().is_some() {
        // Not recursive: a directory posing as a package must survive.
        let command = [&["xargs", "-0", "rm"], options.as_slice(), &["--"]].concat();
        runner.run_with_paths(&command, file_paths(scans))?;
    }
    if whole_directories(scans).next().is_some() {
        let command = [&["xargs", "-0", "rm", "-r"], options.as_slice(), &["--"]].concat();
        runner.run_with_paths(&command, whole_directories(scans))?;
    }
    let prunable = prunable_directories(scans);
    if !prunable.is_empty() {
        let command = "find -files0-from - -depth -type d -empty -delete";
        let command: Vec<_> = command.split(' ').collect();
        runner.run_with_paths(&command, prunable)?;
    }
    Ok(())
}

fn move_to(
    destination: &Path,
    scans: &[Scan],
    config: &Config,
    messenger: Messenger,
) -> Result<()> {
    if files(scans).next().is_none() && whole_directories(scans).next().is_none() {
        return Ok(());
    }
    let runner = if !rustix::process::geteuid().is_root()
        && (!is_writable(destination)
            || parents_need_root(scans)
            // Moving a directory changes its parent entry.
            || whole_directories(scans).any(|path| !path.is_symlink() && !is_writable(path)))
    {
        Runner::escalate(messenger)?
    } else {
        Runner::Direct
    };
    let destination = std::path::absolute(destination)
        .map_err(|error| Error::fatal(format!("failed to resolve destination: {error}")))?;

    let mut command: Vec<&OsStr> = ["xargs", "-0", "mv"].map(OsStr::new).to_vec();
    command.extend(tool_options(config).into_iter().map(OsStr::new));
    command.extend([OsStr::new("-t"), destination.as_os_str(), OsStr::new("--")]);
    let directories = whole_directories(scans).map(Path::to_owned);
    runner.run_with_paths(&command, file_paths(scans).chain(directories))
}

/// The options for `rm` or `mv` that match ours.
fn tool_options(config: &Config) -> Vec<&'static str> {
    let force = config.force.then_some("-f");
    let verbose = (config.output.verbosity > 0).then_some("-v");
    force.into_iter().chain(verbose).collect()
}

fn removal_needs_root(scans: &[Scan]) -> bool {
    if rustix::process::geteuid().is_root() {
        return false;
    }
    // Pruning and removing whole directories change every directory below.
    parents_need_root(scans)
        || prunable_directories(scans)
            .iter()
            .map(PathBuf::as_path)
            .chain(whole_directories(scans))
            .any(contains_unwritable_directory)
}

fn contains_unwritable_directory(directory: &Path) -> bool {
    let result = walk(directory, |path, file_type| {
        Ok(if file_type.is_dir() && !is_writable(path) {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        })
    });
    matches!(result, Ok(ControlFlow::Break(())))
}

/// Whether any candidate is in a directory that we cannot change.
fn parents_need_root(scans: &[Scan]) -> bool {
    let mut checked = HashSet::new();
    let mut unwritable = |cache_dir: &Path, parent: &Path| {
        let directory = cache_dir.join(parent);
        checked.insert(directory.clone()) && !is_writable(&directory)
    };
    scans.iter().any(|scan| {
        let mut previous = None;
        scan.packages
            .iter()
            .chain(&scan.build_files)
            .filter_map(|file| file.path.parent())
            .any(|parent| {
                previous.replace(parent) != Some(parent) && unwritable(&scan.path, parent)
            })
    }) || whole_directories(scans)
        .filter_map(Path::parent)
        .any(|parent| !is_writable(parent))
}

fn is_writable(path: &Path) -> bool {
    rustix::fs::access(path, Access::WRITE_OK).is_ok()
}

/// The top-level directories, other than `.git`, of every cache directory with
/// build files to remove.
fn prunable_directories(scans: &[Scan]) -> Vec<PathBuf> {
    scans
        .iter()
        .filter(|scan| !scan.build_files.is_empty())
        .filter_map(|scan| fs::read_dir(&scan.path).ok())
        .flatten()
        .flatten()
        .filter(|entry| {
            entry.file_name() != ".git" && entry.file_type().is_ok_and(|kind| kind.is_dir())
        })
        .map(|entry| entry.path())
        .collect()
}

fn summarize(
    operation: &Operation,
    count: usize,
    saved: u64,
    messenger: Messenger,
) -> io::Result<()> {
    if messenger.is_quiet() {
        return Ok(());
    }
    let outcome = match operation {
        Operation::DryRun => format!("finished dry run: {count} candidates"),
        Operation::Remove => format!("finished: {count} files removed"),
        Operation::Move(destination) => {
            format!(
                "finished: {count} packages moved to '{}'",
                printable(destination)
            )
        }
    };
    writeln!(io::stdout())?;
    messenger.info(format_args!(
        "{outcome} (disk space saved: {})",
        size::human(saved)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_paths_absolute_like_cd() {
        for (path, expected) in [
            ("/a/b/", "/a/b"),
            ("/a/./b/../c//", "/a/c"),
            ("/../..", "/"),
        ] {
            let absolute = absolute(Path::new(path)).unwrap();
            assert_eq!(absolute.as_os_str(), expected, "{path}");
        }
    }
}
