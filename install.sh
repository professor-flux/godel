#!/bin/sh
# Installs godel's prebuilt binary for this machine, from its GitHub releases.
#
#   curl -fsSL https://github.com/professor-flux/godel/releases/latest/download/install.sh | sh
#
# GODEL_VERSION       a release, as 0.1.0 or v0.1.0, or latest; when unset,
#                     the release this copy came with, or the latest for the
#                     repository's own copy. Another release's godel may lack
#                     a setup step this copy offers; such a step fails, and
#                     is reported as failed
# GODEL_INSTALL_DIR   where godel goes; ~/.local/bin when unset
# GODEL_DOWNLOAD_URL  the releases' base URL, holding latest/download/ and
#                     download/v<version>/; GitHub's, over HTTPS only, when
#                     unset; one you set is fetched with any scheme curl takes
# GODEL_SETUP         what to set up once godel is installed: godel install
#                     (the daemon, as your user service), then godel install
#                     <agent> for each agent whose program is on your PATH.
#                     ask: ask about each, one at a time, when you are at a
#                     terminal, and run nothing when you are not; all: run
#                     each without asking; none: run nothing. ask when unset
# NO_COLOR            set, plain words in place of colour and symbols, as
#                     when the output is not a terminal or TERM is dumb
#
# It installs as you, into a folder of yours, and checks the download against
# the release's SHA256SUMS before anything is installed. It runs godel only
# for a step you said yes to, or GODEL_SETUP=all chose, and always the godel
# it just installed. Where another godel is in use, first on your PATH or run
# by your daemon's service, it names it and sets nothing up unless you say yes
# to switching, which defaults to no; GODEL_SETUP=all never switches. Each
# step is named before it starts, and a download gives up on an address that
# does not answer in 10 seconds and tries again. Nothing runs until the last
# line, so a download cut short does nothing.

set -eu

from_source="cargo install --locked --git https://github.com/professor-flux/godel godel"

# The release this copy came with: a release's own install.sh has its version
# here, stamped by scripts/stamp-install.sh; the repository's is empty.
release=

# The agents godel install takes, each run by the program of its name.
agents="claude pi opencode codex"

# Colour and symbols, at a terminal that takes them; else plain words.
fancy=
# The step whose line is shown and not yet ended: what it does.
open=

# Sets fancy where the output is a terminal, NO_COLOR is unset and TERM is
# neither unset nor dumb.
style() {
	if [ -t 1 ] && [ -z "${NO_COLOR:-}" ] && [ -n "${TERM:-}" ] && [ "$TERM" != dumb ]; then
		fancy=1
	fi
}

# $2 in the colour $1, an SGR code, where fancy.
paint() {
	if [ -n "$fancy" ]; then
		printf '\033[%sm%s\033[0m' "$1" "$2"
	else
		printf '%s' "$2"
	fi
}

