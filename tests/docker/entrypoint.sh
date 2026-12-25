#!/bin/bash
# Runs inside the container (see Dockerfile): lint, the suites against the
# build tree, then the BATS suite against an installed copy.
set -euo pipefail
cd /src

step() { printf '\n\033[1m==> %s\033[0m\n' "$*"; }
make() { command make -k -O -j"$(nproc)" PREFIX=/usr CARGOFLAGS=--frozen "$@"; }

step "make lint"
make lint

step "make check (build tree)"
make check

step "make install DESTDIR=/tmp/stage"
stage=/tmp/stage
make install DESTDIR=$stage
test -x $stage/usr/bin/yaycache
test -f $stage/etc/yaycache.conf
test -f $stage/usr/lib/systemd/user/yaycache.timer
test -f $stage/usr/share/man/man8/yaycache.8
test -f $stage/usr/share/zsh/site-functions/_yaycache
grep -qxF 'ExecStart=/usr/bin/yaycache -r $YAYCACHE_ARGS' $stage/usr/lib/systemd/user/yaycache.service
grep -qxF 'EnvironmentFile=-/etc/yaycache.conf' $stage/usr/lib/systemd/user/yaycache.service

step "make check (installed copy)"
YAYCACHE=$stage/usr/bin/yaycache make check

step "all container checks passed"
