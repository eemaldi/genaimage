#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

if ! commit=$(git rev-parse HEAD 2>/dev/null); then
    echo "compose-up.sh must run inside a git checkout: the build records the commit from it." >&2
    echo "Without git metadata, run 'docker compose up -d --build' and the build will report the commit as unknown." >&2
    exit 1
fi

GENAIMAGE_BUILD_COMMIT=$commit \
SOURCE_DATE_EPOCH=$(git show -s --format=%ct HEAD) \
    docker compose up -d --build --wait "$@"