# $1 with the home folder as ~, where fancy; whole where plain, as a log
# keeps it.
short() {
	if [ -n "$fancy" ] && [ -n "${HOME:-}" ]; then
		case "$1" in
		"$HOME"/*)
			printf '~%s' "${1#"$HOME"}"
			return 0
			;;
		esac
	fi
	printf '%s' "$1"
}

# Names a step before it starts: $1, what it does. Its line stays open
# until ok or failed ends it.
begin() {
	open="$1"
	if [ -n "$fancy" ]; then
		printf '  %s %s…' "$(paint 2 "·")" "$1"
	else
		printf '%s... ' "$1"
	fi
}

# Ends the open step as done: $1 what was done, $2 any detail.
ok() {
	open=
	if [ -n "$fancy" ]; then
		printf '\r\033[K  %s %-21s %s\n' "$(paint 32 "✓")" "$1" "$(paint 2 "${2:-}")"
	elif [ -n "${2:-}" ]; then
		printf 'ok: %s\n' "$2"
	else
		echo ok
	fi
}

# Ends the open step as failed.
failed() {
	if [ -n "$fancy" ]; then
		printf '\r\033[K  %s %s\n' "$(paint 31 "✗")" "$open"
	else
		echo failed
	fi
	open=
}

# A line of its own: $1 the text.
say() {
	if [ -n "$fancy" ]; then
		printf '  %s\n' "$1"
	else
		printf '%s\n' "$1"
	fi
}

# A note, $1: what was passed over or kept.
note() {
	if [ -n "$fancy" ]; then
		printf '  %s %s\n' "$(paint 2 "·")" "$1"
	else
		printf '%s\n' "$1"
	fi
}

# A warning, $1.
warn() {
	if [ -n "$fancy" ]; then
		printf '  %s %s\n' "$(paint 33 "!")" "$1"
	else
		printf 'warning: %s\n' "$1"
	fi
}

# A heading, $1, after a blank line.
heading() {
	echo
	if [ -n "$fancy" ]; then
		printf '  %s\n' "$(paint 1 "$1")"
	else
		printf '%s\n' "$1"
	fi
}

# An error, $1, on stderr.
error() {
	printf '%s: %s\n' "$(paint 31 error)" "$1" >&2
}

fail() {
	[ -z "$open" ] || failed
	error "$*"
	exit 1
}

# The release target for this machine, or nothing.
target() {
	os="$(uname -s)"
	arch="$(uname -m)"
	case "$arch" in
	arm64 | aarch64) arch=aarch64 ;;
	x86_64 | amd64) arch=x86_64 ;;
	*) return 0 ;;
	esac
	case "$os" in
	Darwin)
		# An Intel shell under Rosetta still runs on Apple silicon.
		if [ "$arch" = x86_64 ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || true)" = 1 ]; then
			arch=aarch64
		fi
		echo "$arch-apple-darwin"
		;;
	Linux) echo "$arch-unknown-linux-gnu" ;;
	esac
}

# Refuses a Linux the glibc builds cannot run on: a glibc older than theirs,
# musl, or a 32-bit userland on a 64-bit kernel.
linux_runs_gnu() {
	if glibc="$(getconf GNU_LIBC_VERSION 2>/dev/null)"; then
		version="${glibc#glibc }"
		major="${version%%.*}"
		minor="${version#"$major".}"
		minor="${minor%%[!0-9]*}"
		case "$major$minor" in
		'' | *[!0-9]*) ;;
		*)
			if [ "$major" -lt 2 ] || { [ "$major" -eq 2 ] && [ "$minor" -lt 35 ]; }; then
				fail "this Linux has glibc $version, and godel's Linux releases need glibc 2.35 or newer. Build it from source instead: $from_source"
			fi
			;;
		esac
	else
		# Not glibc. musl's ldd names it; without ldd, its loader does.
		musl=
		if (ldd --version 2>&1 || true) | grep -qi musl; then
			musl=1
		fi
		for loader in "${GODEL_LIB_DIR:-/lib}"/ld-musl-*; do
			[ -e "$loader" ] && musl=1
		done
		[ -z "$musl" ] ||
			fail "this Linux uses musl, and godel's Linux releases need glibc. Build it from source instead: $from_source"
	fi
	[ "$(getconf LONG_BIT 2>/dev/null || echo 64)" != 32 ] ||
		fail "this Linux has a 32-bit userland, and godel's releases are 64-bit. Build it from source instead: $from_source"
}

# The SHA-256 of a file, in hex.
sha256() {
	if command -v sha256sum >/dev/null 2>&1; then
		sha256sum "$1" | cut -d ' ' -f 1
	elif command -v shasum >/dev/null 2>&1; then
		shasum -a 256 "$1" | cut -d ' ' -f 1
	else
		fail "neither sha256sum nor shasum is installed, so the download cannot be checked"
	fi
}

# Downloads $1 to $2, giving up on an address that does not answer within
# 10 seconds for the next, and trying again on a refused or dropped
# connection; GitHub's own releases over HTTPS only. Silent but for errors,
# or with curl's progress bar where $3 is set.
fetch() {
	shown=-sS
	[ -z "${3:-}" ] || shown=-#
	if [ -n "${GODEL_DOWNLOAD_URL:-}" ]; then
		curl --connect-timeout 10 --retry 3 --retry-delay 1 --retry-connrefused \
			-fL "$shown" "$1" -o "$2"
	else
		curl --proto '=https' --tlsv1.2 --connect-timeout 10 --retry 3 --retry-delay 1 \
			--retry-connrefused -fL "$shown" "$1" -o "$2"
	fi
}

# Downloads $1 to $2 as the open step, or fails it saying $3, after curl's
# own words.
download() {
	fetch "$1" "$2" 2>"$work/curl" && return 0
	failed
	cat "$work/curl" >&2
	fail "$3"
}

# The size of the file $1, in KB or MB.
size() {
	bytes="$(wc -c <"$1")"
	if [ "$bytes" -lt 1048576 ]; then
		printf '%s KB' $(((bytes + 1023) / 1024))
	else
		tenths=$((bytes * 10 / 1048576))
		printf '%s.%s MB' $((tenths / 10)) $((tenths % 10))
	fi
}

# Whether the folder $1 is, literally, one of PATH's.
on_path() {
	rest="${PATH:-}:"
	while [ -n "$rest" ]; do
		entry="${rest%%:*}"
		rest="${rest#*:}"
		[ "$entry" = / ] || entry="${entry%/}"
		[ "$entry" = "$1" ] && return 0
	done
	return 1
}

# Whether a person is at a terminal: what this prints is shown on one, and
# answers can be read from it, though the script itself came down a pipe.
at_terminal() {
	[ -t 1 ] && (: </dev/tty) 2>/dev/null
}

# Asks $1 at the terminal until it is answered, $2 the answer Enter gives,
# y or n; true for yes. An end of input is a no.
asks() {
	if [ "$2" = y ]; then
		choices='[Y/n]'
	else
		choices='[y/N]'
	fi
	while :; do
		if [ -n "$fancy" ]; then
			printf '  %s %s %s ' "$(paint 36 "?")" "$1" "$(paint 2 "$choices")"
		else
			printf '%s %s ' "$1" "$choices"
		fi
		answer=
		read -r answer </dev/tty || {
			echo
			return 1
		}
		case "$answer" in
		'') [ "$2" = y ] && return 0 || return 1 ;;
		[Yy] | [Yy][Ee][Ss]) return 0 ;;
		[Nn] | [Nn][Oo]) return 1 ;;
		esac
	done
}

# $1 quoted for a shell, so a path with spaces or quotes pastes whole.
quoted() {
	printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"
}

# The godel the user's daemon service runs, as the service file godel
# install wrote names it; nothing where there is none.
served() {
	[ -n "${HOME:-}" ] || return 0
	case "$platform" in
	*-apple-darwin)
		file="$HOME/Library/LaunchAgents/godel.plist"
		[ -f "$file" ] || return 0
		sed -n '/<key>ProgramArguments<\/key>/,/<\/array>/s/.*<string>\(.*\)<\/string>.*/\1/p' "$file" |
			head -n 1 | sed 's/&lt;/</g; s/&gt;/>/g; s/&amp;/\&/g'
		;;
	*)
		file="$HOME/.config/systemd/user/godel.service"
		[ -f "$file" ] || return 0
		sed -n 's/^ExecStart="\(.*\)" daemon$/\1/p' "$file" |
			head -n 1 | sed 's/\\"/"/g; s/\\\\/\\/g; s/%%/%/g'
		;;
	esac
}

