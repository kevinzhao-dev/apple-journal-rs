//! Consistent, self-contained local snapshots for scheduled backups.
use crate::{cli::BackupRequest, response::Response, store};
use anyhow::{Context, Result, ensure};
use chrono::Local;
use rusqlite::{Connection, OpenFlags, backup::Backup};
use serde::Serialize;
use std::{
    ffi::CString,
    fs,
    os::unix::ffi::OsStrExt,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Serialize)]
struct ExternalFile {
    original: String,
    backup: String,
}

#[derive(Serialize)]
struct Manifest {
    created_at: String,
    source: String,
    database: &'static str,
    files_copied: usize,
    files_cloned: usize,
    missing_components: Vec<String>,
    missing_attachments: Vec<String>,
    external_files: Vec<ExternalFile>,
    complete: bool,
}

pub fn run(source: &Path, request: &BackupRequest) -> Result<Response> {
    ensure!(source.is_file(), "store not found at {}", source.display());
    ensure!(
        request.dir.is_dir(),
        "backup destination must already exist: {}",
        request.dir.display()
    );
    let source_parent = fs::canonicalize(source.parent().context("database has no parent")?)?;
    let root = fs::canonicalize(&request.dir)?;
    ensure!(
        !root.starts_with(&source_parent),
        "backup destination cannot be inside the Journal store"
    );

    let stamp = Local::now().format("%Y-%m-%d-%H%M%S");
    let id = store::uid();
    let final_path = root.join(format!("{stamp}-{id}"));
    let staging = root.join(format!(".incomplete-{id}"));
    fs::create_dir(&staging).context("cannot create backup staging directory")?;
    private(&staging)?;
    let result = (|| -> Result<Manifest> {
        let manifest = build(source, &staging)?;
        let manifest_path = staging.join("manifest.json");
        fs::write(&manifest_path, serde_json::to_vec_pretty(&manifest)?)?;
        private(&manifest_path)?;
        fs::rename(&staging, &final_path)?;
        Ok(manifest)
    })();
    match result {
        Ok(manifest) => {
            let missing = manifest
                .missing_attachments
                .iter()
                .cloned()
                .chain(manifest.missing_components.iter().cloned())
                .collect();
            Ok(Response::Backup {
                path: final_path,
                files: manifest.files_copied,
                missing,
            })
        }
        Err(error) => {
            // This path was created by this call and contains sensitive partial data.
            let _ = fs::remove_dir_all(&staging);
            Err(error)
        }
    }
}

