//! Capy-managed frames are encrypted before their first write. Keep existing paths
//! so retention, indexes and interrupted migrations need no dual database/file commit.
use super::*;
use anyhow::ensure;
use media::{read_bounded, MediaKeys, IMAGE as MAGIC};
use std::os::unix::fs::MetadataExt;

fn transform(key: Option<&MediaKeys>, path: &Path, bytes: &[u8], seal: bool) -> Result<Vec<u8>> {
    media::transform(MAGIC, key, path, bytes, seal)
}

pub(super) fn write_frame(key: Option<&MediaKeys>, path: &Path, data: &[u8]) -> Result<()> {
    let sealed = transform(key, path, data, true)?;
    write_new_file(path, &sealed)
}

impl CapyDb {
    pub(crate) fn save_snapshot(&self, path: &Path, data: &[u8]) -> Result<()> {
        let chunks = self.db_path.with_file_name("chunks");
        let day = path.parent().context("Missing frame directory")?;
        ensure!(day.parent() == Some(&chunks), "Invalid frame directory");
        private_directory(&chunks)?;
        private_directory(day)?;
        write_frame(self.media_keys.as_ref(), path, data)
    }

    pub(super) fn read_snapshot(&self, path: &Path) -> Result<Vec<u8>> {
        ensure!(
            cleanup::owned_file(path, &self.db_path.with_file_name("chunks"))?,
            "Missing or unmanaged screenshot"
        );
        transform(self.media_keys.as_ref(), path, &read_bounded(path)?, false)
    }

    /// Only accepts an existing frame ID. Callers cannot supply arbitrary file paths.
    pub fn frame_bytes(&self, frame_id: i64) -> Result<Vec<u8>> {
        let path: String = self.conn.query_row(
            "SELECT video_chunk_path FROM frames WHERE id=?",
            [frame_id],
            |row| row.get(0),
        )?;
        self.read_snapshot(Path::new(&path))
    }

    // Take the SQLite writer lock before replacing any files. A crash before commit
    // leaves individually sealed files at their old names. On retry we verify these
    // instead of re-encrypting them. The marker is only committed after all succeed.
    pub(super) fn migrate_frames(&mut self) -> Result<()> {
        let pid_file = self.db_path.with_file_name("capyd.pid");
        // An old daemon may keep writing plaintext until it is restarted. In that
        // case do another pass on the first open after that process exits.
        let pid = fs::read_to_string(pid_file)
            .ok()
            .and_then(|s| s.trim().parse::<i64>().ok());
        let complete = |conn: &Connection| -> Result<bool> {
            let exists: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='capy_frames_v1')",
                [], |r| r.get(0)
            )?;
            if !exists {
                return Ok(false);
            }
            let previous: Option<i64> =
                conn.query_row("SELECT previous_writer FROM capy_frames_v1", [], |r| {
                    r.get(0)
                })?;
            Ok(previous.is_none() || previous == pid)
        };
        if complete(&self.conn)? {
            return Ok(());
        }
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if complete(&tx)? {
            return Ok(());
        }
        let root = self.db_path.with_file_name("chunks");
        ensure!(!root.is_symlink(), "Refusing symlink screenshot directory");
        let mut paths = BTreeSet::new();
        {
            let mut stmt = tx.prepare(
                "SELECT DISTINCT video_chunk_path FROM frames WHERE video_chunk_path<>''",
            )?;
            for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
                let path = PathBuf::from(row?);
                if cleanup::owned_file(&path, &root)? {
                    paths.insert(path);
                }
            }
        }
        // Older daemons also left unindexed captures after an interrupted flush.
        if root.try_exists()? {
            collect_images(&root, &mut paths)?;
        }
        for path in paths {
            migrate_one(self.media_keys.as_ref(), &path)
                .with_context(|| format!("Could not encrypt screenshot {}", path.display()))?;
        }
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS capy_frames_v1 (previous_writer INTEGER);
             DELETE FROM capy_frames_v1;",
        )?;
        tx.execute("INSERT INTO capy_frames_v1 VALUES(?)", [pid])?;
        tx.commit()?;
        Ok(())
    }
}

fn collect_images(dir: &Path, paths: &mut BTreeSet<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() {
            collect_images(&path, paths)?;
        } else if kind.is_file() {
            let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
            if matches!(
                ext.to_ascii_lowercase().as_str(),
                "heic" | "heif" | "jpg" | "jpeg" | "png" | "webp"
            ) {
                paths.insert(path);
            }
        }
    }
    Ok(())
}

