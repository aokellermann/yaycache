# yaycache in Rust: design

## Goal

Replace the bash/AWK implementation with an idiomatic Rust binary that behaves
the same from the outside, and prove it without touching the developer's host.

Success criteria:

- The BATS suite passes against the Rust binary, apart from the test changes
  listed under Testing.
- On generated caches, Rust and bash 0.4.1 select the same candidates and leave
  the same tree behind, apart from the differences listed below.
- `cargo fmt --check` and `cargo clippy -- -D warnings` are clean.

Out of scope: new features, config formats, a library API, async, tagging or
pushing a release, and edits to the AUR repository.

## Interface

Unchanged: options (including unambiguous long-option prefixes), message text
and streams, colours, `yaycache.conf`, the systemd units, zsh completion, man
page and default cache directories.

### Deliberate differences

| # | bash 0.4.1 | Rust |
|---|---|---|
| 1 | `.sig` files count as versions, so `-k1` on two signed versions deletes both packages and keeps a signature | A signature follows its package and never counts toward `--keep`. A signature with no package is left alone, as decided in PR #27, which never reached master |
| 2 | Build files are excluded by the unanchored regex `.pkg.tar*` over the full path, so `pkg/tailscale/...` is never removed | Excluded only if the file name contains the literal `.pkg.tar` |
| 3 | A failed removal exits with 123 (from `xargs`) | Exits 1, as the man page says |
| 4 | `-c ''` silently falls back to the default cache | Error: the directory does not exist |
| 5 | `--min-mtime @0` / `--min-atime @0` disables the filter | A cutoff at the epoch, like any other time |
| 6 | An unreadable cache directory aborts the run, or passes for an empty one | Reported and skipped; the others continue and the exit code is 1 |
| 7 | `-vv` listings are sorted by locale | Sorted by byte value |
| 8 | `rm -v` lists every file inside a whole directory it removes, and its messages are those of `rm` | One line per whole directory; error messages are yaycache's own |
| 9 | An unwritable cache directory triggers sudo even if nothing in it is removed | Only directories that are changed matter; those inside a whole directory to remove do too |
| 10 | An empty `XDG_CACHE_HOME` means `/yay`, a relative one the current directory | Ignored in favour of `~/.cache`, as the XDG specification says |
| 11 | An unreadable `.SRCINFO` counts as missing; a symlink is followed | Both are scan failures, so the directory is kept |
| 12 | Output of a failing `pacman -Qq` is used if there is any | Aborts |
| 13 | A cache directory given twice is scanned twice, so removal fails | Scanned once |
| 14 | With age cutoffs, nothing is found in a cache directory that is a symlink | Scanned like any other |
| 15 | `-c .` compares `.` with the package names when looking for build files | Compares the directory's real name |
| 16 | `-h` with an invalid option after it is an error | Prints the help |
| 17 | `-vvv` prints a header for a whole directory if given without a trailing slash | No header |
| 18 | An unreadable default cache counts as empty | An error |
| 19 | The summary counts cache directories with candidates | It counts the candidates, as decided in PR #26, which never reached master |
| 20 | `-m` with `--remove-build-files` scans and counts build files it does not move | Does not scan them |

Preserved although odd: with `--min-atime`/`--min-mtime`, packages are also
searched for in subdirectories; without them, only at the top level.

## Architecture

One binary crate, edition 2024, `unsafe_code = "forbid"`, no async.

| Module | Responsibility |
|---|---|
| `main` | Exit code and top-level error reporting |
| `cli` | Arguments to a validated `Config`; usage and version text |
| `message` | `==>` messages, colour, quiet mode |
| `version` | libalpm-compatible version comparison |
| `package` | File name parsing, grouping, signatures, keep selection |
| `filter` | Package include/ignore lists and age cutoffs |
| `scan` | One cache directory to its candidates; `.SRCINFO`; build files |
| `external` | The only module that starts processes: git, pacman, date, sudo, mv |
| `remove` | Unlinking, recursive removal, pruning empty directories |
| `size` | Size totals and human-readable formatting |