# What the godel at $1 says it is, or "a godel" where it does not say.
version_of() {
	said="$("$1" --version </dev/null 2>/dev/null | head -n 1 || true)"
	case "$said" in
	"godel "*) printf '%s' "$said" ;;
	*) printf 'a godel' ;;
	esac
}

# Adds godel $1, with the comment $2, to what is left to run.
leave() {
	left="$left$(printf '\n  %-22s # %s' "godel $1" "$2")"
}

# One step of the setup, godel $1: asked as $2 when $setup is ask, then run
# with the godel just installed, named as $3 while it runs and $4 once
# done; $5 says what it is, should it be left. godel's own words follow its
# line.
step() {
	if [ "$setup" = ask ] && ! asks "$2" y; then
		leave "$1" "$5"
		return 0
	fi
	begin "$3"
	# shellcheck disable=SC2086 # the words are the script's own, split on purpose
	if "$godel" $1 </dev/null >"$work/step" 2>&1; then
		ok "$4"
		while IFS= read -r said || [ -n "$said" ]; do
			say "  $(paint 2 "$said")"
		done <"$work/step"
	else
		failed
		sed 's/^/    /' "$work/step" >&2
		error "godel $1 failed; run it again: $(quoted "$godel") $1"
		broke=1
		leave "$1" "failed; see above"
	fi
}

