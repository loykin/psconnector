#!/bin/sh
# Writes a release tag's version into Cargo.toml and Cargo.lock, so a build with --locked carries it. The
# release workflow runs it; nothing has to be committed before tagging.
#
#   scripts/set-version.sh v0.2.0        # 0.2.0
#   scripts/set-version.sh v0.2.0-rc.1   # 0.2.0: the suffix only makes the release a pre-release
set -eu
cd "$(dirname "$0")/.."
tag=${1:?usage: set-version.sh vMAJOR.MINOR.PATCH[-suffix]}
version=$(printf '%s\n' "$tag" | sed -nE 's/^v((0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*))(-[0-9A-Za-z.-]+)?$/\1/p')
if [ -z "$version" ]; then
    echo "the tag must be vMAJOR.MINOR.PATCH with an optional suffix (v0.1.0, v0.1.0-rc.1): $tag" >&2
    exit 1
fi
export version
perl -0pi -e 's/(\[workspace\.package\]\r?\nversion = ")[^"]*/$1$ENV{version}/ or die "no workspace version in Cargo.toml\n"' Cargo.toml
# this workspace's own packages: the ones without a source
perl -0pi -e 's/(\nname = "psconnector[a-z-]*"\r?\nversion = ")[^"]*(?="\r?\n(?!source))/$1$ENV{version}/g or die "no workspace packages in Cargo.lock\n"' Cargo.lock
echo "version $version"
