#!/usr/bin/env bash
# Regenerate the README screenshots in docs/screenshots/.
#
# Runs the app against a fake drive (an ordinary file plus stub mt, sg_* and
# tapeinfo commands) with a throwaway HOME holding demo files, a demo tape
# catalogue and a demo job history. Nothing touches a real drive or your
# own catalogue. Needs a graphical session (Wayland or X11).
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
out=$repo/docs/screenshots
# A short, fixed home path: it shows in the window.
demo=${TMPDIR:-/tmp}/tape-writer-demo
rm -rf "$demo"
trap 'rm -rf "$demo"' EXIT

home=$demo
bin=$demo/.bin
data=$home/.local/share/tape-writer
serial=EU15VFYJFL
mkdir -p "$bin" "$data/$serial" "$data/jobs" "$out"

# --- Demo files: sparse, so they have real sizes but take no space -------
mk() { mkdir -p "$(dirname "$home/$1")"; truncate -s "$2" "$home/$1"; }
for i in $(seq -w 1 12); do mk "Projects/harbour-film/rushes/A0${i}_C001.mov" 18G; done
mk Projects/harbour-film/edit/harbour-film_v7.drp 240M
mk Projects/harbour-film/edit/harbour-film_v8.drp 260M
mk Projects/harbour-film/export/harbour-film_master_2160p.mov 96G
mk Projects/harbour-film/export/harbour-film_web_1080p.mp4 3G
for i in $(seq -w 1 40); do mk "Projects/harbour-film/stills/frame_${i}.tif" 140M; done
for m in 01 02 03 04 05 06; do
  for i in $(seq -w 1 30); do mk "Pictures/2026/$m/IMG_${m}${i}.CR3" 32M; done
done
for i in $(seq -w 1 25); do mk "Pictures/2025/IMG_25${i}.CR3" 30M; done
mk Documents/contracts/harbour-film_release.pdf 2M
mk Documents/invoices/2026-11.pdf 300K
for i in $(seq -w 1 8); do mk "Music/Sessions/take_${i}.wav" 1200M; done
for i in $(seq -w 1 20); do mk "Videos/Family/clip_${i}.mp4" 2500M; done
mkdir -p "$home/Desktop" "$home/Downloads" "$home/Public" "$home/Templates"

# --- Catalogue: three sessions on the demo tape ---------------------------
# Indexes are real `tar -vv` listings of the demo files.
index() { (cd "$home" && tar -c -vv -f /dev/null "$@") >"$data/$serial/file-$n.txt"; }
bytes() { (cd "$home" && du -cb --apparent-size "$@" | tail -1 | cut -f1); }
count() { (cd "$home" && find "$@" -type f | wc -l); }
session() { # file name written sources...
  n=$1 name=$2 written=$3; shift 3
  index "$@"
  local src=() s
  for s in "$@"; do src+=("\"$home/$s\""); done
  cat <<EOF
    {
      "file": $n,
      "name": "$name",
      "sources": [$(IFS=,; echo "${src[*]}")],
      "bytes": $(bytes "$@"),
      "files": $(count "$@"),
      "written": "$written",
      "complete": true,
      "encryption": null,
      "block_size_kib": 512,
      "scanned": false
    }
EOF
}
{
  echo '{ "serial": "'$serial'", "barcode": "MLK001L5", "media": "LTO-5", "sessions": ['
  session 1 "rushes" "2026-11-28 21:14" Projects/harbour-film/rushes; echo ,
  session 2 "Pictures" "2026-12-06 10:02" Pictures; echo ,
  session 3 "harbour-film" "2026-12-17 18:40" Projects/harbour-film/edit Projects/harbour-film/export Projects/harbour-film/stills
  echo '] }'
} >"$data/$serial/meta.json"
used_mib=$(( $(bytes Projects/harbour-film Pictures) / 1048576 ))

