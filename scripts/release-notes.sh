#!/bin/sh
# Prints the notes of the release tagged $1, run in godel's repository: the
# subjects of the commits since the release before it. A release's, as
# v0.2.0, run from the last release, past any candidates; a candidate's, as
# v0.2.0-rc.2, from the last tag of either kind. With none before, the first
# release's notes say so, with the install line.
set -eu

[ "$#" -eq 1 ] || {
	echo "usage: $0 <tag>" >&2
	exit 64
}
tag="$1"
case "$tag" in
*-*) previous="$(git describe --tags --abbrev=0 --match 'v*' "$tag^" 2>/dev/null)" || previous= ;;
*) previous="$(git describe --tags --abbrev=0 --match 'v*' --exclude 'v*-*' "$tag^" 2>/dev/null)" || previous= ;;
esac
if [ -n "$previous" ]; then
	git log --format='- %s' "$previous..$tag"
else
	echo "First release."
	echo
	echo '```sh'
	echo 'curl -fsSL https://github.com/professor-flux/godel/releases/latest/download/install.sh | sh'
	echo '```'
fi
