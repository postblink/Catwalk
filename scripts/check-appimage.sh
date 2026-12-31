#!/usr/bin/env bash
# Check the finished image, not the staging directory. appimagetool can change
# .DirIcon and omit libraries while it builds the filesystem.
set -euo pipefail
images=(src-tauri/target/release/bundle/appimage/*.AppImage)
[[ ${#images[@]} == 1 && -f ${images[0]} ]] || { echo 'Expected one AppImage' >&2; exit 1; }
image=$(realpath "${images[0]}")
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
(cd "$root" && "$image" --appimage-extract >/dev/null)
app=$root/squashfs-root
# Even on X11, Mesa loads the Wayland client. A bundled copy older than the
# system graphics driver can leave the whole window blank (see src-tauri/.appimageignore).
if compgen -G "$app/usr/lib/libwayland-*.so*" >/dev/null; then
  echo 'Bundled Wayland libraries can prevent the system graphics driver from loading.' >&2
  exit 1
fi
icon=$app/.DirIcon
[[ -L $icon && $(readlink "$icon") != /* && -s $icon && $(realpath -e "$icon") == "$app/"* ]] || {
  echo 'Expected a portable icon link inside the AppImage.' >&2
  exit 1
}
for source in src-tauri/icons/{32x32,128x128,128x128@2x}.png; do
  if cmp -s "$icon" "$source"; then
    echo "AppImage icon matches $source"
    exit 0
  fi
done
echo 'The AppImage icon does not match a Catwalk icon.' >&2
exit 1
