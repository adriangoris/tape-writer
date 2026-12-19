#!/usr/bin/env bash
# Build the release tarball for the version in Cargo.toml:
#   target/dist/tape-writer-<version>-linux-<arch>.tar.gz
# It unpacks into ~/.local (bin/, share/applications/, share/icons/):
#   tar -xzf tape-writer-*.tar.gz -C ~/.local
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
id=io.github.agoris.TapeWriter
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$repo/Cargo.toml" | head -1)
name=tape-writer-$version-linux-$(uname -m)
dist=$repo/target/dist
stage=$dist/$name

(cd "$repo" && cargo build --release --locked)
rm -rf "$stage"
install -Dm755 "$repo/target/release/tape-writer" "$stage/bin/tape-writer"
install -Dm644 "$repo/data/$id.desktop" "$stage/share/applications/$id.desktop"
install -Dm644 "$repo/data/icons/scalable/apps/$id.svg" "$stage/share/icons/hicolor/scalable/apps/$id.svg"
install -Dm644 "$repo/data/icons/symbolic/apps/$id-symbolic.svg" "$stage/share/icons/hicolor/symbolic/apps/$id-symbolic.svg"
install -Dm644 "$repo/README.md" "$stage/share/doc/tape-writer/README.md"
install -Dm644 "$repo/CHANGELOG.md" "$stage/share/doc/tape-writer/CHANGELOG.md"
# Owned by root, same mtime: the same tree gives the same archive.
tar --owner=0 --group=0 --numeric-owner --sort=name \
  --mtime="@$(git -C "$repo" log -1 --format=%ct)" \
  -C "$stage" -czf "$dist/$name.tar.gz" bin share
(cd "$dist" && sha256sum "$name.tar.gz" >"$name.tar.gz.sha256")
echo "$dist/$name.tar.gz"
cat "$dist/$name.tar.gz.sha256"
