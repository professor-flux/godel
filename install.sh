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
#
# It installs as you, into a folder of yours, and checks the download against
# the release's SHA256SUMS before anything is installed. It runs godel only
# for a step you said yes to, or GODEL_SETUP=all chose, and always the godel
# it just installed. Nothing runs until the last line, so a download cut short
# does nothing.

set -eu

from_source="cargo install --locked --git https://github.com/professor-flux/godel godel"

# The release this copy came with: a release's own install.sh has its version
# here, stamped by scripts/stamp-install.sh; the repository's is empty.
release=

# The agents godel install takes, each run by the program of its name.
agents="claude pi opencode codex"

fail() {
	echo "error: $*" >&2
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

# Downloads $1 to $2; GitHub's own releases over HTTPS only.
fetch() {
	if [ -n "${GODEL_DOWNLOAD_URL:-}" ]; then
		curl -fsSL "$1" -o "$2"
	else
		curl --proto '=https' --tlsv1.2 -fsSL "$1" -o "$2"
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

# Asks $1 at the terminal until it is answered; true for yes, the default.
yes_to() {
	while :; do
		printf '%s [Y/n] ' "$1"
		answer=
		read -r answer </dev/tty || {
			echo
			return 1
		}
		case "$answer" in
		'' | [Yy] | [Yy][Ee][Ss]) return 0 ;;
		[Nn] | [Nn][Oo]) return 1 ;;
		esac
	done
}

# $1 quoted for a shell, so a path with spaces or quotes pastes whole.
quoted() {
	printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"
}

# Adds godel $1, with the comment $2, to what is left to run.
leave() {
	left="$left$(printf '\n  %-22s # %s' "godel $1" "$2")"
}

# One step of the setup, godel $1: asked as $2 when $setup is ask, then run
# with the godel just installed; $3 says what it is, should it be left.
step() {
	if [ "$setup" = ask ] && ! yes_to "$2"; then
		leave "$1" "$3"
		return 0
	fi
	# shellcheck disable=SC2086 # the words are the script's own, split on purpose
	if "$godel" $1 </dev/null; then
		done_steps="$done_steps$(printf '\n  godel %s' "$1")"
	else
		echo "error: godel $1 failed; run it again: $(quoted "$godel") $1" >&2
		failed=1
		leave "$1" "failed; see above"
	fi
}

# Sets godel up as $setup says, with the godel at $1; false if a step chosen
# failed.
set_up() {
	godel="$1"
	done_steps=
	left=
	failed=
	echo
	step install "Start the godel daemon as your user service (godel install)?" \
		"the daemon, as your user service"
	absent=
	for agent in $agents; do
		if command -v "$agent" >/dev/null 2>&1; then
			step "install $agent" "Hook up $agent (godel install $agent)?" \
				"hook up $agent"
		else
			absent="$absent${absent:+, }$agent"
		fi
	done
	if [ -n "$absent" ]; then
		echo "skipped $absent: not found on your PATH; once one is installed, run godel install <agent>"
	fi
	if [ -n "$done_steps" ]; then
		echo
		echo "done:$done_steps"
	fi
	echo
	echo "next:$left"
	echo "  godel                  # open the view"
	[ -z "$failed" ]
}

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

	fetch "$from/SHA256SUMS" "$work/SHA256SUMS" ||
		fail "could not download the $which's SHA256SUMS from $from$missing"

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

	echo "installing godel $version for $platform"
	fetch "$from/$archive" "$work/$archive" ||
		fail "could not download $from/$archive"
	got="$(sha256 "$work/$archive")"
	[ "$got" = "$want" ] ||
		fail "checksum mismatch for $archive: expected $want, got $got; nothing was installed"

	mkdir "$work/unpacked"
	tar -xzf "$work/$archive" -C "$work/unpacked" godel ||
		fail "$archive holds no godel"

	# The folder as PATH would name it, without ./, ../ or a trailing /;
	# symlinks are kept, as PATH's entries keep them.
	at="$(mkdir -p "$dir" && cd "$dir" && pwd)" ||
		fail "could not install godel into $dir; set GODEL_INSTALL_DIR to a folder of yours"
	dir="$at"
	new="$dir/.godel.new.$$"
	# Moved in whole, so a godel that is running keeps its own file.
	{ cp "$work/unpacked/godel" "$new" && chmod 755 "$new" && mv -f "$new" "$dir/godel"; } ||
		fail "could not install godel into $dir; set GODEL_INSTALL_DIR to a folder of yours"
	echo "installed $dir/godel"

	if ! on_path "$dir"; then
		echo
		echo "$dir is not on your PATH; add it in your shell's profile:"
		echo "  export PATH=\"$dir:\$PATH\""
	fi

	# An older godel earlier on PATH, as cargo install's, would run instead.
	found="$(command -v godel 2>/dev/null || true)"
	found_dir="${found%/*}"
	found_dir="${found_dir%/}"
	if [ -n "$found" ] && [ "$found_dir" != "$dir" ]; then
		echo
		echo "warning: godel on your PATH is $found, not $dir/godel, which was just installed."
		echo "Put $dir before $found_dir on your PATH, or remove the old one (cargo uninstall godel)."
	fi

	if [ "$setup" = ask ] && ! at_terminal; then
		setup=none
	fi
	if [ "$setup" = none ]; then
		cat <<'EOF'

next:
  godel install          # the daemon, as your user service
  godel install claude   # and/or: codex, opencode, pi
  godel
EOF
		return 0
	fi
	set_up "$dir/godel" || exit 1
}

main "$@"