# --- History ----------------------------------------------------------------
t() { date -d "$1" +%s; }
entry() { # id title category status start seconds tape bytes result
  local bytes=${8:-null}
  echo "{\"id\":$1,\"title\":\"$2\",\"category\":\"$3\",\"status\":\"$4\",\"started\":$(t "$5"),\"finished\":$(( $(t "$5") + $6 )),\"tape\":$7,\"bytes\":$bytes,\"result\":\"$9\",\"log\":\"demo-$1.log\"}"
}
tape='"MLK001L5"'
gb() { awk -v b="$1" 'BEGIN { printf "%.1f GB", b / 1e9 }'; }
b1=$(bytes Projects/harbour-film/rushes) b2=$(bytes Pictures)
b3=$(bytes Projects/harbour-film/edit Projects/harbour-film/export Projects/harbour-film/stills)
b7=$(bytes Pictures/2025/IMG_2501.CR3 Pictures/2025/IMG_2502.CR3 Documents/contracts)
{
  echo '{"entries":['
  entry 1 "Erase tape" drive done "2026-11-28 20:51" 95 "$tape" "" "Tape erased"; echo ,
  entry 2 "Set barcode MLK001L5" drive done "2026-11-28 20:55" 4 "$tape" "" "Barcode set to MLK001L5"; echo ,
  entry 3 "Write rushes" write done "2026-11-28 21:14" 1710 "$tape" "$b1" "Wrote $(gb "$b1") as tape file 1"; echo ,
  entry 4 "Check drive health" drive done "2026-12-01 09:30" 3 null "" "Drive statistics and TapeAlert flags read"; echo ,
  entry 5 "Write Pictures" write cancelled "2026-12-06 09:41" 380 "$tape" "" "Cancelled"; echo ,
  entry 6 "Write Pictures" write done "2026-12-06 10:02" 92 "$tape" "$b2" "Wrote $(gb "$b2") as tape file 2"; echo ,
  entry 7 "Restore 3 items" read done "2026-12-09 14:22" 210 "$tape" "$b7" "Restored 3 items"; echo ,
  entry 8 "Write harbour-film" write failed "2026-12-17 18:02" 640 "$tape" "" "mbuffer: error: outputThread: error writing to /dev/nst0 at offset 0x1c2a000000: Input/output error"; echo ,
  entry 9 "Rewind" drive done "2026-12-17 18:35" 48 "$tape" "" "Rewound to beginning of tape"; echo ,
  entry 10 "Write harbour-film" write done "2026-12-17 18:40" 900 "$tape" "$b3" "Wrote $(gb "$b3") as tape file 3"; echo ,
  entry 11 "Scan tape file 2" read done "2026-12-18 11:05" 75 "$tape" "" "Catalogued tape file 2"
  echo ']}'
} >"$data/history.json"

# --- Fake drive ------------------------------------------------------------
cat >"$bin/mt" <<'EOF'
#!/bin/sh
case "$*" in
*status*) cat <<'S'
SCSI 2 tape drive:
File number=0, block number=0, partition=0.
Tape block size 0 bytes. Density code 0x58 (LTO-5).
Soft error count since last status=0
General status bits on (41010000):
 BOT ONLINE IM_REP_EN
S
;;
esac
EOF
info=$repo/src/testdata/tape_info_lto5.txt
remaining=$(( 1541692 - used_mib ))
cat >"$bin/sg_read_attr" <<EOF
#!/bin/sh
sed -n '1,/^\[tapeinfo\]/p' "$info" | grep -v '^\[tapeinfo\]' \
  | sed 's/Remaining capacity in partition \[MiB\]: .*/Remaining capacity in partition [MiB]: $remaining/'
echo '  Barcode: MLK001L5'
EOF
cat >"$bin/tapeinfo" <<EOF
#!/bin/sh
sed -n '/^\[tapeinfo\]/,\$p' "$info" | tail -n +2
EOF
cat >"$bin/sg_inq" <<EOF
#!/bin/sh
cat "$repo/src/testdata/health_hp_ultrium5.txt"
EOF
for c in sg_turs sg_vpd sg_logs sg_write_attr; do printf '#!/bin/sh\n' >"$bin/$c"; done
chmod +x "$bin"/*

# --- Run ----------------------------------------------------------------------
(cd "$repo" && cargo build --quiet)
# Stock GNOME look: ignore the desktop's own theme settings (no-portals),
# dark style.
env HOME="$home" GDK_DEBUG=no-portals ADW_DEBUG_COLOR_SCHEME=prefer-dark \
  XDG_DATA_HOME="$home/.local/share" XDG_CONFIG_HOME="$home/.config" XDG_CACHE_HOME="$home/.cache" \
  XDG_DESKTOP_DIR="$home/Desktop" XDG_DOCUMENTS_DIR="$home/Documents" XDG_DOWNLOAD_DIR="$home/Downloads" \
  XDG_MUSIC_DIR="$home/Music" XDG_PICTURES_DIR="$home/Pictures" XDG_VIDEOS_DIR="$home/Videos" \
  PATH="$bin:$PATH" \
  TAPE_WRITER_DEVICE=/dev/nst0 TAPE_WRITER_SG=/dev/sg1 TAPE_WRITER_RUNNER=direct \
  TAPE_WRITER_SCREENSHOTS="$out" \
  "$repo/target/debug/tape-writer"
ls -l "$out"
