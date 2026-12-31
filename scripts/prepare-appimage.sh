#!/usr/bin/env bash
# Tauri 2.11.2 creates .DirIcon with the absolute path to the build tree.
# Fix it in the AppDir after GTK deploys, before packing and updater signing.
set -euo pipefail
cache=${XDG_CACHE_HOME:?Set a job-specific cache directory}/tauri
mkdir -p "$cache"
plugin=$cache/linuxdeploy-plugin-gtk.sh
[[ ! -e $plugin && ! -L $plugin ]] || { echo 'Expected a fresh plugin cache' >&2; exit 1; }
rev=dda522bce37387f1b853d9095713bfaa924c8423
sha=7804c9eef13e59bf2783aad9882ef9db8f3f3f9e8d631874b1d348d550a3693f
curl -fsSL --retry 3 "https://raw.githubusercontent.com/tauri-apps/linuxdeploy-plugin-gtk/$rev/linuxdeploy-plugin-gtk.sh" -o "$plugin"
printf '%s  %s\n' "$sha" "$plugin" | sha256sum -c -
cat >> "$plugin" <<'HOOK'

# APPDIR is the GTK plugin's resolved staging directory.
cd "${APPDIR:?}"
[[ -f Catwalk.png && -L .DirIcon && .DirIcon -ef Catwalk.png ]] || exit 1
ln -sfnT Catwalk.png .DirIcon || exit 1
HOOK
chmod +x "$plugin"
