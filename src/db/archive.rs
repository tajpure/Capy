//! A portable, versioned SQLite archive. SQLCipher protects the entire file when
//! a password is supplied. The live database key is never serialized.
use super::restore::Assets;
use super::*;
use crate::config::{CapyConfig, CapyPaths};
use anyhow::ensure;
use rusqlite::OpenFlags;
use std::collections::{BTreeMap, HashSet};

#[derive(Serialize, Deserialize)]
pub(super) struct Topic {
    pub title: String,
    pub summary: Option<String>,
    pub status: String,
    pub updated: i64,
}
#[derive(Serialize, Deserialize)]
pub(super) struct Snapshot {
    version: u32,
    app_version: String,
    created: i64,
    config: String,
    sessions: Vec<ExportSession>,
    pub orphan_frames: Vec<ExportFrame>,
    pub topics: Vec<Topic>,
    pub links: Vec<(i64, String, String)>,
    hashes: BTreeMap<String, Vec<u8>>,
}

#[derive(Serialize, Debug)]
pub struct ArchiveReport {
    pub path: PathBuf,
    pub encrypted: bool,
    pub sessions: usize,
    pub frames: usize,
    pub topics: usize,
    pub files: usize,
    pub verified: bool,
}

fn digest(data: &[u8]) -> Result<Vec<u8>> {
    let mut out = vec![0u8; 32];
    #[cfg(target_os = "macos")]
    {
        extern "C" {
            fn CC_SHA256(bytes: *const u8, len: u32, out: *mut u8) -> *mut u8;
        }
        // CommonCrypto writes exactly 32 bytes. Reject input exceeding CC_LONG.
        let len = u32::try_from(data.len())?;
        ensure!(
            !unsafe { CC_SHA256(data.as_ptr(), len, out.as_mut_ptr()) }.is_null(),
            "SHA-256 failed"
        );
    }
    #[cfg(not(target_os = "macos"))]
    {
        #[link(name = "crypto")]
        extern "C" {
            fn SHA256(bytes: *const u8, len: usize, out: *mut u8) -> *mut u8;
        }
        // Same OpenSSL used by SQLCipher on non-Apple test hosts.
        ensure!(
            !unsafe { SHA256(data.as_ptr(), data.len(), out.as_mut_ptr()) }.is_null(),
            "SHA-256 failed"
        );
    }
    Ok(out)
}

