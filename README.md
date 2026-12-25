# yaycache

Flexible yay cache cleaning similar to paccache.

## Usage

Usage is essentially the same as with [paccache](https://man.archlinux.org/man/paccache.8).

See `man yaycache` for more information, or view the docs [here](https://yaycache.aokellermann.dev).

### Pacman Hook

You can use `yaycache-hook` package (similar to `paccache-hook`) to automatically run `yaycache` with
configurable arguments after your `pacman` transactions.

```sh
yay -S yaycache-hook
```

The configuration is stored in `/etc/yaycache-hook.conf`.

### Systemd service

An optional systemd service is included that will run weekly:

```sh
systemctl --user enable --now yaycache.timer
```

The service runs `yaycache -r $YAYCACHE_ARGS`. Put extra options in
`/etc/yaycache.conf`, or in `~/.config/yaycache.conf` which takes precedence:

```sh
YAYCACHE_ARGS="-k1 --remove-build-files --min-mtime '30 days ago'"
```

## Installing

An AUR package is available:

```sh
yay -S yaycache
```

## Building

You need Rust 1.88 or later, plus `asciidoc` for the man page:

```sh
make PREFIX=/usr
make PREFIX=/usr DESTDIR="$pkgdir" install
```

At run time yaycache uses `git` (for `--remove-build-files`), `pacman` (for `-u`), GNU coreutils and
findutils, and `sudo` if a cache directory is not writable.

## Testing

```sh
git submodule update --init   # once: bats-core
make lint
make check
```

yaycache deletes files, so `make check`, and even `cargo test` and `cargo run`, run everything inside a
[bubblewrap](https://github.com/containers/bubblewrap) sandbox: throwaway `HOME` and `/tmp`, no
network, shim `sudo`/`pacman`, read-only source tree. The tests cannot reach your real `~/.cache/yay`
or escalate privileges. `make check-docker` runs the same tests, plus an installation, in a disposable
Arch Linux container. See [tests/README.md](tests/README.md).
