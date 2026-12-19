#!/usr/bin/env bash
# Install Tape Writer for the current user, so it appears in the app grid
# and dock with its icon:
#   ~/.local/bin/tape-writer
#   ~/.local/share/applications/io.github.agoris.TapeWriter.desktop
#   ~/.local/share/icons/hicolor/{scalable,symbolic}/apps/…
# Run with --uninstall to remove those files again.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
id=io.github.agoris.TapeWriter
bin=$HOME/.local/bin/tape-writer
data=${XDG_DATA_HOME:-$HOME/.local/share}
desktop=$data/applications/$id.desktop
icons=$data/icons/hicolor
files=("$bin" "$desktop" "$icons/scalable/apps/$id.svg" "$icons/symbolic/apps/$id-symbolic.svg")

refresh() {
  gtk-update-icon-cache -q -t "$icons" 2>/dev/null || true
  update-desktop-database -q "$data/applications" 2>/dev/null || true
}

if [[ ${1:-} == --uninstall ]]; then
  rm -fv "${files[@]}"
  refresh
  exit
fi

(cd "$repo" && cargo build --release)
install -Dm755 "$repo/target/release/tape-writer" "$bin"
# Absolute Exec path: ~/.local/bin isn't always on the session's PATH.
install -d "$(dirname "$desktop")"
sed "s#^Exec=.*#Exec=$bin#" "$repo/data/$id.desktop" >"$desktop"
install -Dm644 "$repo/data/icons/scalable/apps/$id.svg" "$icons/scalable/apps/$id.svg"
install -Dm644 "$repo/data/icons/symbolic/apps/$id-symbolic.svg" "$icons/symbolic/apps/$id-symbolic.svg"
refresh
printf 'Installed:\n'
printf '  %s\n' "${files[@]}"
