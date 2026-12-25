# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Overview

yaycache is a cache cleaning utility for the `yay` AUR helper on Arch Linux. It removes old cached packages, keeping configurable versions (default: 3). Written in Rust; up to 0.4.1 it was a bash script inspired by `paccache` from pacman-contrib. The design and the deliberate differences from bash are in `docs/superpowers/specs/2026-12-24-rust-rewrite-design.md`.

## Commands

```bash
git submodule update --init   # once: vendored bats-core + helpers in tests/lib/
make                          # binary, man page, service file, all under target/
make lint                     # rustfmt + clippy (pedantic), warnings are errors
make check                    # Rust tests + BATS suite, sandboxed with bubblewrap
make check-docker             # lint, both suites, staged install in an Arch container
make differential             # compare with bash 0.4.1 on random caches (needs pacsort)
make install PREFIX=/usr DESTDIR=/path/to/staging
```

Cargo builds the binary; the hand-written `Makefile` does what cargo cannot (man page, systemd units, install). The version lives only in `Cargo.toml`. `rust-version` must not exceed what Arch ships.

## Architecture

| Module | Responsibility |
|---|---|
| `main` | The steps of a run: scan everything, then list, remove or move; summary |
| `cli` | Arguments to a validated `Config`; accepts unambiguous long-option prefixes, as makepkg's parseopts does |
| `scan` | One cache directory to its candidates; `.SRCINFO`; build files |
| `package` | File name parsing, signatures, which versions to keep |
| `version` | libalpm-compatible version comparison |
| `filter` | Package name lists and age cutoffs |
| `walk` | Directory traversal that never follows symlinks |
| `remove` | Unlinking relative to open directories; pruning empty directories |
| `external` | The only module that starts processes: git, pacman, date, sudo, and mv/rm/find fed with paths |
| `message`, `size`, `error` | makepkg-style messages, human-readable sizes, error type |

Runtime dependencies are only `rustix` and `lexopt`; `unsafe` is forbidden.

`systemd/yaycache.service.in` runs `yaycache -r $YAYCACHE_ARGS`; the variable comes from `/etc/yaycache.conf` (installed from `yaycache.conf`) or `~/.config/yaycache.conf`.

### Yay cache structure

Yay cache directories (`~/.cache/yay/*/`) are git clones holding `PKGBUILD` and other tracked AUR files, untracked build leftovers (`src/`, `pkg/`, tarballs, nested git clones) and built packages. `git ls-files --others` lists a nested repository as a single directory, which `scan` then walks.

## Rules

- **Every filename inside a cache directory is attacker-controlled**: the AUR maintainer picks the tracked names, and `yay -S` clones the repo before anything is built. Paths stay `PathBuf`/`OsString`, are converted lossily only for messages, and are NUL-delimited when piped to another program, with `--` before them.
- Never sort versions with `sort_by`: libalpm's ordering has cycles (`1.` < `1.1` < `1..a` < `1.`) and `sort_by` may panic on them. `package::insert_by_version` is the safe way.
- File candidates are removed through `remove::Root`, relative to the cache directory's descriptor with `O_NOFOLLOW` for every component, so a swapped symlink cannot redirect a removal. Only `--remove-uninstalled-dirs` removes recursively.
- None of our code runs as root. When a directory to change is not writable (rare), sudo runs `xargs -0 rm`, `xargs -0 rm -r` and `find ... -delete`. `privilege.bats` asserts the exact argv.
- Moving always goes through `mv`, which handles other filesystems.
- Build files are scanned only when the directory is the top of a git work tree: elsewhere `git ls-files --others` reports the contents of an enclosing repository (a `$HOME` that is one), PKGBUILD included.
- A failed scan must not pass for an empty one: report it, drop that scan's results, continue with the other directories, exit 1.
- A signature without its package is left alone.
- The summary's `N candidates` / `N files removed` counts candidate files (packages, signatures and build files), and a whole directory as one.

## Testing

Everything that runs yaycache goes through `tests/sandbox.sh` (bubblewrap: tmpfs `HOME` and `/tmp`, no network, read-only source tree, shim sudo/pacman). `.cargo/config.toml` makes `cargo test` and `cargo run` do so too. **Never run bats or a built binary directly**; for a single file use `tests/sandbox.sh -- tests/lib/bats-core/bin/bats <file>`. Details in `tests/README.md`.

- Each `.bats` file needs a sandbox of its own (`make check` does this): files share paths under `/tmp`.
- Prefer asserting on `list_candidates` output or on-disk file counts over the summary's number.
- Use `create_realistic_yay_cache` / `create_aur_pkg_dir` + `assert_tree` for end-to-end scenarios; `HOME` is unique per test so running without `-c` is safe.
- Privilege tests use `SUDO_SHIM_MODE=passthrough` to capture the command handed to sudo; they are skipped for root.
- Fixtures with newlines in filenames: count with `count_packages_nul`, not `count_packages`, and do not use `snapshot_tree`/`assert_tree`, which are line-based.
- To make a tool fail, put a shim in a per-test directory and prepend it to `PATH` (`scan_failures.bats`).
- In `tests/differential/compare.sh`, file ages are half a day off from any cutoff and access times are restored after copying; without that, cases fail at random.

## Releasing

1. Bump `version` in `Cargo.toml`, run `cargo check` to update `Cargo.lock`, commit (`bump to X.Y.Z`), then `git tag -s vX.Y.Z -m vX.Y.Z` (tags are SSH-signed with the YubiKey, so tagging needs the user present) and push master + tag. **No GitHub Releases are created**, tags only; the AUR package downloads `archive/vX.Y.Z.tar.gz`.
2. AUR `yaycache` lives in `~/repos/aur/yaycache`: bump `pkgver`, `updpkgsums`, `makepkg --printsrcinfo > .SRCINFO`, commit, push. The b2sum cannot be computed before the tag exists on GitHub (its gzip output differs from a local `git archive`). The first Rust release also needs the new PKGBUILD drafted in `docs/aur/PKGBUILD`.
3. The GitHub tarball has **no submodules**, so `make check` cannot run from it. The AUR PKGBUILD deliberately has no `check()`: it is not worth making every AUR builder install bats, and bwrap cannot create namespaces in chroot/container builds.
4. To rehearse the AUR build before tagging: `git archive --format=tar.gz --prefix=yaycache-X.Y.Z/ HEAD`, point a copy of the PKGBUILD's `source=` at that file, and run `makepkg -f` as an unprivileged user in a disposable `archlinux:base-devel` container.
5. Website (https://yaycache.aok.site, GitHub Pages from `gh-pages:/docs`) is the rendered man page. Refresh it in a worktree: `git worktree add ../yaycache-gh-pages gh-pages`, merge master, `make html`, copy `target/yaycache.8.html` to `docs/index.html`, commit, push. The committed `docs/asciidoc.{css,js}` do not need regenerating.
