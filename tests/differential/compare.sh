#!/bin/bash
# Runs inside the sandbox; see run.sh.
#
# Every case builds a random cache, copies it, and gives both versions the same
# arguments: first a dry run, whose whole output must match, and then a removal
# or a move, after which the trees must match. Caches avoid the deliberate
# differences (signatures, paths that look like .pkg.tar to a regex) and names
# that the bash version mishandles: those with backslashes, and packages without
# a version, which crash pacsort.
set -uo pipefail

[[ ${YAYCACHE_SANDBOX:-0} == 1 ]] || { echo "run this through run.sh" >&2; exit 2; }
reference=$1 cases=$2 seed=$3
RANDOM=$seed
work=/tmp/work
names=(foo foo-bin foo-bin-git lib32-x 'a b' '%s%n' $'new\nline' '[x]')
versions=(1 1.0 1.0rc1 1.0.1 1.9 1.10 2 10 1:0.5 20240101.r5.gabc 1.0_beta 1.0+2)
export SUDO_SHIM_LOG=/dev/null

pick() { local -n list=$1; REPLY=${list[RANDOM % ${#list[@]}]}; }
chance() { (( RANDOM % 100 < $1 )); }
# Half a day off from any cutoff, which moves on between the two runs.
age() { chance 50 && touch -h -d "$(( RANDOM % 60 )) days ago 12 hours ago" "$1"; }

fill() { # <file>
	mkdir -p "${1%/*}"
	head -c $(( RANDOM % 5000 )) /dev/zero >"$1"
	age "$1"
}

make_cache() { # <directory>
	local clones=$(( RANDOM % 4 + 1 )) clone dir name i
	for (( clone = 0; clone < clones; clone++ )); do
		pick names; name=$REPLY; dir=$1/$name
		[[ -e $dir ]] && continue
		mkdir -p "$dir"
		if chance 85; then
			git -C "$dir" init -q
			printf 'pkgname=x\n' >"$dir/PKGBUILD"
			case $(( RANDOM % 4 )) in
				0) printf 'pkgbase = x\n\npkgname = %s\n' foo >"$dir/.SRCINFO" ;;
				1) printf 'pkgname = -rf\npkgname = foo-bin\npkgname = foo-docs\n' >"$dir/.SRCINFO" ;;
				2) printf 'pkgname = *\n' >"$dir/.SRCINFO" ;;
			esac
			git -C "$dir" add PKGBUILD
			[[ -f $dir/.SRCINFO ]] && git -C "$dir" add .SRCINFO
			git -C "$dir" commit -qm init --allow-empty
		fi
		for (( i = RANDOM % 9; i > 0; i-- )); do
			pick versions
			local file=$name-$REPLY-$(( RANDOM % 3 + 1 ))
			chance 80 && file+=-x86_64 || file+=-any
			fill "$dir/$file.pkg.tar.zst"
		done
		chance 10 && fill "$dir/.hidden-1-1-any.pkg.tar.zst"
		chance 15 && fill "$dir/src/nested-1-1-any.pkg.tar.zst"
		chance 50 && fill "$dir/src/main.c"
		chance 40 && fill "$dir/src/deep/er/-rf"
		chance 40 && fill "$dir/pkg/$name/usr/bin/x"
		chance 30 && fill "$dir/source.tar.gz"
		chance 20 && mkdir -p "$dir/src/empty/empty"
		chance 20 && ln -s /etc "$dir/src-link"
		chance 20 && [[ -f $dir/source.tar.gz ]] && ln "$dir/source.tar.gz" "$dir/hardlink"
		if chance 30; then
			mkdir -p "$dir/src/upstream"
			git -C "$dir/src/upstream" init -q
			fill "$dir/src/upstream/code.c"
		fi
	done
}

random_arguments() {
	arguments=(-k$(( RANDOM % 5 )))
	chance 50 && arguments+=(--remove-build-files)
	chance 20 && arguments+=(-a any)
	chance 20 && arguments+=(--min-mtime "$(( RANDOM % 59 + 1 )) days ago")
	chance 10 && arguments+=(--min-atime "$(( RANDOM % 59 + 1 )) days ago")
	chance 20 && { pick names; arguments+=(-i "${REPLY%%$'\n'*}"); }
	chance 15 && { pick names; arguments+=(-- "$REPLY"); }
	if chance 40; then
		chance 60 && arguments=(--remove-uninstalled-dirs "${arguments[@]}")
		arguments=(-u "${arguments[@]}")
	fi
	return 0
}

run_both() { # <arguments...>: sets out_*, status_*
	local which program
	for which in bash rust; do
		[[ $which == bash ]] && program=$reference || program=$YAYCACHE
		# both see the cache at the same path, so their output is comparable
		mv "$work/$which" "$work/home"
		HOME=$work/home PACMAN_SHIM_INSTALLED=$installed \
			"$program" "$@" >"$work/out.$which" 2>"$work/err.$which"
		echo "status $?" >>"$work/out.$which"
		# bash counted cache directories; check our own count separately
		number=$(grep -aoP '^==> finished[^:]*: \K[0-9]+' "$work/out.$which" | tail -1)
		sed -i -E 's/^(==> finished[^:]*: )[0-9]+ /\1N /' "$work/out.$which"
		mv "$work/home" "$work/$which"
	done
}

listing() { # <directory>
	(cd "$1" && find . -name .git -prune -o -printf '%y %s %p\0' | grep -zv '^d' | sort -z
	 cd "$1" && find . -type d -printf '%p\0' | sort -z)
}

# In messages, the Rust version escapes the newline in our hostile name.
escaped() { sed -z 's/new\nline/new\\nline/g'; }

fail() {
	{
		echo "case $case (seed $seed): $1"
		printf 'arguments:'; printf ' %q' "${arguments[@]}"; echo
		echo "installed: ${installed//$'\n'/ }"
		diff -a "$work/out.bash" "$work/out.rust"
		diff -a <(listing "$work/bash" | tr '\0' '\n') <(listing "$work/rust" | tr '\0' '\n')
		cat "$work/err.bash"; echo ---; cat "$work/err.rust"
	} >&2
	exit 1
}

candidates=0
for (( case = 1; case <= cases; case++ )); do
	rm -rf "$work"
	mkdir -p "$work/bash"
	make_cache "$work/bash/.cache/yay"
	mkdir "$work/bash/moved"
	cp -a "$work/bash" "$work/rust"
	# copying counts as access
	(cd "$work/rust" && find . ! -type d -exec touch -h -r {} "$work/bash/{}" \;)
	random_arguments
	pick names; installed=$REPLY$'\n'other

	run_both -d -vv -z "${arguments[@]}"
	cmp -s "$work/out.bash" "$work/out.rust" || fail 'the dry runs differ'
	cmp -s <(escaped <"$work/err.bash" | sort) <(sort "$work/err.rust") || fail 'the warnings differ'
	listed=$(tr -cd '\0' <"$work/out.rust" | wc -c)
	(( listed == ${number:-0} )) || fail "$listed candidates listed, ${number:-0} counted"
	candidates=$(( candidates + listed ))
	run_both -d -vvv "${arguments[@]}"
	cmp -s "$work/out.bash" "$work/out.rust" || fail 'the detailed dry runs differ'

	if chance 75; then
		run_both -r "${arguments[@]}"
	else
		# bash also counted the build files that it does not move
		for i in "${!arguments[@]}"; do
			[[ ${arguments[i]} == --remove-build-files ]] && unset 'arguments[i]'
		done
		run_both -m "$work/home/moved" "${arguments[@]}"
	fi
	cmp -s "$work/out.bash" "$work/out.rust" || fail 'the output differs'
	cmp -s <(listing "$work/bash") <(listing "$work/rust") || fail 'the trees differ'
done
echo "$cases cases agree (seed $seed), with $candidates candidates in all"
