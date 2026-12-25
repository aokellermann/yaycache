#!/bin/bash
# Compares yaycache with its last bash version, 0.4.1, on random caches.
#
# Usage: tests/differential/run.sh [cases] [seed]
#
# The bash version is taken from git and needs libmakepkg and pacsort. Both
# versions only ever run inside tests/sandbox.sh.
set -euo pipefail

top=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
reference=$top/target/reference/yaycache
mkdir -p "${reference%/*}"

show() { git -C "$top" show "v0.4.1:$1"; }
# What the bash version's build did: include the library, fill in the paths.
{
	show src/yaycache.sh.in | sed '/^m4_include/,$d'
	show lib/size_to_human.sh | sed 1d
	show src/yaycache.sh.in | sed '1,/^m4_include/d'
} | sed -e 's|@PACKAGE_VERSION@|0.4.1|g' \
	-e "s|@libmakepkgdir@|$(pkg-config --variable=libmakepkgdir libmakepkg)|g" \
	-e 's|@SIZECMD@|stat -c %s|g' >"$reference"
chmod +x "$reference"

exec "$top/tests/sandbox.sh" -- bash "$top/tests/differential/compare.sh" \
	"$reference" "${1:-300}" "${2:-$RANDOM}"
