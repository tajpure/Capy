use super::*;
const KEYCHAIN_SERVICE: &str = "com.capy.db";
const SQLITE_PLAINTEXT_HEADER: &[u8; 16] = b"SQLite format 3\0";

/// Enforce owner-only (`0600`) permissions on `capy.db` and its WAL/SHM sidecar files.
pub fn enforce_db_file_perms(db_path: &Path) {
    set_private_file_perms(db_path);
    let base = db_path.as_os_str().to_os_string();
    let mut wal = base.clone();
    wal.push("-wal");
    let wal_path = PathBuf::from(wal);
    if wal_path.exists() {
        set_private_file_perms(&wal_path);
    }
    let mut shm = base;
    shm.push("-shm");
    let shm_path = PathBuf::from(shm);
    if shm_path.exists() {
        set_private_file_perms(&shm_path);
    }
}

/// Returns `true` if `path` exists and begins with the unencrypted SQLite 3 magic header.
pub fn is_plaintext_sqlite_file(path: &Path) -> bool {
    let Ok(mut f) = fs::File::open(path) else {
        return false;
    };
    let mut header = [0u8; 16];
    matches!(f.read_exact(&mut header), Ok(())) && &header == SQLITE_PLAINTEXT_HEADER
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn keychain_account_for_db(db_path: &Path) -> String {
    let default_db =
        dirs::home_dir().map(|h| h.join(".local").join("share").join("capy").join("capy.db"));
    let norm = |p: &Path| -> PathBuf {
        fs::canonicalize(p).unwrap_or_else(|_| {
            if let (Some(parent), Some(name)) = (p.parent(), p.file_name()) {
                if let Ok(canon_parent) = fs::canonicalize(parent) {
                    return canon_parent.join(name);
                }
            }
            p.to_path_buf()
        })
    };
    let norm_path = norm(db_path);
    if let Some(def) = default_db {
        if norm_path == norm(&def) {
            return "default".to_string();
        }
    }
    format!(
        "path-{:016x}",
        fnv1a_64(norm_path.to_string_lossy().as_bytes())
    )
}

/// Keychain account name that stores the encryption key for `db_path`.
/// Compute it before deleting the database so path normalization still works.
pub fn db_key_account(db_path: &Path) -> String {
    keychain_account_for_db(db_path)
}

/// Remove the database encryption key from the macOS Keychain.
/// Returns `Ok(true)` if a key was deleted and `Ok(false)` if none existed.
pub fn delete_db_key(account: &str) -> Result<bool> {
    crate::bridge::MacOSCaptureProvider::delete_db_key(KEYCHAIN_SERVICE, account)
}

fn resolve_sibling_binary() -> Option<PathBuf> {
    let cur = std::env::current_exe().ok()?;
    let dir = cur.parent()?;
    let name = cur.file_name()?.to_string_lossy();
    if name == "capy" {
        if let Ok(app) = crate::macos_apps::locate_daemon_app() {
            let bundled = app.join("Contents/MacOS/capyd");
            if bundled.exists() {
                return Some(bundled);
            }
        }
        let candidate = dir.join("capyd");
        return candidate.exists().then_some(candidate);
    }
    if name == "capyd" {
        if dir.file_name().and_then(|s| s.to_str()) == Some("MacOS") {
            if let Some(bundle_parent) = dir
                .parent()
                .and_then(|p| p.parent())
                .and_then(|p| p.parent())
            {
                let sibling = bundle_parent.join("capy");
                if sibling.exists() {
                    return Some(sibling);
                }
                if let Some(prefix) = bundle_parent.parent() {
                    let brew_bin = prefix.join("bin/capy");
                    if brew_bin.exists() {
                        return Some(brew_bin);
                    }
                }
            }
        }
        let candidate = dir.join("capy");
        return candidate.exists().then_some(candidate);
    }
    None
}

fn validate_key_hex(key_hex: &str) -> Result<String> {
    let trimmed = key_hex.trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(anyhow!(
            "Invalid Capy database encryption key: expected 64 hexadecimal characters (256-bit key)"
        ));
    }
    Ok(trimmed.to_ascii_lowercase())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyAccess {
    CreateIfMissing,
    Read,
    ReadSilently,
}

fn resolve_db_key_hex(db_path: &Path, access: KeyAccess) -> Result<String> {
    if let Ok(env_key) = std::env::var("CAPY_DB_KEY") {
        if !env_key.trim().is_empty() {
            return validate_key_hex(&env_key);
        }
    }
    let account = keychain_account_for_db(db_path);
    let sibling = resolve_sibling_binary();
    let key = crate::bridge::MacOSCaptureProvider::db_key(
        KEYCHAIN_SERVICE,
        &account,
        sibling.as_deref(),
        access == KeyAccess::CreateIfMissing,
        access != KeyAccess::ReadSilently,
    )
    .with_context(|| {
        format!(
            "Failed to unlock Capy database key from macOS Keychain (service={}, account={})",
            KEYCHAIN_SERVICE, account
        )
    })?;
    validate_key_hex(&key)
}

fn sidecar_path(db_path: &Path, suffix: &str) -> PathBuf {
    let mut os = db_path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

/// Atomically migrate an existing unencrypted SQLite database to SQLCipher AES-256.
fn migrate_plaintext_db_if_needed(path: &Path, key_hex: &str) -> Result<bool> {
    if !is_plaintext_sqlite_file(path) {
        return Ok(false);
    }

    let tmp_enc = path.with_extension(format!("db.enc.{}.tmp", std::process::id()));
    let _ = fs::remove_file(&tmp_enc);
    let _ = fs::remove_file(sidecar_path(&tmp_enc, "-wal"));
    let _ = fs::remove_file(sidecar_path(&tmp_enc, "-shm"));

    {
        let plain_conn = Connection::open(path).with_context(|| {
            format!(
                "Failed to open legacy plaintext database at {}",
                path.display()
            )
        })?;
        plain_conn
            .execute_batch("PRAGMA busy_timeout = 5000; PRAGMA wal_checkpoint(TRUNCATE);")
            .context(
                "Failed to checkpoint legacy plaintext database before encryption migration",
            )?;

        let escaped_tmp = tmp_enc.to_string_lossy().replace('\'', "''");
        let attach_sql = format!(
            "ATTACH DATABASE '{}' AS encrypted KEY \"x'{}'\";",
            escaped_tmp, key_hex
        );
        plain_conn
            .execute_batch(&attach_sql)
            .context("Failed to attach temporary SQLCipher database for migration")?;

        let export_res: Result<()> = plain_conn
            .query_row("SELECT sqlcipher_export('encrypted')", [], |_| Ok(()))
            .map_err(|e| anyhow!("sqlcipher_export failed during DB migration: {}", e));

        let _ = plain_conn.execute_batch("DETACH DATABASE encrypted;");

        if let Err(e) = export_res {
            let _ = fs::remove_file(&tmp_enc);
            let _ = fs::remove_file(sidecar_path(&tmp_enc, "-wal"));
            let _ = fs::remove_file(sidecar_path(&tmp_enc, "-shm"));
            return Err(e);
        }
    }

    set_private_file_perms(&tmp_enc);
    let _ = fs::remove_file(sidecar_path(&tmp_enc, "-wal"));
    let _ = fs::remove_file(sidecar_path(&tmp_enc, "-shm"));
    let _ = fs::remove_file(sidecar_path(path, "-wal"));
    let _ = fs::remove_file(sidecar_path(path, "-shm"));

    fs::rename(&tmp_enc, path).with_context(|| {
        format!(
            "Failed to atomically replace plaintext DB {} with encrypted DB",
            path.display()
        )
    })?;
    enforce_db_file_perms(path);
    Ok(true)
}

impl CapyDb {
    pub fn open(path: &Path) -> Result<Self> {
        let key_hex = resolve_db_key_hex(path, KeyAccess::CreateIfMissing)?;
        Self::open_with_key(path, &key_hex)
    }

    /// Preview against the current schema without creating or migrating the live database.
    pub fn open_preview(path: &Path) -> Result<Self> {
        if path.try_exists()? {
            return Self::open_read_only(path);
        }
        Self::in_memory(path)
    }

    /// An isolated sample workspace. No lookup of the user's database or key.
    pub fn in_memory(path: &Path) -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch("PRAGMA temp_store = MEMORY;")?;
        let db = Self {
            media_keys: None,
            conn,
            db_path: path.to_owned(),
            synonym_groups: crate::config::default_synonym_groups(),
            anchors: Default::default(),
        };
        db.init_schema()?;
        Ok(db)
    }

    /// Readers must never initialize storage, migrate the schema or replace a missing key.
    pub fn open_read_only(path: &Path) -> Result<Self> {
        Self::open_reader(path, KeyAccess::Read)
    }

    /// Agent requests must never trigger a macOS password dialog.
    pub fn open_mcp_reader(path: &Path) -> Result<Self> {
        Self::open_reader(path, KeyAccess::ReadSilently)
    }

    fn open_reader(path: &Path, access: KeyAccess) -> Result<Self> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .context(
                "Cannot open existing Capy database. Run capy status to check initialization",
            )?;
        let mut media_keys = None;
        if !is_plaintext_sqlite_file(path) {
            let key = resolve_db_key_hex(path, access)?;
            media_keys = media::MediaKeys::derive(&key)?;
            conn.execute_batch(&format!("PRAGMA key = \"x'{key}'\";"))?;
        }
        conn.execute_batch("PRAGMA temp_store = MEMORY;")?;
        // SQLCipher verifies the key on first read. Don't cache a failed unlock.
        conn.prepare("SELECT id FROM sessions LIMIT 0").context(
            "Cannot read Capy sessions. Check the database key and schema with capy status",
        )?;
        Ok(Self {
            media_keys,
            conn,
            db_path: path.to_owned(),
            synonym_groups: crate::config::default_synonym_groups(),
            anchors: Default::default(),
        })
    }

    pub fn open_with_key(path: &Path, key_hex: &str) -> Result<Self> {
        let key_hex = validate_key_hex(key_hex)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("Failed to create parent dir for DB {}", path.display())
            })?;
            set_private_dir_perms(parent);
        }

        let migrated = migrate_plaintext_db_if_needed(path, &key_hex)?;

        let conn = Connection::open(path)
            .with_context(|| format!("Failed to open SQLCipher database at {}", path.display()))?;
        enforce_db_file_perms(path);

        conn.execute_batch(&format!("PRAGMA key = \"x'{}'\";", key_hex))
            .context("Failed to apply SQLCipher encryption key")?;

        // Verify key immediately (SQLCipher defers key check until first page read)
        let _: i64 = conn
            .query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get(0))
            .with_context(|| {
                format!(
                    "Failed to decrypt Capy database at {} (invalid key or corrupted header)",
                    path.display()
                )
            })?;

        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA secure_delete = ON;
             PRAGMA busy_timeout = 5000;",
        )
        .context("Failed to configure SQLite pragmas")?;

        let mut db = Self {
            media_keys: media::MediaKeys::derive(&key_hex)?,
            conn,
            db_path: path.to_path_buf(),
            synonym_groups: crate::config::default_synonym_groups(),
            anchors: Default::default(),
        };
        db.init_schema()?;
        db.migrate_frames()?;
        if migrated {
            let _ = db
                .conn
                .execute_batch("INSERT INTO sessions_fts(sessions_fts) VALUES ('rebuild');");
        }
        enforce_db_file_perms(path);
        Ok(db)
    }

    pub(super) fn init_schema(&self) -> Result<()> {
        self.conn
            .execute_batch(
                "-- 1. Permanent immutable sessions table (Direction A single source of truth)
                CREATE TABLE IF NOT EXISTS sessions (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    source_type TEXT NOT NULL DEFAULT 'screen',
                    app_bundle_id TEXT NOT NULL,
                    app_name TEXT NOT NULL,
                    window_title TEXT,
                    url TEXT,
                    context_anchor TEXT,
                    content TEXT NOT NULL,
                    token_estimate INTEGER NOT NULL,
                    started_at INTEGER NOT NULL,
                    ended_at INTEGER NOT NULL
                );

                -- 2. Full-text search virtual table (trigram tokenizer for CJK + English substrings)
                CREATE VIRTUAL TABLE IF NOT EXISTS sessions_fts USING fts5(
                    content,
                    window_title,
                    url,
                    content='sessions',
                    content_rowid='id',
                    tokenize='trigram'
                );

                -- Keep FTS5 index atomically synced with sessions inserts, updates, and burns
                CREATE TRIGGER IF NOT EXISTS sessions_ai AFTER INSERT ON sessions BEGIN
                    INSERT INTO sessions_fts(rowid, content, window_title, url)
                    VALUES (new.id, new.content, new.window_title, new.url);
                END;

                CREATE TRIGGER IF NOT EXISTS sessions_ad AFTER DELETE ON sessions BEGIN
                    INSERT INTO sessions_fts(sessions_fts, rowid, content, window_title, url)
                    VALUES ('delete', old.id, old.content, old.window_title, old.url);
                END;

                CREATE TRIGGER IF NOT EXISTS sessions_au AFTER UPDATE ON sessions BEGIN
                    INSERT INTO sessions_fts(sessions_fts, rowid, content, window_title, url)
                    VALUES ('delete', old.id, old.content, old.window_title, old.url);
                    INSERT INTO sessions_fts(rowid, content, window_title, url)
                    VALUES (new.id, new.content, new.window_title, new.url);
                END;

                -- 3. Short-term visual frames & zstd-compressed OCR bounding boxes (7-day auto-wipe)
                CREATE TABLE IF NOT EXISTS frames (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    session_id INTEGER REFERENCES sessions(id) ON DELETE SET NULL,
                    video_chunk_path TEXT NOT NULL,
                    frame_offset_ms INTEGER NOT NULL,
                    ocr_boxes_zstd BLOB,
                    captured_at INTEGER NOT NULL
                );

                -- 4. Derived desktop topics layer (Direction B read-only derived view)
                CREATE TABLE IF NOT EXISTS topics (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    title TEXT NOT NULL UNIQUE,
                    summary TEXT,
                    status TEXT NOT NULL DEFAULT 'active',
                    updated_at INTEGER NOT NULL
                );

                CREATE TABLE IF NOT EXISTS session_topics (
                    session_id INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
                    topic_id INTEGER NOT NULL REFERENCES topics(id) ON DELETE CASCADE,
                    assign_source TEXT NOT NULL,
                    PRIMARY KEY (session_id, topic_id)
                );

                CREATE INDEX IF NOT EXISTS idx_sessions_end ON sessions(ended_at);
                CREATE INDEX IF NOT EXISTS idx_sessions_time ON sessions(started_at, ended_at);
                CREATE INDEX IF NOT EXISTS idx_sessions_duration ON sessions(ended_at - started_at);
                CREATE INDEX IF NOT EXISTS idx_frames_captured ON frames(captured_at);
                CREATE INDEX IF NOT EXISTS idx_session_topics_topic ON session_topics(topic_id);",
            )
            .context("Failed to initialize Capy SQLite + FTS5 schema")?;
        search_index::init(&self.conn)
    }
}
