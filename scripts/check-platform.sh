#!/bin/sh
# Platform checks belong in the platform modules only (docs/architecture/overview.md, rule 1): fails when
# cfg(target_os / unix / windows) or cfg!(...) of them appears anywhere else in the crates' sources.
# Allowed: the platform modules, the library's video::hw, and lines that also mention `test`.
cd "$(dirname "$0")/.." || exit 2
found=$(grep -rnE 'cfg!?\(.*(target_os|unix|windows)' crates/*/src \
    | grep -vE '^crates/[^/]+/src/platform(/|\.rs:)' \
    | grep -vE '^crates/psconnector/src/video/hw(/|\.rs:)' \
    | grep -v 'test')
if [ -n "$found" ]; then
    echo "platform checks outside platform/ (docs/architecture/overview.md, rule 1):"
    echo "$found"
    exit 1
fi
echo "platform checks: only in platform modules"
