#!/usr/bin/env bats
# Where yaycache deliberately differs from its last bash version, 0.4.1. The
# handling of signatures, the largest difference, is in signatures.bats.

setup() {
	load ../common.bash
	load_bats_helpers
	require_sandbox

	YAY_CACHE="$HOME/.cache/yay"
	mkdir -p "$YAY_CACHE"
}

@test "changes: build files whose path merely resembles .pkg.tar are removed" {
	# '.pkg.tar*' used to be a regular expression matched against whole paths
	create_aur_pkg_dir "$YAY_CACHE/tailscale" tailscale 1.0
	[ -f "$YAY_CACHE/tailscale/pkg/tailscale/usr/bin/tailscale" ]
	run yaycache -r -k1 --remove-build-files
	[ "$status" -eq 0 ]
	[ ! -e "$YAY_CACHE/tailscale/pkg" ]
	[ "$(count_packages "$YAY_CACHE/tailscale")" -eq 1 ]
}

@test "changes: a failed removal exits 1, after removing what it can" {
	mkdir -p "$YAY_CACHE/foo/foo-1-1-any.pkg.tar.zst/kept"
	create_mock_package "$YAY_CACHE/foo" foo 2 1 any
	run yaycache -r -k0
	[ "$status" -eq 1 ]
	[[ "$output" =~ "Is a directory" ]]
	! [[ "$output" =~ "finished" ]]
	[ -d "$YAY_CACHE/foo/foo-1-1-any.pkg.tar.zst/kept" ]
	! package_exists "$YAY_CACHE/foo" foo 2 1 any
}

@test "changes: an empty cache directory argument does not mean the default" {
	create_aur_pkg_dir "$YAY_CACHE/foo" foo 1.0
	run yaycache -r -k0 -c ''
	[ "$status" -eq 1 ]
	[[ "$output" =~ "does not exist" ]]
	[ "$(count_packages "$YAY_CACHE")" -eq 1 ]
}

@test "changes: a cutoff at the epoch keeps everything newer" {
	create_aur_pkg_dir "$YAY_CACHE/foo" foo 1.0
	run yaycache -r -k0 --min-mtime '@0'
	[ "$status" -eq 0 ]
	[[ "$output" =~ "no candidate packages" ]]
	[ "$(count_packages "$YAY_CACHE")" -eq 1 ]
}

@test "changes: an unwritable directory with nothing to remove does not need sudo" {
	skip_if_root
	create_aur_pkg_dir "$YAY_CACHE/foo" foo 1.0
	mkdir "$YAY_CACHE/other"
	chmod 500 "$YAY_CACHE/other"
	run yaycache -r -k0
	chmod 700 "$YAY_CACHE/other"
	[ "$status" -eq 0 ]
	[ ! -e "$SUDO_SHIM_LOG" ]
	[ "$(count_packages "$YAY_CACHE")" -eq 0 ]
}

@test "changes: names whose versions have no consistent order do not crash the run" {
	mkdir "$YAY_CACHE/evil"
	local i v
	for i in $(seq 60); do
		for v in 1. 1.1 1..a; do : > "$YAY_CACHE/evil/evil-$v-$i-any.pkg.tar.zst"; done
	done
	run yaycache -r -k 10
	[ "$status" -eq 0 ]
	[ "$(count_packages "$YAY_CACHE/evil")" -eq 10 ]
}

@test "changes: a reader that goes away ends the run quietly" {
	create_aur_pkg_dir "$YAY_CACHE/foo" foo 1.0
	{ sleep 0.5; yaycache -d -vv -k0 2>"$HOME/stderr"; } | true
	[ -f "$HOME/stderr" ]
	[ ! -s "$HOME/stderr" ]
}

@test "changes: a failure to write the output is an error" {
	create_aur_pkg_dir "$YAY_CACHE/foo" foo 1.0
	run bash -c 'yaycache -d -vv -k0 2>&1 >/dev/full'
	[ "$status" -eq 1 ]
	[[ "$output" =~ "failed to write" ]]
}

@test "changes: an empty or relative XDG_CACHE_HOME does not mean the current directory" {
	mkdir -p "$HOME/cwd/yay/precious" "$HOME/cwd/x/yay/precious"
	create_aur_pkg_dir "$YAY_CACHE/foo" foo 1.0
	cd "$HOME/cwd"
	local value
	for value in '' x; do
		XDG_CACHE_HOME=$value PACMAN_SHIM_INSTALLED=bar run yaycache -d -vv -u --remove-uninstalled-dirs
		[ "$status" -eq 0 ]
		! [[ "$output" =~ precious ]]
		[[ "$output" =~ "$YAY_CACHE/foo" ]]
	done
}

@test "changes: an unreadable default cache is an error, not an empty cache" {
	skip_if_root
	chmod 000 "$YAY_CACHE"
	run yaycache -r
	chmod 700 "$YAY_CACHE"
	[ "$status" -eq 1 ]
	[[ "$output" =~ "failed to read" ]]
}

