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
