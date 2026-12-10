#!/usr/bin/env bash
# Build MacState, copy it to /Applications and (re)start it.
set -euo pipefail
cd "$(dirname "$0")/.."
./scripts/bundle.sh
pkill -x macstate 2>/dev/null || true
rm -rf /Applications/MacState.app
cp -R target/MacState.app /Applications/
open /Applications/MacState.app
echo "Installed /Applications/MacState.app"