@test "changes: a directory whose .SRCINFO cannot be read is kept" {
	create_aur_pkg_dir "$YAY_CACHE/foo" foo 1.0
	mv "$YAY_CACHE/foo/.SRCINFO" "$YAY_CACHE/foo/s"
	ln -s s "$YAY_CACHE/foo/.SRCINFO"
	PACMAN_SHIM_INSTALLED=bar run yaycache -r -u --remove-uninstalled-dirs
	[ "$status" -eq 1 ]
	[[ "$output" =~ "failed to scan" ]]
	[ -d "$YAY_CACHE/foo" ]
}

@test "changes: a failing pacman is not trusted even if it lists something" {
	create_aur_pkg_dir "$YAY_CACHE/foo" foo 1.0
	mkdir "$HOME/bin"
	printf '#!/bin/sh\necho bar\nexit 1\n' > "$HOME/bin/pacman"
	chmod +x "$HOME/bin/pacman"
	PATH="$HOME/bin:$PATH" run yaycache -r -u --remove-uninstalled-dirs
	[ "$status" -eq 1 ]
	[ -d "$YAY_CACHE/foo" ]
}

@test "changes: control characters in names do not reach the terminal through messages" {
	create_aur_pkg_dir "$YAY_CACHE/foo" foo 1.0
	: > "$YAY_CACHE/foo/"$'x\e[2J\nremoved important'
	run yaycache -r -v -k1 --remove-build-files
	[ "$status" -eq 0 ]
	! [[ "$output" =~ $'\e' ]]
	! grep -q '^removed important' <<<"$output"
	[[ "$output" =~ "\\n" ]]
}

@test "changes: a cache directory given twice is cleaned once" {
	create_aur_pkg_dir "$YAY_CACHE/foo" foo 1.0 2.0
	run yaycache -r -k1 -c "$YAY_CACHE/foo" -c "$YAY_CACHE/../yay/foo/"
	[ "$status" -eq 0 ]
	[[ "$output" =~ "1 files removed" ]]
}

@test "changes: very deep trees are pruned and removed" {
	local deep
	create_aur_pkg_dir "$YAY_CACHE/foo" foo 1.0
	deep=$(printf 'd/%.0s' $(seq 1500))
	mkdir -p "$YAY_CACHE/foo/src/$deep"
	: > "$YAY_CACHE/foo/src/${deep}file"
	ulimit -Sn 256
	run yaycache -r -k1 --remove-build-files
	[ "$status" -eq 0 ]
	[ ! -e "$YAY_CACHE/foo/src" ]
	mkdir -p "$YAY_CACHE/foo/src/$deep"
	PACMAN_SHIM_INSTALLED=bar run yaycache -r -u --remove-uninstalled-dirs
	[ "$status" -eq 0 ]
	[ ! -e "$YAY_CACHE/foo" ]
}

@test "changes: an unwritable directory inside a whole directory is removed through sudo" {
	skip_if_root
	create_aur_pkg_dir "$YAY_CACHE/foo" foo 1.0
	chmod 555 "$YAY_CACHE/foo/src"
	PACMAN_SHIM_INSTALLED=bar run yaycache -r -u --remove-uninstalled-dirs
	[ "$status" -eq 1 ]
	[[ "$output" =~ "Failed to escalate" ]]
	[ -f "$YAY_CACHE/foo/PKGBUILD" ]
	chmod 755 "$YAY_CACHE/foo/src"
	chmod 555 "$YAY_CACHE/foo"
	mkdir "$HOME/dest"
	PACMAN_SHIM_INSTALLED=bar run yaycache -m "$HOME/dest" -u --remove-uninstalled-dirs
	chmod 755 "$YAY_CACHE/foo"
	[ "$status" -eq 1 ]
	[[ "$output" =~ "Failed to escalate" ]]
}

@test "changes: an unreadable directory does not cut the reported size short" {
	skip_if_root
	create_aur_pkg_dir "$YAY_CACHE/foo" foo 1.0
	local name
	# Whatever order they are listed in, some come after the unreadable one
	for name in a b c d e f g h; do
		mkdir "$YAY_CACHE/foo/$name"
		truncate -s 1M "$YAY_CACHE/foo/$name/file"
	done
	mkdir "$YAY_CACHE/foo/locked"
	chmod 111 "$YAY_CACHE/foo/locked"
	PACMAN_SHIM_INSTALLED=bar run yaycache -d -u --remove-uninstalled-dirs
	chmod 755 "$YAY_CACHE/foo/locked"
	[ "$status" -eq 0 ]
	[[ "$output" =~ "disk space saved: 8.0" ]]
}

@test "changes: a directory that is writable but unreadable is removed through sudo" {
	skip_if_root
	create_aur_pkg_dir "$YAY_CACHE/foo" foo 1.0
	chmod 300 "$YAY_CACHE/foo/src"
	PACMAN_SHIM_INSTALLED=bar run yaycache -r -u --remove-uninstalled-dirs
	chmod 755 "$YAY_CACHE/foo/src"
	[ "$status" -eq 1 ]
	[[ "$output" =~ "Failed to escalate" ]]
	[ -f "$YAY_CACHE/foo/PKGBUILD" ]
}
