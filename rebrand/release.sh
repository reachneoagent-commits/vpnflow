#!/usr/bin/env bash
# Publish what is on main after an automatic upstream update.
set -euo pipefail
OLD="$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)"
NEW="${OLD%.*}.$(( ${OLD##*.} + 1 ))"
sed -i "0,/^version = \"$OLD\"/ s//version = \"$NEW\"/" Cargo.toml
sed -i "0,/\"version\": \"$OLD\"/ s//\"version\": \"$NEW\"/" apps/desktop/package.json apps/desktop/src-tauri/tauri.conf.json
cargo update --workspace
sed -i "/releases\/download/ s/$OLD/$NEW/g" README.md
git commit -qam "release: v$NEW (upstream update)"
git push origin HEAD:main
GH_TOKEN="${DISPATCH_TOKEN:-$GH_TOKEN}" gh workflow run release-desktop.yml --ref main -f confirm_version="$NEW"
