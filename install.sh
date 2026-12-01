#!/bin/sh
# Installs godel's prebuilt binary for this machine, from its GitHub releases.
#
#   curl -fsSL https://raw.githubusercontent.com/professor-flux/godel/main/install.sh | sh
#
# GODEL_VERSION       a release, as 0.1.0 or v0.1.0; the latest when unset
# GODEL_INSTALL_DIR   where godel goes; ~/.local/bin when unset
# GODEL_DOWNLOAD_URL  the releases' base URL, holding latest/download/ and
#                     download/v<version>/; GitHub's when unset
#
# It installs as you, into a folder of yours, and checks the download against
# the release's SHA256SUMS before anything is installed.

set -eu

base="${GODEL_DOWNLOAD_URL:-https://github.com/professor-flux/godel/releases}"
dir="${GODEL_INSTALL_DIR:-${HOME:?HOME is not set}/.local/bin}"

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

command -v curl >/dev/null 2>&1 || fail "curl is needed to download godel"

platform="$(target)"
if [ -z "$platform" ]; then
	fail "no godel release for $(uname -s) $(uname -m); godel runs on macOS and Linux, on arm64 and x86_64. Build it from source instead: cargo install --locked --git https://github.com/professor-flux/godel godel"
fi

if [ -n "${GODEL_VERSION:-}" ]; then
	from="$base/download/v${GODEL_VERSION#v}"
	which="release v${GODEL_VERSION#v}"
else
	from="$base/latest/download"
	which="latest release"
fi

work="$(mktemp -d)"
new="$dir/.godel.new.$$"
trap 'rm -rf "$work" "$new"' EXIT
trap 'exit 1' HUP INT TERM

curl -fsSL "$from/SHA256SUMS" -o "$work/SHA256SUMS" ||
	fail "could not download the $which's SHA256SUMS from $from"

# The line naming this platform's archive gives both its name and its sum.
line="$(grep -E "^[0-9a-f]{64} [ *]godel-[^ ]+-$platform\.tar\.gz\$" "$work/SHA256SUMS" | head -n 1 || true)"
[ -n "$line" ] || fail "the $which has no archive for $platform in its SHA256SUMS"
want="${line%% *}"
archive="${line##*[ *]}"
version="${archive#godel-}"
version="${version%-"$platform".tar.gz}"

echo "installing godel $version for $platform"
curl -fsSL "$from/$archive" -o "$work/$archive" ||
	fail "could not download $from/$archive"
got="$(sha256 "$work/$archive")"
[ "$got" = "$want" ] ||
	fail "checksum mismatch for $archive: expected $want, got $got; nothing was installed"

mkdir "$work/unpacked"
tar -xzf "$work/$archive" -C "$work/unpacked" godel ||
	fail "$archive holds no godel"

# Moved in whole, so a godel that is running keeps its own file.
{ mkdir -p "$dir" && cp "$work/unpacked/godel" "$new" && chmod 755 "$new" && mv -f "$new" "$dir/godel"; } ||
	fail "could not install godel into $dir; set GODEL_INSTALL_DIR to a folder of yours"
echo "installed $dir/godel"

case ":${PATH:-}:" in
*":$dir:"*) ;;
*)
	echo
	echo "$dir is not on your PATH; add it in your shell's profile:"
	echo "  export PATH=\"$dir:\$PATH\""
	;;
esac

cat <<'EOF'

next:
  godel install          # the daemon, as your user service
  godel install claude   # and/or: codex, opencode, pi
  godel
EOF