`version`, `package`, `filter` and `size` formatting are pure and do no I/O.
The operation is an enum (`DryRun`, `Remove`, `Move(PathBuf)`), so an invalid
combination cannot be represented after parsing.

Runtime dependencies: `rustix` (safe `openat`/`unlinkat`) and `lexopt`
(arguments as `OsString`; prefix matching is added on top). Development
dependencies: `tempfile` and `proptest`. `clap` is rejected for size and for
changing the help and error text; libalpm bindings because soname bumps would
break the package.

## Data flow

1. Parse and validate arguments; resolve dates with `date -d`, installed
   packages with `pacman -Qq`.
2. Scan each cache directory into file candidates and, with
   `--remove-uninstalled-dirs`, whole-directory candidates.
3. Total the sizes and check whether any parent directory is unwritable.
4. Print, remove or move, then summarise.

Paths are `PathBuf`/`OsString` throughout, never `String`. They are converted
lossily only in messages; candidate listings write the raw bytes.

Build files come from `git ls-files -z --others`, only when the directory is
the top of a work tree (compared by device and inode).

## Removal

**Normal case.** A file candidate is a cache directory plus a relative path.
Its parent is reached from an open cache-directory descriptor one component at
a time with `O_NOFOLLOW`, then the file is removed with `unlinkat`. A swapped
symlink therefore makes removal fail instead of redirecting it, and a directory
posing as a file fails with "Is a directory". Whole directories
are removed bottom-up the same way, carrying on after failures, as are empty
build directories, never the clone's own `.git`. Neither recurses, so depth
cannot overflow the stack; the limit on open files is raised to allow for one
per level.

**Root needed (rare).** No Rust code runs as root. The NUL-delimited list is
piped to the same commands as today: `sudo xargs -0 rm [-f] [-v] --`,
`sudo xargs -0 rm -r ... --` and `sudo find -files0-from - ... -delete`.

**Move.** Always `xargs -0 mv ... -t <dir> --`, with or without sudo, because
`mv` already handles moves across filesystems.

## Errors

A small hand-written error enum; no panics on bad input, no `unwrap` outside
tests. Usage errors, a missing directory or failed escalation stop the run
before anything is removed. A directory that fails to scan is reported, its
results are dropped, the others continue, and the exit code is 1. If a removal
fails, the remaining files of that step are still attempted, later steps are
skipped, and the exit code is 1.

## Build and packaging

Cargo builds the binary; `Cargo.lock` is committed. Autotools, m4 and the
libmakepkg and pacsort dependencies go away. A short hand-written `Makefile`
provides `all`, `check`, `check-docker`, `doc`, `install` and `clean`, honouring
`PREFIX`, `SYSCONFDIR` and `DESTDIR`. The version lives only in `Cargo.toml`.

The AUR package becomes architecture-specific with `cargo` as a build
dependency. A proposed PKGBUILD is written up for review, not applied.
`CLAUDE.md`, `README.md` and `tests/README.md` are updated.

## Testing

Compiling runs on the host as usual (`target/`, plus crate downloads in
`~/.cargo`). **Every test binary and every yaycache run happens inside
`tests/sandbox.sh` or Docker**, including `cargo test` binaries. The real yay
cache, sudo and pacman are never used.

- **Unit tests** beside each pure module.
- **Property tests** for file name parsing (arbitrary bytes), keep selection
  (never more than the excess, always the oldest) and version ordering.
- **Version oracle:** compare against the real `vercmp` on generated pairs.
- **BATS:** kept as the end-to-end suite. `size_to_human.bats` (16 tests)
  becomes Rust unit tests. The two crashing-`pacsort` tests become an
  unreadable-directory test, as there is no pacsort. New tests cover
  differences 1 to 5 and a symlink swapped in for a parent directory.
- **Differential:** a script extracts bash 0.4.1 from git, generates random
  caches and flags, runs both in the sandbox and compares candidates and the
  resulting tree.
- **Docker:** build, suite, staged install, and the suite against the installed
  copy. The entrypoint's current `ExecStart` check predates `$YAYCACHE_ARGS`
  and is corrected.
- **Performance:** time a large `--remove-build-files` dry run against bash;
  add threads only if the measurement calls for them.
