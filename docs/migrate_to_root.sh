#!/bin/sh
# Moves the native client to the repo root and the old React frontend to legacy/web.
# Plain mv, nothing is deleted. Undo: docs/migrate_undo.sh (written next to this file by the run).
# Usage: sh docs/migrate_to_root.sh [--dry-run]
set -e
cd "$(dirname "$0")/.."
DRY=""; [ "$1" = "--dry-run" ] && DRY=echo
UNDO=docs/migrate_undo.sh
[ -z "$DRY" ] && { echo '#!/bin/sh'; echo 'set -e'; echo 'cd "$(dirname "$0")/.."'; } > "$UNDO"
mv_() { # src dst
  [ -e "$1" ] || return 0
  [ -e "$2" ] && { echo "STOP: $2 exists"; exit 1; }
  $DRY mkdir -p "$(dirname "$2")"
  $DRY mv "$1" "$2"
  [ -z "$DRY" ] && echo "mv '$2' '$1'" >> "$UNDO"
  return 0
}
# 1. old web frontend and its tooling -> legacy/web
for f in src public index.html package.json package-lock.json bun.lock bunfig.toml vite.config.ts tsconfig.json scripts node_modules dist screenshots; do
  mv_ "$f" "legacy/web/$f"
done
# 2. the original project README (the native README becomes the root one)
mv_ README.md legacy/README.millida.md
mv_ README.ru.md legacy/README.millida.ru.md
# 3. native client -> root
for f in src ui fonts assets tools build.rs Cargo.toml Cargo.lock CONTRACT.md README.md; do
  mv_ "native-proto/$f" "$f"
done
[ -z "$DRY" ] && chmod +x "$UNDO"
echo "done (dry-run: ${DRY:-no})"
