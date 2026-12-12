# journal-rs

A Rust port of [apple-journal-cli](https://github.com/omarshahine/apple-journal-cli). Read, search, export, and edit Apple Journal entries from the terminal on macOS.

Tested on Apple Silicon with macOS 26. Writing is experimental: entries written by this tool have not been fully checked for rendering in Journal.app or syncing through iCloud.

## Install

You'll need Rust and Xcode Command Line Tools, including the Swift compiler. From a checkout of this repository:

```sh
cargo install --path . --locked
journal-rs --help
```

Cargo installs the binary in `~/.cargo/bin` by default. If your shell cannot find
`journal-rs`, add that directory to `PATH` (for example, `source "$HOME/.cargo/env"`).

If building fails in `xcrun`, `swiftc`, or the linker, check the selected Apple
toolchain:

```sh
xcode-select -p
xcrun --find swiftc
```

An Xcode installation awaiting license acceptance can block these commands even
when standalone Command Line Tools are installed. To use those tools for this
checkout, first verify them:

```sh
DEVELOPER_DIR=/Library/Developer/CommandLineTools xcrun --find swiftc
DEVELOPER_DIR=/Library/Developer/CommandLineTools xcrun --show-sdk-path
```

Then add the following to `.cargo/config.toml` (create it if absent, or merge it
into an existing `[env]` section). This local file is ignored by Git:

```toml
[env]
DEVELOPER_DIR = { value = "/Library/Developer/CommandLineTools", force = false }
```

Run Cargo from this checkout so it loads the configuration. It applies to Rust,
the linker, and the Swift bridge; an explicitly set `DEVELOPER_DIR` still takes
precedence. Retry `cargo install --path . --locked`, then `journal-rs --help`.
This leaves the system-wide Xcode selection unchanged.

To access your journal, give your terminal **Full Disk Access** in **System Settings → Privacy & Security**. If you run the CLI through another app, give that app access too.

By default, it reads Apple's Journal database at:

```text
~/Library/Group Containers/group.com.apple.moments/Library/moments.sqlite
```

To use another database, pass `--db PATH` or set `JOURNAL_DB`. If both are set, `--db` wins.

## Usage

```sh
journal-rs doctor
journal-rs list --limit 10 --json
journal-rs search 'travel' --json
journal-rs show 123 --json
journal-rs journals --json
journal-rs search 'travel' --journal 2 --since 2025-01-01 --until 2026-01-01 --json
journal-rs export --dir ~/journal-export --format md
```

Replace `123` with an entry ID from `list`. `show` also reports attachment paths and whether the files are available locally. For JSON exports, use `--format json`.

Run `journal-rs --help` for all commands, or `journal-rs <command> --help` for options.

### Daily readable archive

`export` writes readable text but leaves media at its original paths. `archive`
maintains an incremental directory that people and file-reading agents can use:
`INDEX.md`, one Markdown and JSON file per active entry, content-addressed
media with relative links, and a `manifest.json` listing missing local files.
Earlier text versions remain in `history/`, and entries removed from Journal
remain in `entries/`. The command never deletes archive files. It reads a
consistent SQLite snapshot and does not modify Journal.

```sh
mkdir -m 700 "$HOME/JournalSync/Apple Journal Archive"
journal-rs archive --dir "$HOME/JournalSync/Apple Journal Archive"
scripts/install-daily-backup.sh "$HOME/JournalSync/Apple Journal Archive"
```

The installer requires an installed `journal-rs` on `PATH` and Python 3. It
registers a user LaunchAgent for 06:30 local time and checks the archive when
loaded. Journal's protected files can be unreadable while the Mac is locked.
The job retries every 30 minutes until a complete archive covers the latest
06:30 deadline, then skips further checks until the next deadline. An incomplete
manifest also keeps retries enabled. A separate retry job asks launchd to start
the original executable, preserving its Full Disk Access identity. The helper
lives in `~/Library/Application Support/journal-rs/`, outside the sync folder. Check
`~/Library/Logs/journal-rs/daily-backup.log` and `manifest.json` after the first
run. Point the job directly at an existing Google Drive sync folder to avoid a
second local archive. Google Drive for desktop may continue uploading after the
job exits. A local folder selected under
Google Drive's "Folders from your computer" appears in Drive's Computers area;
the Markdown and JSON files can be searched and read by agents with access to
that Drive account. `INDEX.md` is the starting point. To stop the job:

```sh
launchctl bootout "gui/$(id -u)" "$HOME/Library/LaunchAgents/com.journal-rs.daily-backup.plist"
launchctl bootout "gui/$(id -u)" "$HOME/Library/LaunchAgents/com.journal-rs.daily-backup-retry.plist"
rm "$HOME/Library/LaunchAgents/com.journal-rs.daily-backup.plist"
rm "$HOME/Library/LaunchAgents/com.journal-rs.daily-backup-retry.plist"
```

The destination must already exist. If you use an external volume, check that
it is mounted at the expected path before relying on a scheduled run. If the
background job cannot read Journal, grant the `journal-rs` executable Full Disk
Access. The manifest's `complete` field is false when referenced media are
absent locally. Journal media stored only in iCloud cannot be downloaded by this
tool; make it available on the Mac before expecting a complete archive. To
share it with other agents, sync this directory to a storage service they can
access, or give them filesystem access. Treat every file as private journal
material.

### Raw database snapshot

`backup --dir EXISTING_DIRECTORY` separately preserves the SQLite database,
`Attachments`, and external metadata in a new timestamped directory. It is
useful for low-level recovery and keeps Apple's private format, so it is not
the recommended format for everyday reading. On APFS it uses copy-on-write
clones for media when available; `manifest.json` reports missing local files.

### Agent skills

This checkout includes [AGENTS.md](AGENTS.md) and three repository skills in
`.agents/skills/` for reading and reflecting on your journal:

| Skill | Example request |
| --- | --- |
| `journal-recall` | Find entries about similar situations and summarize their recorded outcomes. |
| `journal-compare` | Compare recurring topics across two selected time periods. |
| `journal-themes` | Organize entries by a selected topic, with dates and source references. |

Use an agent with this repository as its workspace. You can name a skill directly
(for example, `$journal-recall`) or ask a matching question. Agents without skill
discovery can read the linked `SKILL.md` files through AGENTS.md. These files are
part of the checkout; `cargo install` installs the CLI binary only.

The skills use the existing CLI, cite entry dates and IDs, and distinguish journal
evidence from interpretation. They return results in the conversation by default;
they do not edit your journal. See the [shared reading guide](docs/agent-reading.md)
for retrieval behavior and limitations. `list` and `search` accept `--journal`
with a name or numeric ID; IDs avoid ambiguity in decoded journal names.

### MCP

Run `journal-rs mcp` as a local stdio MCP server. It exposes `list_entries`, `search_entries`, `get_entry`, `list_journals`,
`write_entry`, `edit_entry`, and `export_entries`. Date and journal filters,
pagination, and entry membership IDs support the skills above. Write/edit/export
calls default to previews; explicit execution reuses the CLI's live-write guards
and exports into a new directory.

See [MCP setup and query semantics](docs/mcp.md) for client configuration and
examples. MCP date ranges use an exclusive `until`; the CLI retains its inclusive
`--until`. The server uses the same `--db` / `JOURNAL_DB` selection as the CLI.

### Writing

Start with a test database:

```sh
bash tests/upstream/make-fixture.sh /tmp/journal-demo
journal-rs --db /tmp/journal-demo/moments.sqlite \
  write --title 'Today' --body 'Coffee after a walk.'
```

Before editing your real journal, export a backup from Journal.app and quit the app. Writing to the real database requires `--live` and, the first time, `--accept-risk`. Use `--dry-run` to preview changes.

The CLI also backs up the database before a live write and applies database changes in a transaction. That backup cannot undo changes already synced to iCloud.

### Known limitations

- Journal names are read as UTF-8 from Apple's private CRDT string table. Missing or unrecognized name data falls back to `Journal`; use numeric IDs when names are ambiguous. CLI entry output does not include journal membership; MCP entry output includes numeric `journal_ids`. Changes to custom journal membership must be finalized in Journal.app to sync.
- Attachments must be available locally; the CLI does not download them from iCloud. `sandbox` copies the database without images or other external data, so it is not a complete backup.
- Dates use the local time zone. `--until 2024-12-31` ends at 00:00 on that day.
- Apple's private database format may change with OS updates. Reads copy the database and its WAL/SHM files; concurrent updates can produce an inconsistent snapshot.

## Development

Most of the code is Rust. The Swift bridge handles RTF, image resizing, and link metadata through Apple's frameworks. The commands below use generated test data; you don't need a personal journal to run them.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
python3 -B -m unittest discover -s tests -p test_daily_backup.py
bash scripts/test-upstream.sh
```

CI runs these checks, compares the results with the original Swift CLI, and collects coverage. To run the coverage checks locally:

```sh
rustup component add llvm-tools-preview
cargo install cargo-llvm-cov --version 0.9.1 --locked
bash scripts/build-reference.sh
bash scripts/coverage.sh
```

Open `target/coverage/html/index.html` for the report. Coverage does not include the Swift bridge. Image resizing tests need access to macOS ImageIO services.

## License

[MIT](LICENSE). Omar Shahine's original copyright notice is retained. This port is based on upstream commit [96f876e](https://github.com/omarshahine/apple-journal-cli/tree/96f876e4690d5b17f4ab567aa0f7498c156213c1), which is also used for compatibility tests.

This project is not affiliated with Apple.
