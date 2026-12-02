#!/bin/sh
# Writes the installer stamped with release $1 (as 0.2.0 or v0.2.0-rc.1) to
# $2: the copy a release serves installs that release, unless GODEL_VERSION
# names another. The stamp is the one line `release=` given its value; if
# that does not take, nothing is written and this fails.
set -eu

[ "$#" -eq 2 ] || {
	echo "usage: $0 <version> <file>" >&2
	exit 64
}
version="${1#v}"
printf '%s\n' "$version" | grep -Eqx '[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?' || {
	echo "error: '$1' is not a release's version" >&2
	exit 1
}
here="$(cd "$(dirname "$0")" && pwd)"
stamped="$2.stamping.$$"
trap 'rm -f "$stamped"' EXIT
sed "s/^release=\$/release=$version/" "$here/../install.sh" >"$stamped"
if [ "$(grep -c "^release=" "$stamped")" != 1 ] || ! grep -qxF "release=$version" "$stamped"; then
	echo "error: the stamp did not take: install.sh needs exactly one line release=" >&2
	exit 1
fi
mv "$stamped" "$2"
