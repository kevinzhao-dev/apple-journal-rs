#!/bin/bash
# Install a per-user launchd job that updates a readable Journal archive daily.
set -euo pipefail

if [ "$#" -ne 1 ]; then
  echo "usage: $0 EXISTING_ABSOLUTE_ARCHIVE_DIRECTORY" >&2
  exit 2
fi
case "$1" in
  /*) ;;
  *) echo "backup directory must be an absolute path" >&2; exit 2 ;;
esac
if [ ! -d "$1" ]; then
  echo "backup directory must already exist: $1" >&2
  exit 2
fi
binary="$(command -v journal-rs || true)"
if [ -z "$binary" ]; then
  echo "journal-rs is not on PATH; run cargo install --path . --locked first" >&2
  exit 2
fi
if ! "$binary" archive --help >/dev/null 2>&1; then
  echo "installed journal-rs is too old; run cargo install --path . --locked first" >&2
  exit 2
fi
python="$(command -v python3 || true)"
if [ -z "$python" ]; then
  echo "python3 is required to write the launchd property list" >&2
  exit 2
fi

label="com.journal-rs.daily-backup"
plist="$HOME/Library/LaunchAgents/$label.plist"
if [ -e "$plist" ]; then
  echo "daily backup job already exists: $plist" >&2
  exit 1
fi
mkdir -p "$HOME/Library/LaunchAgents" "$HOME/Library/Logs/journal-rs"
chmod 700 "$HOME/Library/Logs/journal-rs"
log="$HOME/Library/Logs/journal-rs/daily-backup.log"
touch "$log"
chmod 600 "$log"

BACKUP_BINARY="$binary" BACKUP_DIR="$1" BACKUP_LOG="$log" BACKUP_PLIST="$plist" \
  "$python" - <<'PY'
import os
import plistlib

job = {
    "Label": "com.journal-rs.daily-backup",
    "ProgramArguments": [os.environ["BACKUP_BINARY"], "archive", "--dir", os.environ["BACKUP_DIR"]],
    "StartCalendarInterval": {"Hour": 6, "Minute": 30},
    "RunAtLoad": True,
    "StandardOutPath": os.environ["BACKUP_LOG"],
    "StandardErrorPath": os.environ["BACKUP_LOG"],
}
with open(os.environ["BACKUP_PLIST"], "xb") as f:
    plistlib.dump(job, f)
os.chmod(os.environ["BACKUP_PLIST"], 0o600)
PY

if ! launchctl bootstrap "gui/$(id -u)" "$plist"; then
  rm -f "$plist"
  echo "launchctl could not load $plist; inspect the error above" >&2
  exit 1
fi
echo "Installed $plist (daily at 06:30 local time; first run starts now)."
echo "Check $log and $1/manifest.json after the first run."