# Sets godel up as $setup says, with the godel at $1; false if a step chosen
# failed.
set_up() {
	godel="$1"
	left=
	broke=
	heading "set up"
	step install "Start the godel daemon as your user service?" \
		"starting the daemon" "daemon running" "the daemon, as your user service"
	absent=
	for agent in $agents; do
		if command -v "$agent" >/dev/null 2>&1; then
			step "install $agent" "Hook up $agent?" "hooking up $agent" "$agent hooked up" \
				"hook up $agent"
		else
			absent="$absent${absent:+, }$agent"
		fi
	done
	if [ -n "$absent" ]; then
		note "skipped $absent: not found on your PATH; once one is installed, run godel install <agent>"
	fi
	echo
	if [ -n "$fancy" ]; then
		if [ -n "$left" ]; then
			say "left for later:"
			printf '%s\n' "$left" | sed '1d; s/^/  /'
		fi
		say "done $(paint 2 "·") run: $(paint 1 godel)"
	else
		echo "next:$left"
		echo "  godel                  # open the view"
	fi
	[ -z "$broke" ]
}

# The steps to set godel up, for one who runs them later.
later() {
	if [ -n "$fancy" ]; then
		heading "to set it up"
		printf '%s\n' "$NEXT" | sed '1,2d; s/^/  /'
	else
		printf '%s\n' "$NEXT"
	fi
}

NEXT='
next:
  godel install          # the daemon, as your user service
  godel install claude   # and/or: codex, opencode, pi
  godel'

