#!/usr/bin/env bash
# Read-only. No lib.sh (its discovery calls read latest rather than the pinned block).
set -eu
exec node "$(dirname "$0")/payment-state.mjs" "$@"
