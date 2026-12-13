//! FTS5 trigram cannot match one- or two-character substrings. Store non-ASCII
//! unigrams and adjacent pairs as separate tokens, without storing a second body.
//! LIKE still checks the original fields, so this index only narrows candidates.
use super::*;

fn installed(conn: &Connection) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='sessions_short' AND type='table')",
        [],
        |r| r.get(0),
    )?)
}

pub(super) fn has_anchor_index(conn: &Connection) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='anchors_fts' AND type='table')",
        [],
        |r| r.get(0),
    )?)
}

// The original trigram table excludes context_anchor. Add a small companion
// index without rebuilding or changing the existing search result set.
fn init_anchors(conn: &Connection) -> Result<()> {
    if has_anchor_index(conn)? {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS anchors_fts USING fts5(
            context_anchor, content='sessions', content_rowid='id', tokenize='trigram'
        );
        CREATE TRIGGER IF NOT EXISTS anchor_ai AFTER INSERT ON sessions BEGIN
            INSERT INTO anchors_fts(rowid,context_anchor) VALUES(new.id,new.context_anchor);
        END;
        CREATE TRIGGER IF NOT EXISTS anchor_ad AFTER DELETE ON sessions BEGIN
            INSERT INTO anchors_fts(anchors_fts,rowid,context_anchor)
            VALUES('delete',old.id,old.context_anchor);
        END;
        CREATE TRIGGER IF NOT EXISTS anchor_au AFTER UPDATE OF context_anchor,id ON sessions BEGIN
            INSERT INTO anchors_fts(anchors_fts,rowid,context_anchor)
            VALUES('delete',old.id,old.context_anchor);
            INSERT INTO anchors_fts(rowid,context_anchor) VALUES(new.id,new.context_anchor);
        END;
        INSERT INTO anchors_fts(anchors_fts) VALUES('rebuild');",
    )?;
    tx.commit()?;
    Ok(())
}

/// Long reference numbers often share boilerplate prefixes. Intersect a
/// short run of digits first and verify the entire literal in the original
/// column. Never shorten a term without that second check.
fn numeric_probe(term: &str) -> Option<&str> {
    let digits = term
        .split(|c: char| !c.is_ascii_digit())
        .max_by_key(|d| d.len())?;
    (digits.len() >= 5).then(|| &digits[digits.len() - 5..])
}

fn phrase(term: &str) -> String {
    format!("\"{}\"", term.replace('"', "\"\""))
}

pub(super) fn source_probe(term: &str) -> String {
    phrase(numeric_probe(term).unwrap_or(term))
}

pub(super) fn init(conn: &Connection) -> Result<()> {
    init_anchors(conn)?;
    if installed(conn)? {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    // Publish the index, triggers and backfill together. Older writers need no
    // custom SQL functions. Their unindexed rows are always searched as well.
    tx.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS sessions_short USING fts5(
             grams, tokenize='ascii', detail=none, content='', contentless_delete=1
         );
         CREATE TABLE IF NOT EXISTS short_pending(id INTEGER PRIMARY KEY);
         CREATE TRIGGER IF NOT EXISTS short_ai AFTER INSERT ON sessions BEGIN
             INSERT INTO short_pending VALUES(new.id);
         END;
         CREATE TRIGGER IF NOT EXISTS short_ad AFTER DELETE ON sessions BEGIN
             DELETE FROM sessions_short WHERE rowid=old.id;
             DELETE FROM short_pending WHERE id=old.id;
         END;
         CREATE TRIGGER IF NOT EXISTS short_au AFTER UPDATE ON sessions BEGIN
             DELETE FROM sessions_short WHERE rowid=old.id;
             DELETE FROM short_pending WHERE id=old.id;
             INSERT INTO short_pending VALUES(new.id);
         END;",
    )?;
    rebuild(&tx)?;
    tx.commit()?;
    Ok(())
}

pub(super) fn rebuild(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "INSERT INTO sessions_short(sessions_short) VALUES('delete-all');
         INSERT OR IGNORE INTO short_pending SELECT id FROM sessions;",
    )?;
    flush(tx)
}

