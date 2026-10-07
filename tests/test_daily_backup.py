"""Exercise scheduled retries with a synthetic archive and launchctl."""
import importlib.util
import json
import os
from datetime import datetime, timedelta, timezone
from pathlib import Path
import tempfile
import unittest


SCRIPT = Path(__file__).parents[1] / "scripts/daily-backup.py"
spec = importlib.util.spec_from_file_location("daily_backup", SCRIPT)
daily_backup = importlib.util.module_from_spec(spec)
spec.loader.exec_module(daily_backup)

NOW = datetime(2026, 10, 7, 10, tzinfo=timezone(timedelta(hours=8)))
LABEL = "com.journal-rs.daily-backup"


class DailyBackupTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.archive = self.root / "archive with spaces"
        self.archive.mkdir()
        self.launcher = self.root / "fake launchctl"
        self.launcher.write_text(
            "#!/usr/bin/env python3\n"
            "import json, sys\n"
            "from pathlib import Path\n"
            "root = Path({!r})\n".format(str(self.archive))
            + "p = root / 'calls.json'\n"
            "calls = json.loads(p.read_text()) if p.exists() else []\n"
            "calls.append(sys.argv[1:])\n"
            "p.write_text(json.dumps(calls))\n"
            "sys.exit(1 if (root / 'fail').exists() else 0)\n"
        )
        self.launcher.chmod(0o700)

    def existing_manifest(self, at, complete=True):
        (self.archive / "manifest.json").write_text(
            json.dumps({"updated_at": at.isoformat(), "complete": complete})
        )

    def run_job(self, at=NOW, force=False, directory=None):
        return daily_backup.run(
            directory or self.archive,
            LABEL,
            launcher=self.launcher,
            now=at,
            force=force,
        )

    def calls(self):
        p = self.archive / "calls.json"
        return json.loads(p.read_text()) if p.exists() else []

    def test_failed_request_is_retried_then_success_is_skipped(self):
        self.existing_manifest(NOW - timedelta(days=1))
        failure = self.archive / "fail"
        failure.touch()
        self.assertEqual(self.run_job(), 1)
        self.assertEqual(len(self.calls()), 1)
        failure.unlink()
        self.assertEqual(self.run_job(), 0)
        self.assertEqual(len(self.calls()), 2)
        self.existing_manifest(NOW)
        self.assertEqual(self.run_job(), 0)
        self.assertEqual(len(self.calls()), 2)

    def test_incomplete_archive_is_retried_after_accepted_launch(self):
        self.existing_manifest(NOW, complete=False)
        self.assertEqual(self.run_job(), 0)
        self.assertEqual(self.run_job(), 0)
        self.assertEqual(len(self.calls()), 2)
        self.existing_manifest(NOW)
        self.assertEqual(self.run_job(), 0)
        self.assertEqual(len(self.calls()), 2)

    def test_morning_boundary_and_missed_previous_day(self):
        before = NOW.replace(hour=6, minute=29)
        self.existing_manifest(NOW - timedelta(days=1))
        self.assertTrue(daily_backup.current(self.archive, before))
        due = before.replace(minute=30)
        self.assertFalse(daily_backup.current(self.archive, due))
        self.existing_manifest(due)
        self.assertTrue(daily_backup.current(self.archive, due))
        self.existing_manifest(NOW - timedelta(days=2))
        self.assertFalse(daily_backup.current(self.archive, before))

    def test_invalid_and_future_manifests_do_not_hide_stale_backups(self):
        future = {"updated_at": (NOW + timedelta(days=1)).isoformat(), "complete": True}
        for payload in ["invalid JSON", json.dumps(future)]:
            with self.subTest(payload=payload):
                (self.archive / "manifest.json").write_text(payload)
                self.assertEqual(self.run_job(), 0)
        self.assertEqual(len(self.calls()), 2)

    def test_forced_verification_runs_even_with_a_current_archive(self):
        self.existing_manifest(NOW)
        self.assertEqual(self.run_job(force=True), 0)
        self.assertEqual(len(self.calls()), 1)

    def test_targets_existing_job_without_killing_an_active_archive(self):
        self.assertEqual(self.run_job(), 0)
        self.assertEqual(self.calls(), [["kickstart", "gui/{}/{}".format(os.getuid(), LABEL)]])

    def test_missing_destination_is_not_created(self):
        missing = self.root / "missing"
        self.assertEqual(self.run_job(directory=missing), 1)
        self.assertFalse(missing.exists())
        self.assertEqual(self.calls(), [])

    def test_accepted_request_does_not_mark_archive_complete(self):
        self.existing_manifest(NOW, complete=False)
        self.assertEqual(self.run_job(), 0)
        manifest = json.loads((self.archive / "manifest.json").read_text())
        self.assertFalse(manifest["complete"])


if __name__ == "__main__":
    unittest.main()