fn migrate_one(key: Option<&MediaKeys>, path: &Path) -> Result<()> {
    let old = fs::symlink_metadata(path)?;
    ensure!(
        old.is_file() && old.nlink() == 1,
        "Refusing linked screenshot"
    );
    let data = read_bounded(path)?;
    if data.starts_with(b"CAPYIMG") {
        transform(key, path, &data, false)?;
        return Ok(());
    }
    let encrypted = transform(key, path, &data, true)?;
    let tmp = path.with_file_name(format!(
        ".capy-frame-{}-{}.tmp",
        std::process::id(),
        Local::now().timestamp_micros()
    ));
    write_new_file(&tmp, &encrypted)?;
    let result = (|| {
        let checked = transform(key, path, &read_bounded(&tmp)?, false)?;
        ensure!(checked == data, "Screenshot migration verification failed");
        let current = fs::symlink_metadata(path)?;
        ensure!(
            current.ino() == old.ino()
                && current.dev() == old.dev()
                && current.len() == old.len()
                && current.mtime() == old.mtime()
                && current.mtime_nsec() == old.mtime_nsec(),
            "Screenshot changed during migration"
        );
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn frame_authentication_covers_name_key_and_contents() -> Result<()> {
        let key = MediaKeys::derive(&"13".repeat(32))?;
        let wrong = MediaKeys::derive(&"21".repeat(32))?;
        let name = Path::new("frame_1.heic");
        let bytes = b"raw screenshot";
        let seal = || transform(key.as_ref(), name, bytes, true);
        let mut sealed = seal()?;
        assert_eq!(&sealed[..8], MAGIC);
        assert_ne!(&sealed[8..20], &seal()?[8..20]);
        assert_eq!(transform(key.as_ref(), name, &sealed, false)?, bytes);
        assert!(transform(wrong.as_ref(), name, &sealed, false).is_err());
        assert!(transform(key.as_ref(), Path::new("other.heic"), &sealed, false).is_err());
        assert!(transform(key.as_ref(), name, bytes, false).is_err());
        assert!(transform(key.as_ref(), name, &sealed[..20], false).is_err());
        for i in [0, 7, 8, 20, sealed.len() - 1] {
            sealed[i] ^= 1;
            assert!(transform(key.as_ref(), name, &sealed, false).is_err());
            sealed[i] ^= 1;
        }
        Ok(())
    }

    #[test]
    fn migration_retries_after_interruption_and_skips_symlinks() -> Result<()> {
        let dir = std::env::temp_dir().join(format!(
            "capy-migrate-{}-{}",
            std::process::id(),
            Local::now().timestamp_micros()
        ));
        let db_path = dir.join("capy.db");
        let root = dir.join("chunks/day");
        fs::create_dir_all(&root)?;
        let first = root.join("a.heic");
        let second = root.join("b.png");
        let target = dir.join("outside.jpg");
        fs::write(&first, b"one")?;
        fs::write(&second, b"CAPYIMG\x01invalid")?;
        fs::write(&target, b"private")?;
        std::os::unix::fs::symlink(&target, root.join("link.jpg"))?;
        let open = || CapyDb::open_with_key(&db_path, &"1a".repeat(32));
        assert!(open().is_err());
        let once = fs::read(&first)?;
        assert!(once.starts_with(MAGIC));
        assert_eq!(fs::read(&second)?, b"CAPYIMG\x01invalid");
        fs::write(&second, b"two")?;
        fs::write(dir.join("capyd.pid"), "1234")?;
        let db = open()?;
        assert_eq!(db.read_snapshot(&first)?, b"one");
        assert_eq!(db.read_snapshot(&second)?, b"two");
        assert_eq!(fs::metadata(&second)?.permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::read(&target)?, b"private");
        assert!(db.read_snapshot(&target).is_err());
        drop(db);
        let late = root.join("late.heic");
        fs::write(&late, b"late")?;
        fs::remove_file(dir.join("capyd.pid"))?;
        assert_eq!(open()?.read_snapshot(&late)?, b"late");
        assert_eq!(fs::read(&first)?, once);
        assert_eq!(fs::read_dir(&root)?.count(), 4);
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
