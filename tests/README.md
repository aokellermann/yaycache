# yaycache test suite

Three kinds of tests, all of which run yaycache only inside an isolated
environment, so a bug in it or in a test can never touch the developer's real
`~/.cache/yay`, `/tmp` or privileges:

- **Rust unit and property tests**, next to the code in `src/`. Version
  ordering is checked against the real `vercmp`.
- **BATS tests** (`bats-core`, vendored under `lib/`) that run the built binary
  end to end.
- **A comparison with bash 0.4.1**, the last version before the rewrite, on
  random caches (`differential/`).

## Running

```bash
git submodule update --init      # once: fetches bats-core + helper libraries
make check                       # Rust and BATS tests, sandboxed with bubblewrap
make -j8 -O check                # the same, side by side
make check-docker                # the same and more in a disposable Arch container
make differential                # comparison with bash 0.4.1; needs pacsort
tests/differential/run.sh 500 7  # the same, with 500 cases and random seed 7
```

`cargo test` and `cargo run` are sandboxed too, by the `runner` setting in
`.cargo/config.toml`.

Run a single file (or pass `--filter` etc. to bats) after `make build`:

```bash
tests/sandbox.sh -- tests/lib/bats-core/bin/bats tests/integration/privilege.bats
```

Test an installed copy instead of the build tree:

```bash
YAYCACHE=/usr/bin/yaycache make check
```

## Isolation layers

| Layer | Provided by | What it guarantees |
|---|---|---|
| bubblewrap sandbox | `sandbox.sh` | Fresh tmpfs `HOME`, `/tmp`, `/var/tmp`, `/run`; no network; own PID/IPC/UTS/user namespaces; `/usr` and the source/build trees read-only; environment cleared |
| Shim binaries | `shims/sudo`, `shims/pacman` | First on `PATH`. `sudo` records every call and refuses (or, with `SUDO_SHIM_MODE=passthrough`, runs the command unprivileged so its arguments can be asserted). `pacman -Qq` answers from `PACMAN_SHIM_INSTALLED` |
| Per-test HOME | `require_sandbox` in `common.bash` | `HOME` (and an unset `XDG_CACHE_HOME`) point at a directory unique to the test, so tests that rely on default cachedir resolution cannot bleed into each other |
| Guard | `require_sandbox` | Every test aborts unless `YAYCACHE_SANDBOX=1`, i.e. it was launched via `sandbox.sh` |
| Container | `docker/` | `make lint`, `make check`, and `make install DESTDIR=…` + the suite against the installed copy on a clean `archlinux:base-devel` image, as an unprivileged user, with `--network none --cap-drop ALL` |

`sandbox.sh --no-bwrap` (or `YAYCACHE_NO_SANDBOX=1`) skips only the mount
and namespace layer; the shims, environment scrubbing and throwaway HOME are
kept. This is what the container uses, since docker's default seccomp
profile does not allow the user namespaces bubblewrap needs. Tests marked
`bwrap_only` are skipped in that mode.

`integration/sandbox.bats` self-checks all of the above and should be the
first thing to look at if the suite ever behaves surprisingly.

## Layout

- `common.bash` – shared helpers: mock package/cache builders, the realistic
  `create_realistic_yay_cache` fixture (AUR clones with tracked
  PKGBUILD/.SRCINFO, built packages, nested upstream git clone, `src/`,
  `pkg/`, tarball), `snapshot_tree`/`assert_tree`, `list_candidates`.
- `unit/` – package and build file selection, through the command line.
- `integration/` – one file per feature or mode. The ones that only make
  sense inside the sandbox: `default_cachedir` (no `-c`), `privilege`
  (unwritable dirs, sudo command line), `uninstalled` (`-u` via the pacman
  shim), `yay_layout` (realistic tree, symlink escapes, large caches).
  `changes_since_bash` covers the deliberate differences from bash 0.4.1.
- `differential/` – `run.sh` rebuilds bash 0.4.1 from git, `compare.sh` runs
  in the sandbox.

## Gotchas

- The `N candidates` / `N files removed` summary counts packages, signatures
  and build files alike, and a whole directory as one. `list_candidates` prints
  them one per line.
- Writability tests are skipped for root (`skip_if_root`); the docker image
  runs as user `tester` for this reason.
