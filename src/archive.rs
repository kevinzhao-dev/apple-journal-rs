//! Incremental, portable Journal archive for people and file-reading agents.
use crate::{backup, cli::ArchiveRequest, model, response::Response, store};
use anyhow::{Context, Result, ensure};
use chrono::Local;
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Serialize)]
struct ArchiveManifest {
    updated_at: String,
    source: String,
    entries: usize,
    new_media_files: usize,
    missing_files: Vec<String>,
    metadata_errors: Vec<String>,
    complete: bool,
}

pub fn run(source: &Path, request: &ArchiveRequest) -> Result<Response> {
    ensure!(source.is_file(), "store not found at {}", source.display());
    ensure!(
        request.dir.is_dir(),
        "archive destination must already exist: {}",
        request.dir.display()
    );
    let root = fs::canonicalize(&request.dir)?;
    let source_parent = fs::canonicalize(source.parent().context("database has no parent")?)?;
    ensure!(
        !root.starts_with(source_parent),
        "archive destination cannot be inside the Journal store"
    );
    backup::private(&root)?;
    for folder in ["entries", "media", "history"] {
        let path = root.join(folder);
        fs::create_dir_all(&path)?;
        backup::private(&path)?;
    }

    let temporary = tempfile::tempdir()?;
    let snapshot = temporary.path().join("moments.sqlite");
    backup::snapshot_database(source, &snapshot)?;
    let db = Connection::open_with_flags(snapshot, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let ids = model::ids(
        &db,
        "SELECT Z_PK FROM ZJOURNALENTRYMO WHERE coalesce(ZISFULLYREMOVED,0)=0 AND coalesce(ZRECENTLYDELETED,0)=0 AND coalesce(ZISTIP,0)=0 ORDER BY ZENTRYDATE DESC, Z_PK DESC",
        [],
    )?;
    let journal_names = model::journals(&db)?;
    let journals_by_id: BTreeMap<i64, String> = journal_names
        .iter()
        .map(|journal| (journal.pk, journal.name.clone()))
        .collect();
    let default_journal = journal_names
        .iter()
        .find(|journal| journal.is_default)
        .map(|journal| journal.name.clone())
        .unwrap_or_else(|| "Journal".into());
    let membership_rows = model::query(
        &db,
        "SELECT Z_5ENTRIES, Z_6JOURNALS FROM Z_5JOURNALS",
        [],
        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
    )?;
    let mut memberships = BTreeMap::<i64, Vec<String>>::new();
    for (entry, journal) in membership_rows {
        if let Some(name) = journals_by_id.get(&journal) {
            memberships.entry(entry).or_default().push(name.clone());
        }
    }

    let mut index = String::from(
        "# Journal archive\n\nLatest active entries. Earlier versions are in `history/`; previously archived entries remain in `entries/`.\n\n",
    );
    let mut new_media = 0;
    let mut missing = Vec::new();
    let mut metadata_errors = Vec::new();
    for id in &ids {
        let (detail, fallback_files, metadata_error) = match model::detail(&db, source, *id) {
            Ok(detail) => (detail, Vec::new(), None),
            Err(error) => {
                let message = format!("entry {id}: {error:#}");
                metadata_errors.push(message.clone());
                (
                    model::EntryDetail {
                        entry: model::fetch_one(&db, *id)?,
                        assets: Vec::new(),
                    },
                    raw_files(&db, source, *id)?,
                    Some(message),
                )
            }
        };
        let key = detail
            .entry
            .uuid
            .clone()
            .unwrap_or_else(|| format!("id-{id}"));
        let names = memberships
            .get(id)
            .cloned()
            .unwrap_or_else(|| vec![default_journal.clone()]);
        let mut markdown = format!(
            "---\nid: {id}\nuuid: {}\ndate: {}\ntitle: {}\njournals: {}\nbookmarked: {}\ndraft: {}\n---\n\n",
            serde_json::to_string(&detail.entry.uuid)?,
            serde_json::to_string(&detail.entry.date)?,
            serde_json::to_string(&detail.entry.title)?,
            serde_json::to_string(&names)?,
            detail.entry.bookmarked,
            detail.entry.draft
        );
        if !detail.entry.title.is_empty() {
            markdown += &format!("# {}\n\n", detail.entry.title.replace('\n', " "));
        }
        markdown += &detail.entry.text;
        markdown.push('\n');
        let mut archived_files = Vec::new();
        for asset in &detail.assets {
            let mut lines = Vec::new();
            match &asset.details {
                model::AssetDetails::Map { places } => {
                    for place in places {
                        lines.push(format!(
                            "Location: {} ({}, {})",
                            place.name.as_deref().unwrap_or(""),
                            place.lat,
                            place.lon.map(|x| x.to_string()).unwrap_or_default()
                        ));
                    }
                }
                model::AssetDetails::Audio { transcript, .. } => {
                    if let Some(text) = transcript {
                        lines.push(format!("Transcript: {text}"));
                    }
                }
                model::AssetDetails::Drawing { drawing_text } => {
                    if let Some(text) = drawing_text {
                        lines.push(format!("Drawing text: {text}"));
                    }
                }
                model::AssetDetails::Link { url, link_title } => {
                    if let Some(url) = url {
                        lines.push(format!(
                            "Link: {} ({url})",
                            link_title.as_deref().unwrap_or(url)
                        ));
                    }
                }
                model::AssetDetails::Other { .. } => {}
            }
            for file in &asset.files {
                match archive_media(&root, &file.path)? {
                    Some((relative, is_new)) => {
                        new_media += usize::from(is_new);
                        let label = file.name.as_deref().unwrap_or(&asset.kind);
                        lines.push(format!("Media: [{label}](../{})", relative.display()));
                        archived_files.push(serde_json::json!({"asset_id":asset.id,"name":file.name,"path":relative}));
                    }
                    None => {
                        missing.push(file.path.display().to_string());
                        lines.push(format!("Missing local media: {}", file.path.display()));
                    }
                }
            }
            if !lines.is_empty() {
                markdown += &format!("\n## {}\n\n", asset.kind);
                for line in lines {
                    markdown += &format!("- {line}\n");
                }
            }
        }
        if !fallback_files.is_empty() {
            markdown += "\n## Media with undecodable metadata\n\n";
            for file in &fallback_files {
                match archive_media(&root, &file.path)? {
                    Some((relative, is_new)) => {
                        new_media += usize::from(is_new);
                        let label = file.name.as_deref().unwrap_or("media");
                        markdown += &format!("- [{label}](../{})\n", relative.display());
                        archived_files.push(serde_json::json!({"name":file.name,"path":relative}));
                    }
                    None => {
                        missing.push(file.path.display().to_string());
                        markdown += &format!("- Missing local media: {}\n", file.path.display());
                    }
                }
            }
        }
        let entry_path = root.join("entries").join(format!("{key}.md"));
        write_entry(&root, &entry_path, markdown.as_bytes())?;
        let mut json = serde_json::to_value(&detail)?;
        json["journals"] = serde_json::to_value(&names)?;
        json["archived_files"] = serde_json::to_value(archived_files)?;
        if let Some(error) = metadata_error {
            json["metadata_error"] = serde_json::to_value(error)?;
        }
        let json_path = root.join("entries").join(format!("{key}.json"));
        write_entry(&root, &json_path, &serde_json::to_vec_pretty(&json)?)?;
        let title = detail.entry.title.replace(['\n', '\r', '[', ']'], " ");
        index += &format!(
            "- {} · [{}](entries/{key}.md)\n",
            detail.entry.date.as_deref().unwrap_or("undated"),
            if title.is_empty() {
                "(untitled)"
            } else {
                &title
            }
        );
    }
    atomic_write(&root.join("INDEX.md"), index.as_bytes())?;
    missing.sort();
    missing.dedup();
    let manifest = ArchiveManifest {
        updated_at: Local::now().to_rfc3339(),
        source: source.display().to_string(),
        entries: ids.len(),
        new_media_files: new_media,
        complete: missing.is_empty() && metadata_errors.is_empty(),
        missing_files: missing,
        metadata_errors,
    };
    atomic_write(
        &root.join("manifest.json"),
        &serde_json::to_vec_pretty(&manifest)?,
    )?;
    Ok(Response::Archive {
        path: root,
        entries: ids.len(),
        media: new_media,
        missing: manifest.missing_files.len(),
        metadata_errors: manifest.metadata_errors.len(),
    })
}

fn raw_files(db: &Connection, source: &Path, entry_id: i64) -> Result<Vec<model::Attachment>> {
    let rows = model::query(
        db,
        "SELECT f.ZFILEPATH, f.ZNAME FROM ZJOURNALENTRYASSETFILEATTACHMENTMO f JOIN ZJOURNALENTRYASSETMO a ON a.Z_PK=f.ZASSET WHERE a.ZENTRY=? AND f.ZFILEPATH IS NOT NULL AND f.ZFILEPATH<>'' ORDER BY a.Z_PK, f.ZINDEX",
        [entry_id],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
    )?;
    Ok(rows
        .into_iter()
        .map(|(path, name)| {
            let path = PathBuf::from(path);
            let path = if path.is_absolute() {
                path
            } else {
                store::attachments(source).join(path)
            };
            model::Attachment {
                exists: path.is_file(),
                path,
                name,
            }
        })
        .collect())
}

fn archive_media(root: &Path, source: &Path) -> Result<Option<(PathBuf, bool)>> {
    if !source.is_file() {
        return Ok(None);
    }
    let digest = hash_file(source)?;
    let extension = source
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("bin");
    let extension: String = extension
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .take(10)
        .collect();
    let relative = PathBuf::from("media").join(format!("{}.{extension}", digest.to_hex()));
    let target = root.join(&relative);
    if target.is_file() && hash_file(&target)? == digest {
        return Ok(Some((relative, false)));
    }
    let temporary = target.with_extension(format!("tmp-{}", store::uid()));
    let result = (|| -> Result<()> {
        backup::clone_or_copy(source, &temporary)?;
        backup::private(&temporary)?;
        ensure!(
            digest == hash_file(&temporary)?,
            "media changed while archiving: {}",
            source.display()
        );
        fs::rename(&temporary, &target)?;
        Ok(())
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(temporary);
        return Err(error);
    }
    Ok(Some((relative, true)))
}

fn hash_file(path: &Path) -> Result<blake3::Hash> {
    let mut file =
        fs::File::open(path).with_context(|| format!("cannot read {}", path.display()))?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = [0u8; 65536];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(hasher.finalize())
}

fn write_entry(root: &Path, target: &Path, bytes: &[u8]) -> Result<()> {
    if target.is_file() {
        if fs::read(target)? == bytes {
            return Ok(());
        }
        let history = root.join("history").join(format!(
            "{}-{}-{}",
            Local::now().format("%Y%m%d-%H%M%S"),
            store::uid(),
            target.file_name().unwrap().to_string_lossy()
        ));
        fs::copy(target, &history)?;
        backup::private(&history)?;
    }
    atomic_write(target, bytes)
}

fn atomic_write(target: &Path, bytes: &[u8]) -> Result<()> {
    let temporary = target.with_file_name(format!(".tmp-{}", store::uid()));
    fs::write(&temporary, bytes)?;
    backup::private(&temporary)?;
    fs::rename(&temporary, target)?;
    Ok(())
}