pub(super) fn flush(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    let mut read = tx.prepare_cached(
        "SELECT s.id, s.content, s.window_title, s.url, s.context_anchor
         FROM short_pending p CROSS JOIN sessions s ON s.id=p.id",
    )?;
    let mut insert = tx.prepare_cached("INSERT INTO sessions_short(rowid, grams) VALUES(?, ?)")?;
    let mut rows = read.query([])?;
    let mut grams = String::new();
    while let Some(row) = rows.next()? {
        grams.clear();
        for i in 1..=4 {
            let mut prev = None;
            for ch in row.get_ref(i)?.as_str_or_null()?.unwrap_or("").chars() {
                if ch.is_ascii() {
                    prev = None;
                    continue;
                }
                // The ASCII tokenizer treats every non-ASCII character as a
                // token character, including punctuation. Never cross fields.
                grams.push(ch);
                grams.push(' ');
                if let Some(left) = prev {
                    grams.push(left);
                    grams.push(ch);
                    grams.push(' ');
                }
                prev = Some(ch);
            }
        }
        if !grams.is_empty() {
            insert.execute(params![row.get::<_, i64>(0)?, grams])?;
        }
    }
    tx.execute("DELETE FROM short_pending", [])?;
    Ok(())
}

pub(super) enum Order {
    Start,
    End,
}

/// Keep the same candidate order, filters and per-term limits for search and
/// resume. Substitutions in SQL are fixed clauses only. Bind all user data.
pub(super) fn candidates(
    conn: &Connection,
    term: &str,
    since: i64,
    app_like: Option<&str>,
    limit: i64,
    order: Order,
) -> Result<Vec<SessionRecord>> {
    let time = match order {
        Order::Start => "started_at",
        Order::End => "ended_at",
    };
    let short = term.chars().count() < 3;
    let like = r"(s.content LIKE ?3 ESCAPE '\' OR s.window_title LIKE ?3 ESCAPE '\'
                  OR s.url LIKE ?3 ESCAPE '\' OR s.context_anchor LIKE ?3 ESCAPE '\')";
    let query = |source: &str, predicate: &str, needle: &str, grams: Option<&str>| {
        let sql = format!(
            r"SELECT s.id, s.source_type, s.app_bundle_id, s.app_name, s.window_title, s.url,
                     s.context_anchor, s.content, s.token_estimate, s.started_at, s.ended_at
              FROM {source}
              WHERE s.ended_at >= ?1
                AND (?2 IS NULL OR lower(s.app_name) LIKE ?2 ESCAPE '\' OR lower(s.app_bundle_id) LIKE ?2 ESCAPE '\')
                AND {predicate}
              ORDER BY s.{time} DESC LIMIT ?4"
        );
        let mut stmt = conn.prepare_cached(&sql)?;
        let rows = if let Some(grams) = grams {
            stmt.query_map(
                params![since, app_like, needle, limit, grams],
                map_session_row,
            )?
        } else {
            stmt.query_map(params![since, app_like, needle, limit], map_session_row)?
        };
        rows.collect::<rusqlite::Result<Vec<_>>>()
    };

    let pattern = if short {
        format!("%{}%", escape_like(term))
    } else {
        phrase(term)
    };

    // Dense matches can avoid materializing and sorting a large posting list.
    // Only return a complete page. With fewer hits we must search all history.
    // For trigrams, literal comparison is equivalent only for uncased text;
    // use it for Han characters and leave case folding to FTS elsewhere.
    if term.chars().all(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)) {
        let recent = format!("(SELECT * FROM sessions ORDER BY {time} DESC LIMIT ?4 * 2) s");
        let page = if short {
            query(&recent, like, &pattern, None)?
        } else {
            query(
                &recent,
                "(instr(s.content, ?3) OR instr(s.window_title, ?3) OR instr(s.url, ?3))",
                term,
                None,
            )?
        };
        if page.len() == limit as usize {
            return Ok(page);
        }
    }

    if !short {
        if term.is_ascii() {
            if let Some(probe) = numeric_probe(term) {
                return Ok(query(
                    "sessions_fts f CROSS JOIN sessions s ON s.id=f.rowid",
                    r"sessions_fts MATCH ?5 AND (s.content LIKE ?3 ESCAPE '\'
                       OR s.window_title LIKE ?3 ESCAPE '\' OR s.url LIKE ?3 ESCAPE '\')",
                    &format!("%{}%", escape_like(term)),
                    Some(&phrase(probe)),
                )?);
            }
        }
        return Ok(query(
            "sessions_fts f JOIN sessions s ON s.id=f.rowid",
            "sessions_fts MATCH ?3",
            &pattern,
            None,
        )?);
    }

    // Older databases may be opened read-only before a writer upgrades them.
    // Mixed and ASCII terms retain SQLite LIKE case folding and escaping.
    if term.chars().any(|c| c.is_ascii()) || !installed(conn)? {
        return Ok(query("sessions s", like, &pattern, None)?);
    }
    let indexed = format!(
        "{like} AND s.id IN (SELECT rowid FROM sessions_short WHERE sessions_short MATCH ?5
                             UNION ALL SELECT id FROM short_pending)"
    );
    let grams = format!("\"{term}\"");
    Ok(query("sessions s", &indexed, &pattern, Some(&grams))?)
}
