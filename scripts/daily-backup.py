#!/usr/bin/env python3
"""Retry a daily readable archive until a complete manifest is current."""
import argparse
from datetime import datetime, timedelta
import json
import os
from pathlib import Path
import subprocess


def current(directory, now):
    due = now.replace(hour=6, minute=30, second=0, microsecond=0)
    if now < due:
        due -= timedelta(days=1)
    try:
        manifest = json.loads((directory / "manifest.json").read_text())
        updated = datetime.fromisoformat(manifest["updated_at"])
        return (
            manifest.get("complete") is True
            and updated.tzinfo is not None
            and due <= updated <= now
        )
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        return False


def report(message):
    print(
        "[daily-backup] {} {}".format(datetime.now().astimezone().isoformat(), message),
        flush=True,
    )


def run(directory, label, launcher="/bin/launchctl", now=None, force=False):
    if not directory.is_dir():
        report("Archive destination is missing: {}".format(directory))
        return 1
    if not force and current(directory, now or datetime.now().astimezone()):
        return 0
    try:
        # launchd starts the existing FDA-authorized executable directly. A
        # Python parent can change the responsible process for protected reads.
        # Without -k, an already-running archive is not killed or replaced.
        result = subprocess.run(
            [str(launcher), "kickstart", "gui/{}/{}".format(os.getuid(), label)],
            stdin=subprocess.DEVNULL,
            check=False,
        )
        report("Archive retry requested (launchctl exit {}).".format(result.returncode))
        return result.returncode
    except OSError as error:
        report("Archive retry could not start: {}; next check will retry.".format(error))
        return 1


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--label", default="com.journal-rs.daily-backup")
    parser.add_argument("--force", action="store_true", help="Run even if today's archive is complete.")
    args = parser.parse_args()
    raise SystemExit(run(args.directory, args.label, force=args.force))