main() {
	setup="${GODEL_SETUP:-ask}"
	case "$setup" in
	ask | all | none) ;;
	*) fail "GODEL_SETUP is '$setup'; it takes ask, all or none" ;;
	esac

	base="${GODEL_DOWNLOAD_URL:-https://github.com/professor-flux/godel/releases}"
	dir="${GODEL_INSTALL_DIR:-${HOME:?HOME is not set}/.local/bin}"
	case "$dir" in
	/*) ;;
	*) dir="$(pwd)/$dir" ;;
	esac

	command -v curl >/dev/null 2>&1 || fail "curl is needed to download godel"

	platform="$(target)"
	if [ -z "$platform" ]; then
		fail "no godel release for $(uname -s) $(uname -m); godel runs on macOS and Linux, on arm64 and x86_64. Build it from source instead: $from_source"
	fi
	case "$platform" in
	*-linux-gnu) linux_runs_gnu ;;
	esac

	asked="${GODEL_VERSION:-$release}"
	if [ -n "$asked" ] && [ "$asked" != latest ]; then
		from="$base/download/v${asked#v}"
		which="release v${asked#v}"
		missing=""
	else
		from="$base/latest/download"
		which="latest release"
		missing="; if no release is published yet, build it from source: $from_source"
	fi

	work="$(mktemp -d)"
	new=
	trap 'rm -rf "$work" "$new"' EXIT
	trap 'exit 1' HUP INT TERM

	style
	if [ -n "$fancy" ]; then
		printf '\n  %s\n\n' "$(paint 1 'godel installer')"
	else
		echo "godel installer"
	fi

	begin "finding the release"
	download "$from/SHA256SUMS" "$work/SHA256SUMS" \
		"could not download the $which's SHA256SUMS from $from$missing"

	# The line naming this platform's archive gives both its name and its sum.
	line="$(grep -E "^[0-9a-f]{64} [ *].*-$platform\.tar\.gz\$" "$work/SHA256SUMS" | head -n 1 || true)"
	[ -n "$line" ] || fail "the $which has no archive for $platform in its SHA256SUMS"
	want="${line%%[ ]*}"
	archive="${line#"$want" }"
	archive="${archive#[ *]}"
	# The name is a file in this folder, never a path.
	printf '%s\n' "$archive" | grep -Eq "^godel-[0-9A-Za-z.+-]+-$platform\.tar\.gz\$" ||
		fail "refusing the archive name $archive in the $which's SHA256SUMS"
	version="${archive#godel-}"
	version="${version%-"$platform".tar.gz}"
	if [ -n "$fancy" ]; then
		ok "found the release" "godel $version · $platform"
	else
		ok "found the release" "godel $version, $platform"
	fi

	if [ -n "$fancy" ] && [ -t 2 ]; then
		# curl's progress bar takes the line below the step's, and both
		# give way to the step's end.
		printf '  %s downloading %s…\n' "$(paint 2 "·")" "$archive"
		open="downloading $archive"
		fetch "$from/$archive" "$work/$archive" bar ||
			fail "could not download $from/$archive"
		printf '\033[2A\r\033[J'
	else
		begin "downloading $archive"
		download "$from/$archive" "$work/$archive" "could not download $from/$archive"
	fi
	ok "downloaded" "$(size "$work/$archive")"

	begin "checking the checksum"
	got="$(sha256 "$work/$archive")"
	[ "$got" = "$want" ] ||
		fail "checksum mismatch for $archive: expected $want, got $got; nothing was installed"
	ok "checksum matches"

	begin "installing"
	mkdir "$work/unpacked"
	tar -xzf "$work/$archive" -C "$work/unpacked" godel 2>"$work/tar" || {
		failed
		cat "$work/tar" >&2
		fail "$archive holds no godel"
	}

	# The folder as PATH would name it, without ./, ../ or a trailing /;
	# symlinks are kept, as PATH's entries keep them.
	at="$(mkdir -p "$dir" && cd "$dir" && pwd)" ||
		fail "could not install godel into $dir; set GODEL_INSTALL_DIR to a folder of yours"
	dir="$at"
	new="$dir/.godel.new.$$"
	# Moved in whole, so a godel that is running keeps its own file.
	{ cp "$work/unpacked/godel" "$new" && chmod 755 "$new" && mv -f "$new" "$dir/godel"; } ||
		fail "could not install godel into $dir; set GODEL_INSTALL_DIR to a folder of yours"
	ok "installed" "$(short "$dir/godel")"

	if ! on_path "$dir"; then
		echo
		warn "$dir is not on your PATH; add it in your shell's profile:"
		say "  export PATH=\"$dir:\$PATH\""
	fi

	# Another godel in use: one earlier on PATH, as cargo install's, runs
	# in place of this one, and the daemon's service may run another.
	first="$(command -v godel 2>/dev/null || true)"
	first_dir="${first%/*}"
	first_dir="${first_dir%/}"
	[ "$first_dir" != "$dir" ] || first=
	daemon="$(served)"
	if [ "$daemon" = "$dir/godel" ] || [ ! -x "$daemon" ]; then
		daemon=
	fi

	if [ "$setup" = ask ] && ! at_terminal; then
		setup=none
	fi
	if [ -z "$first$daemon" ]; then
		if [ "$setup" = none ]; then
			later
			return 0
		fi
		set_up "$dir/godel" || exit 1
		return 0
	fi

	echo
	if [ -n "$first" ] && [ "$first" = "$daemon" ]; then
		warn "$(version_of "$first") is already installed at $(short "$first"), comes first on your PATH, and runs your daemon"
	else
		[ -z "$first" ] ||
			warn "$(version_of "$first") is already installed at $(short "$first") and comes first on your PATH"
		[ -z "$daemon" ] ||
			warn "$(version_of "$daemon") is already installed at $(short "$daemon") and runs your daemon"
	fi
	fix=
	if [ -n "$first" ]; then
		uninstall=
		case "$first_dir" in
		*/.cargo/bin) uninstall=" (cargo uninstall godel)" ;;
		esac
		fix="put $(short "$dir") before $(short "$first_dir") on your PATH, or remove the old one$uninstall: until then, godel runs the old one"
		say "$fix"
	fi

	if [ "$setup" = ask ] && asks "Switch your daemon and agents to the new godel?" n; then
		set_up "$dir/godel" || broke=1
		[ -z "$fix" ] || {
			echo
			warn "$fix"
		}
		[ -z "$broke" ] || exit 1
		return 0
	fi
	echo
	if [ "$setup" = all ]; then
		note "GODEL_SETUP=all sets godel up only where no other godel is in use, so nothing was set up."
	else
		note "kept: your daemon and agents stay on the godel they use; nothing was set up."
	fi
	heading "to switch to the new godel later"
	say "  $(quoted "$dir/godel") install           # your daemon"
	say "  $(quoted "$dir/godel") install <agent>   # each agent: claude, pi, opencode, codex"
}

main "$@"