fn build(source: &Path, dest: &Path) -> Result<Manifest> {
    let database = dest.join("moments.sqlite");
    snapshot_database(source, &database)?;
    private(&database)?;

    let parent = source.parent().context("database has no parent")?;
    let mut files_copied = 0;
    let mut files_cloned = 0;
    let mut missing_components = Vec::new();
    for component in ["Attachments", ".moments_SUPPORT"] {
        let from = parent.join(component);
        if from.is_dir() {
            copy_tree(
                &from,
                &dest.join(component),
                &mut files_copied,
                &mut files_cloned,
            )?;
        }
    }

    let mut missing_attachments = Vec::new();
    let mut external_files = Vec::new();
    let mut query = dst_query(&database)?;
    for file in query.drain(..) {
        let path = Path::new(&file);
        if path.is_absolute() {
            if path.is_file() {
                let name = format!(
                    "{}-{}",
                    store::uid(),
                    path.file_name().unwrap_or_default().to_string_lossy()
                );
                let relative = PathBuf::from("ExternalAttachments").join(name);
                let target = dest.join(&relative);
                fs::create_dir_all(target.parent().unwrap())?;
                private(target.parent().unwrap())?;
                files_cloned += usize::from(clone_or_copy(path, &target)?);
                private(&target)?;
                files_copied += 1;
                external_files.push(ExternalFile {
                    original: file,
                    backup: relative.to_string_lossy().into_owned(),
                });
            } else {
                missing_attachments.push(file);
            }
        } else if safe_relative(path) && parent.join("Attachments").join(path).is_file() {
            // Already copied with the Attachments tree.
        } else {
            missing_attachments.push(file);
        }
    }
    let db = Connection::open_with_flags(&database, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut stmt = db.prepare("SELECT DISTINCT substr(ZASSETMETADATA, 2) FROM ZJOURNALENTRYASSETMO WHERE substr(ZASSETMETADATA, 1, 1) = X'02'")?;
    let references = stmt
        .query_map([], |row| row.get::<_, Vec<u8>>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for bytes in references {
        let name = std::str::from_utf8(&bytes)?.trim_end_matches('\0');
        let relative = Path::new(name);
        if !safe_relative(relative)
            || !dest
                .join(".moments_SUPPORT/_EXTERNAL_DATA")
                .join(relative)
                .is_file()
        {
            missing_components.push(format!("external metadata: {name}"));
        }
    }
    let complete = missing_attachments.is_empty() && missing_components.is_empty();
    Ok(Manifest {
        created_at: Local::now().to_rfc3339(),
        source: source.display().to_string(),
        database: "moments.sqlite",
        files_copied,
        files_cloned,
        missing_components,
        missing_attachments,
        external_files,
        complete,
    })
}

pub(crate) fn snapshot_database(source: &Path, database: &Path) -> Result<()> {
    let src = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .with_context(|| format!("cannot read {}", source.display()))?;
    src.busy_timeout(Duration::from_secs(10))?;
    let mut dst = Connection::open(database)?;
    Backup::new(&src, &mut dst)?.run_to_completion(100, Duration::from_millis(10), None)?;
    let integrity: String = dst.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    ensure!(
        integrity == "ok",
        "database backup failed integrity check: {integrity}"
    );
    Ok(())
}

fn dst_query(database: &Path) -> Result<Vec<String>> {
    let db = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut stmt = db.prepare("SELECT DISTINCT ZFILEPATH FROM ZJOURNALENTRYASSETFILEATTACHMENTMO WHERE ZFILEPATH IS NOT NULL AND ZFILEPATH <> ''")?;
    Ok(stmt
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?)
}

fn safe_relative(path: &Path) -> bool {
    path.components()
        .all(|part| matches!(part, std::path::Component::Normal(_)))
}

fn copy_tree(from: &Path, to: &Path, count: &mut usize, cloned: &mut usize) -> Result<()> {
    ensure!(
        fs::symlink_metadata(from)?.file_type().is_dir(),
        "backup source is not a directory: {}",
        from.display()
    );
    fs::create_dir(to)?;
    private(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let path = entry.path();
        let target = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&path, &target, count, cloned)?;
        } else if kind.is_file() {
            *cloned += usize::from(clone_or_copy(&path, &target)?);
            private(&target)?;
            *count += 1;
        } else {
            anyhow::bail!(
                "unsupported link or special file in backup source: {}",
                path.display()
            );
        }
    }
    Ok(())
}

pub(crate) fn clone_or_copy(from: &Path, to: &Path) -> Result<bool> {
    #[cfg(target_os = "macos")]
    {
        let src = CString::new(from.as_os_str().as_bytes())?;
        let dst = CString::new(to.as_os_str().as_bytes())?;
        if unsafe { libc::clonefile(src.as_ptr(), dst.as_ptr(), 0) } == 0 {
            return Ok(true);
        }
        // clonefile may leave a destination behind on error. This target is new.
        if to.exists() {
            fs::remove_file(to)?;
        }
    }
    fs::copy(from, to).with_context(|| format!("cannot copy {}", from.display()))?;
    Ok(false)
}

pub(crate) fn private(path: &Path) -> Result<()> {
    let mode = if path.is_dir() { 0o700 } else { 0o600 };
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    Ok(())
}
