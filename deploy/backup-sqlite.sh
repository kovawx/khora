#!/usr/bin/env bash
# Khora SQLite WAL zero-downtime hot backup script with integrity check & retention.
# Usage:
#   ./backup-sqlite.sh              # State-only compressed backup (excludes large ui.spriteblobs) + integrity check
#   ./backup-sqlite.sh --full       # Full compressed backup including ui.spriteblobs
#
# Environment overrides:
#   KHORA_DB_PATH    (default: ./data/khora_hub.sqlite3)
#   KHORA_BACKUP_DIR (default: ./backups)
#   KHORA_KEEP_DAYS  (default: 7)

set -euo pipefail

DB_PATH="${KHORA_DB_PATH:-./data/khora_hub.sqlite3}"
BACKUP_DIR="${KHORA_BACKUP_DIR:-./backups}"
KEEP_DAYS="${KHORA_KEEP_DAYS:-7}"
MODE="state"
if [[ "${1:-}" == "--full" ]]; then
  MODE="full"
fi

if [[ ! -f "${DB_PATH}" ]]; then
  echo "[khora-backup] ERROR: DB not found at ${DB_PATH}" >&2
  exit 1
fi

mkdir -p "${BACKUP_DIR}"
TS="$(date -u +%Y%m%dT%H%M%SZ)"
TMP_DB="${BACKUP_DIR}/khora_${MODE}_${TS}.sqlite3"
OUT_GZ="${TMP_DB}.gz"

python3 - "${DB_PATH}" "${TMP_DB}" "${MODE}" <<'PY'
import sqlite3, sys

src_path, dst_path, mode = sys.argv[1], sys.argv[2], sys.argv[3]
src = sqlite3.connect(f"file:{src_path}?mode=ro", uri=True, timeout=30.0)
dst = sqlite3.connect(dst_path)
try:
    src.backup(dst, pages=256, sleep=0.01)
    if mode == "state":
        # Strip static regeneratable HD sprite blobs so daily state backups stay < 1 MB
        dst.execute("DELETE FROM ext_documents WHERE namespace = 'ui.spriteblobs'")
        dst.commit()
        dst.execute("VACUUM")
    check = dst.execute("PRAGMA quick_check").fetchone()
    if not check or check[0] != "ok":
        raise RuntimeError(f"quick_check failed: {check}")
finally:
    dst.close()
    src.close()
PY

gzip -f "${TMP_DB}"
SIZE_HUMAN="$(du -h "${OUT_GZ}" | awk '{print $1}')"
echo "[khora-backup] OK mode=${MODE} file=${OUT_GZ} size=${SIZE_HUMAN}"

# Retention cleanup
find "${BACKUP_DIR}" -maxdepth 1 -type f -name "khora_${MODE}_*.sqlite3.gz" -mtime +"${KEEP_DAYS}" -delete