fn open(path: &Path, password: Option<&str>, write: bool) -> Result<Connection> {
    let flags = if write {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let conn = Connection::open_with_flags(path, flags)?;
    if let Some(pass) = password {
        ensure!(!pass.trim().is_empty(), "Empty backup password");
        conn.pragma_update(None, "key", format!("capy-archive-v1:{pass}"))?;
        let _: String = conn
            .query_row("PRAGMA cipher_version", [], |r| r.get(0))
            .context("SQLCipher unavailable")?;
    }
    conn.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY;")?;
    Ok(conn)
}

pub(super) fn read_asset(conn: &Connection, key: &str) -> Result<Vec<u8>> {
    Ok(conn.query_row("SELECT data FROM assets WHERE name=?", [key], |r| r.get(0))?)
}

fn store_asset(
    db: &CapyDb,
    conn: &Connection,
    snap: &mut Snapshot,
    paths: &mut BTreeMap<PathBuf, String>,
    root: &Path,
    path: &str,
) -> Result<String> {
    let src = Path::new(path);
    ensure!(
        cleanup::owned_file(src, root)?,
        "Missing or unmanaged media file: {}",
        src.display()
    );
    let src = src.canonicalize()?;
    if let Some(name) = paths.get(&src) {
        return Ok(name.clone());
    }
    let ext = src
        .extension()
        .and_then(|e| e.to_str())
        .map(sanitize_filename)
        .unwrap_or_else(|| "bin".into());
    let key = format!("{}.{}", paths.len(), ext);
    let data = db.read_snapshot(&src)?;
    snap.hashes.insert(key.clone(), digest(&data)?);
    conn.execute("INSERT INTO assets VALUES(?,?)", params![key, data])?;
    paths.insert(src, key.clone());
    Ok(key)
}

fn collect<T>(
    conn: &Connection,
    sql: &str,
    read: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([], read)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

impl Snapshot {
    fn read(db: &CapyDb, config: &Path) -> Result<Self> {
        let conn = &db.conn;
        let config = if config.try_exists()? {
            fs::read_to_string(config)?
        } else {
            toml::to_string(&CapyConfig::default())?
        };
        let _: CapyConfig = toml::from_str(&config)?;
        Ok(Self{
            version:1,app_version:env!("CARGO_PKG_VERSION").into(),created:Local::now().timestamp(),config,
            sessions:db.query_export_sessions(&ExportFilter::default(),true)?,
            orphan_frames:collect(conn,"SELECT video_chunk_path,captured_at,frame_offset_ms,ocr_boxes_zstd FROM frames WHERE session_id IS NULL ORDER BY id",|r|Ok(ExportFrame{
                original_image_path:r.get(0)?,captured_at:r.get(1)?,frame_offset_ms:r.get(2)?,image_rel_path:None,
                ocr_boxes_zstd_b64:r.get::<_,Option<Vec<u8>>>(3)?.map(|v|encode_base64(&v)),
            }))?,
            topics:collect(conn,"SELECT title,summary,status,updated_at FROM topics",|r|Ok(Topic{title:r.get(0)?,summary:r.get(1)?,status:r.get(2)?,updated:r.get(3)?}))?,
            links:collect(conn,"SELECT session_id,title,assign_source FROM session_topics JOIN topics ON topics.id=topic_id",|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?,
            hashes:BTreeMap::new(),
        })
    }
    fn frames(&self) -> impl Iterator<Item = &ExportFrame> {
        self.sessions
            .iter()
            .flat_map(|s| s.frames.iter())
            .chain(&self.orphan_frames)
    }
    fn report(&self, path: &Path, encrypted: bool) -> ArchiveReport {
        ArchiveReport {
            path: path.to_owned(),
            encrypted,
            sessions: self.sessions.len(),
            frames: self.frames().count(),
            topics: self.topics.len(),
            files: self.hashes.len(),
            verified: true,
        }
    }
}

fn checked(path: &Path, password: Option<&str>) -> Result<(Connection, Snapshot)> {
    let conn = open(path, password, false)?;
    conn.execute_batch("BEGIN;")?;
    let status: String = conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .context("Invalid backup, wrong password or corrupt file")?;
    ensure!(status == "ok", "Archive integrity check failed: {status}");
    let (bytes, hash): (Vec<u8>, Vec<u8>) =
        conn.query_row("SELECT data,sha256 FROM manifest WHERE id=1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
    ensure!(digest(&bytes)? == hash, "Invalid backup manifest checksum");
    let snap: Snapshot = serde_json::from_slice(&bytes)?;
    ensure!(snap.version == 1, "Unsupported backup version");
    let _: CapyConfig = toml::from_str(&snap.config)?;
    let ids: HashSet<_> = snap.sessions.iter().map(|s| s.id).collect();
    let topics: HashSet<_> = snap.topics.iter().map(|t| &t.title).collect();
    ensure!(
        ids.len() == snap.sessions.len()
            && topics.len() == snap.topics.len()
            && snap
                .links
                .iter()
                .all(|(id, title, _)| ids.contains(id) && topics.contains(title)),
        "Invalid topic links or duplicate IDs"
    );
    for frame in snap.frames() {
        if let Some(key) = &frame.image_rel_path {
            ensure!(snap.hashes.contains_key(key), "Missing image record")
        }
        if let Some(blob) = &frame.ocr_boxes_zstd_b64 {
            decompress_ocr_boxes(&decode_base64(blob)?)?;
        }
    }
    let count: usize = conn.query_row("SELECT count(*) FROM assets", [], |r| r.get(0))?;
    ensure!(count == snap.hashes.len(), "Archive media count mismatch");
    for (key, hash) in &snap.hashes {
        ensure!(
            !key.is_empty()
                && sanitize_filename(key) == *key
                && digest(&read_asset(&conn, key)?)? == *hash,
            "Invalid media name or checksum: {key}"
        );
    }
    Ok((conn, snap))
}

pub fn verify(path: &Path, password: Option<&str>) -> Result<ArchiveReport> {
    let (_, snap) = checked(path, password)?;
    Ok(snap.report(path, password.is_some()))
}

impl CapyDb {
    pub fn backup(
        &self,
        paths: &CapyPaths,
        path: &Path,
        password: Option<&str>,
    ) -> Result<ArchiveReport> {
        ensure!(
            !path.try_exists()?,
            "Backup destination exists. Choose a new file."
        );
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        private_directory(parent)?;
        let parent = parent.canonicalize()?;
        if paths.chunks_dir.try_exists()? {
            ensure!(
                !parent.starts_with(paths.chunks_dir.canonicalize()?),
                "Do not store backups in media cache directories"
            );
        }
        let tmp = parent.join(format!(
            ".capy-{}-{}.tmp",
            std::process::id(),
            Local::now().timestamp_micros()
        ));
        create_private(&tmp)?;
        let result = (|| {
            let mut archive = open(&tmp, password, true)?;
            let tx = archive.transaction()?;
            tx.execute_batch("CREATE TABLE manifest(id INTEGER PRIMARY KEY,data BLOB NOT NULL,sha256 BLOB NOT NULL);
                CREATE TABLE assets(name TEXT PRIMARY KEY,data BLOB NOT NULL);")?;
            let view = self.conn.unchecked_transaction()?;
            let mut snap = Snapshot::read(self, &paths.config_file)?;
            let mut names = BTreeMap::new();
            let mut sessions = std::mem::take(&mut snap.sessions);
            let mut orphan = std::mem::take(&mut snap.orphan_frames);
            for f in sessions
                .iter_mut()
                .flat_map(|s| &mut s.frames)
                .chain(&mut orphan)
            {
                if !f.original_image_path.is_empty() {
                    f.image_rel_path = Some(store_asset(
                        self,
                        &tx,
                        &mut snap,
                        &mut names,
                        &paths.chunks_dir,
                        &f.original_image_path,
                    )?);
                }
            }
            snap.sessions = sessions;
            snap.orphan_frames = orphan;
            view.commit()?;
            let data = serde_json::to_vec(&snap)?;
            tx.execute(
                "INSERT INTO manifest VALUES(1,?,?)",
                params![data, digest(&data)?],
            )?;
            tx.commit()?;
            drop(archive);
            drop(data);
            drop(snap);
            let mut report = verify(&tmp, password)?;
            // Atomic publication without overwriting an existing user file.
            fs::hard_link(&tmp, path)?;
            report.path = path.to_owned();
            Ok(report)
        })();
        let _ = fs::remove_file(tmp);
        result
    }

    pub fn restore(
        &mut self,
        paths: &CapyPaths,
        path: &Path,
        password: Option<&str>,
        opts: &ImportOptions,
        restore_config: bool,
    ) -> Result<ImportReport> {
        VerifiedArchive::open(path, password)?.restore(self, paths, opts, restore_config)
    }
}

/// Keep the verified read transaction open so the restore sees the same bytes
/// even if the file is replaced while waiting for the daemon to flush.
pub struct VerifiedArchive {
    path: PathBuf,
    conn: Connection,
    snapshot: Snapshot,
}

impl VerifiedArchive {
    pub fn open(path: &Path, password: Option<&str>) -> Result<Self> {
        let (conn, snapshot) = checked(path, password)?;
        Ok(Self {
            path: path.to_owned(),
            conn,
            snapshot,
        })
    }

    pub fn restore(
        self,
        db: &mut CapyDb,
        paths: &CapyPaths,
        opts: &ImportOptions,
        restore_config: bool,
    ) -> Result<ImportReport> {
        let snap = self.snapshot;
        if restore_config {
            CapyConfig::parse(&snap.config, &self.path)
                .context("Cannot restore invalid backup configuration")?;
        }
        let mut report = db.merge_records(
            &self.path,
            &paths.chunks_dir,
            opts,
            &snap.sessions,
            Some(&snap),
            Assets::Archive(&self.conn),
        )?;
        if restore_config && !opts.dry_run {
            crate::config::ConfigWrite::acquire(&paths.config_file)
                .and_then(|guard| guard.publish(snap.config.as_bytes()))
                .context("Records restored, configuration replacement failed")?;
            report.config_restored = true;
        }
        Ok(report)
    }
}
