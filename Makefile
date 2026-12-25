# Cargo builds the binary; this adds what it cannot: the man page, the systemd
# units and installation. Everything generated goes to target/.

PREFIX ?= /usr/local
BINDIR ?= $(PREFIX)/bin
LIBDIR ?= $(PREFIX)/lib
DATADIR ?= $(PREFIX)/share
MANDIR ?= $(DATADIR)/man
SYSCONFDIR ?= $(if $(filter /usr,$(PREFIX)),/etc,$(PREFIX)/etc)

CARGO ?= cargo
# makepkg users: make CARGOFLAGS=--frozen after `cargo fetch --locked`
CARGOFLAGS ?= --locked
INSTALL ?= install
BATS ?= tests/lib/bats-core/bin/bats

VERSION := $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
BINARY := target/release/yaycache
SERVICE := target/yaycache.service
MANPAGE := target/yaycache.8
HTML := target/yaycache.8.html

ASCIIDOC_OPTS := -f doc/asciidoc.conf \
	-a yaycache_version=$(VERSION) -a revnumber=$(VERSION)

.DELETE_ON_ERROR:
.PHONY: all build doc html check check-docker differential lint install clean

all: build $(SERVICE) doc

# Cargo decides whether anything needs rebuilding.
build:
	$(CARGO) build --release $(CARGOFLAGS) --target-dir target

# Regenerated every time, because the paths come from the command line.
.PHONY: $(SERVICE)
$(SERVICE): systemd/yaycache.service.in
	@mkdir -p $(@D)
	sed -e 's|@bindir@|$(BINDIR)|g' -e 's|@sysconfdir@|$(SYSCONFDIR)|g' $< >$@

doc: $(MANPAGE)
html: $(HTML)

$(MANPAGE): doc/yaycache.8.adoc doc/footer.adoc doc/asciidoc.conf Cargo.toml
	@mkdir -p $(@D)
	a2x --no-xmllint -d manpage -f manpage -D $(@D) \
		--xsltproc-opts='-param man.endnotes.list.enabled 0 -param man.endnotes.are.numbered 0' \
		--asciidoc-opts="$(ASCIIDOC_OPTS)" $<

$(HTML): doc/yaycache.8.adoc doc/footer.adoc doc/asciidoc.conf Cargo.toml
	@mkdir -p $(@D)
	asciidoc $(ASCIIDOC_OPTS) -d manpage -a linkcss -a toc -a icons \
		-a max-width=960px -a stylesheet=asciidoc-override.css -o - $< | \
		sed -e 's/\r$$//' >$@

lint:
	$(CARGO) fmt --check
	$(CARGO) clippy $(CARGOFLAGS) --target-dir target --all-targets -- -D warnings

# Both suites run inside tests/sandbox.sh (cargo is told to use it by
# .cargo/config.toml), each .bats file in a sandbox of its own, so that
# `make -j8 -O check` can run them side by side. Set YAYCACHE to test an
# installed copy.
BATS_FILES := $(wildcard tests/*/*.bats)
.PHONY: check-rust $(BATS_FILES)

check: check-rust $(BATS_FILES)

check-rust:
	$(CARGO) test $(CARGOFLAGS) --target-dir target

$(BATS_FILES): build $(SERVICE)
	tests/sandbox.sh -- $(BATS) $@

check-docker:
	tests/docker/run.sh

# Compares with the last bash version on random caches; needs pacsort.
differential: build
	tests/differential/run.sh

install: all
	$(INSTALL) -Dm755 $(BINARY) $(DESTDIR)$(BINDIR)/yaycache
	$(INSTALL) -Dm644 $(MANPAGE) $(DESTDIR)$(MANDIR)/man8/yaycache.8
	$(INSTALL) -Dm644 $(SERVICE) $(DESTDIR)$(LIBDIR)/systemd/user/yaycache.service
	$(INSTALL) -Dm644 systemd/yaycache.timer $(DESTDIR)$(LIBDIR)/systemd/user/yaycache.timer
	$(INSTALL) -Dm644 yaycache.conf $(DESTDIR)$(SYSCONFDIR)/yaycache.conf
	$(INSTALL) -Dm644 completions/zsh/_yaycache $(DESTDIR)$(DATADIR)/zsh/site-functions/_yaycache

clean:
	$(CARGO) clean --target-dir target
