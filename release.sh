#!/bin/sh
# Publishes a new version; every installed Commander then offers it. Usage: ./release.sh 0.2.0 "What changed"
# GitHub builds and tests it on Linux and Windows, and only makes the release if everything passes.
set -e
cd "$(dirname "$0")"
[ $# -eq 2 ] || { echo "Usage: ./release.sh VERSION \"What changed\""; exit 1; }
echo "$1" | grep -qE '^[0-9]+\.[0-9]+\.[0-9]+$' || { echo "The version must look like 0.2.0"; exit 1; }
[ "$(git branch --show-current)" = main ] || { echo "Switch to the main branch first."; exit 1; }
sed -i "s/^version = \".*\"/version = \"$1\"/" Cargo.toml
cargo test
git add -A
git commit --allow-empty -m "Commander $1" -m "$2"
git tag "v$1"
git push --atomic origin main "v$1"
echo "Watch it here: https://github.com/GhostfazeRel/commander/actions"
