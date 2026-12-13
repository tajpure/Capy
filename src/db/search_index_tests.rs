use super::*;

fn session(text: &str, start: i64) -> NewSession {
    NewSession {
        source_type: "screen".into(),
        app_bundle_id: "test.editor".into(),
        app_name: "Editor".into(),
        window_title: Some("蓝鲸".into()),
        url: Some("https://example.test/雨燕".into()),
        context_anchor: Some("git:雪豹".into()),
        content: text.into(),
        token_estimate: 20,
        started_at: start,
        ended_at: start + 10,
    }
}

fn ids(db: &CapyDb, term: &str) -> Result<Vec<i64>> {
    Ok(db
        .query_candidates_for_term(term, 0, None, 40)?
        .into_iter()
        .map(|row| row.id)
        .collect())
}

#[test]
fn cjk_bigrams_slide_across_each_run_and_stay_bounded() {
    assert_eq!(decompose_query_terms("富贵竹"), ["富贵竹", "富贵", "贵竹"]);
    assert_eq!(
        decompose_query_terms("富贵竹子"),
        ["富贵竹子", "富贵", "贵竹", "竹子"]
    );
    assert_eq!(decompose_query_terms("竹竹竹竹"), ["竹竹竹竹", "竹竹"]);
    assert_eq!(
        decompose_query_terms("Capy富贵，竹"),
        ["Capy", "富贵", "竹"]
    );
    let terms = decompose_query_terms("一二三四五六七八九十甲乙丙丁 Capy");
    assert_eq!(terms.len(), MAX_DECOMPOSED_TERMS);
    assert!(terms.iter().any(|t| t == "Capy"));
}

#[test]
fn cjk_bigrams_rank_full_phrases_first_and_consider_both_sides() -> Result<()> {
    let mut db = CapyDb::in_memory(Path::new(":memory:"))?;
    let exact = db.insert_session_with_frames(&session("养好富贵竹", 100), &[])?;
    let left = db.insert_session_with_frames(&session("富贵", 350), &[])?;
    let mut partial = session("富贵和贵竹", 300);
    partial.window_title = Some("富贵和贵竹".into());
    partial.url = Some("https://example.test/富贵/贵竹".into());
    let both = db.insert_session_with_frames(&partial, &[])?;
    let right = db.insert_session_with_frames(&session("贵竹", 400), &[])?;
    db.insert_session_with_frames(&session("竹", 500), &[])?;

    let hits = db.search_sessions("富贵竹", None, None, 10, 80)?;
    assert_eq!(
        hits.iter().map(|h| h.session_id).collect::<Vec<_>>(),
        [exact, both, right, left]
    );
    // Enough prefix hits to fill the page must not hide a better suffix hit.
    let hits = db.search_sessions("富贵竹", Some(311), None, 1, 80)?;
    assert_eq!(hits[0].session_id, right);
    Ok(())
}

#[test]
fn short_terms_match_legacy_like_and_backfill_without_changing_history() -> Result<()> {
    let mut db = CapyDb::in_memory(Path::new(":memory:"))?;
    db.insert_session_with_frames(&session("海棠归档校对 🙂🐼 70% A_ Ab", 100), &[])?;
    db.insert_session_with_frames(&session("海边散步，已归档", 200), &[])?;
    db.conn.execute_batch(
        "DROP TRIGGER short_ai; DROP TRIGGER short_au; DROP TRIGGER short_ad;
         DROP TABLE sessions_short; DROP TABLE short_pending; PRAGMA query_only=ON;",
    )?;
    let terms = [
        "海", "海棠", "归档", "蓝鲸", "雪豹", "雨燕", "🙂🐼", "边散", "紫", "%", "_", "aB",
    ];
    let before = terms
        .iter()
        .map(|s| ids(&db, s))
        .collect::<Result<Vec<_>>>()?;
    db.conn.execute_batch("PRAGMA query_only=OFF;")?;
    db.init_schema()?;
    db.init_schema()?;
    for (term, expected) in terms.iter().zip(before) {
        assert_eq!(ids(&db, term)?, expected, "{term}");
    }
    assert_eq!(ids(&db, "归档")?, [2, 1]);
    assert_eq!(ids(&db, "雪豹")?, [2, 1]);
    let hits = db.search_sessions("海棠归档校对", None, None, 10, 80)?;
    assert_eq!(
        hits.iter().map(|h| h.session_id).collect::<Vec<_>>(),
        [1, 2]
    );
    assert!(db
        .search_sessions("归档", Some(211), None, 10, 80)?
        .is_empty());
    assert!(db
        .search_sessions("归档", None, Some("%"), 10, 80)?
        .is_empty());
    Ok(())
}

#[test]
fn pending_writes_updates_and_deletes_are_visible_and_transactional() -> Result<()> {
    let mut db = CapyDb::in_memory(Path::new(":memory:"))?;
    db.insert_session_with_frames(&session("花园", 100), &[])?;
    // Simulate a writer from before short-term indexing was introduced.
    db.conn.execute_batch(
        "UPDATE sessions SET content='苗圃' WHERE id=1;
         INSERT INTO sessions(app_bundle_id,app_name,content,token_estimate,started_at,ended_at)
         VALUES ('legacy','Legacy','苗圃',2,200,210);",
    )?;
    assert_eq!(ids(&db, "苗圃")?, [2, 1]);
    assert!(ids(&db, "花园")?.is_empty());
    db.insert_session_with_frames(&session("third", 300), &[])?;
    let pending: i64 = db
        .conn
        .query_row("SELECT count(*) FROM short_pending", [], |r| r.get(0))?;
    assert_eq!(pending, 0);
    assert_eq!(ids(&db, "苗圃")?, [2, 1]);
    db.conn
        .execute_batch("BEGIN; DELETE FROM sessions; ROLLBACK;")?;
    assert_eq!(ids(&db, "苗圃")?, [2, 1]);
    db.conn.execute_batch("DELETE FROM sessions WHERE id=1;")?;
    assert_eq!(ids(&db, "苗圃")?, [2]);
    let postings: i64 = db.conn.query_row(
        "SELECT count(*) FROM sessions_short WHERE sessions_short MATCH '苗圃'",
        [],
        |r| r.get(0),
    )?;
    assert_eq!(postings, 1);
    Ok(())
}

#[test]
fn dense_and_sparse_pages_respect_filters_and_out_of_order_imports() -> Result<()> {
    let mut db = CapyDb::in_memory(Path::new(":memory:"))?;
    for n in (1..=120).rev() {
        let mut row = session("项目跟踪", n * 100);
        if n == 2 {
            row.app_name = "Archive".into();
        }
        db.insert_session_with_frames(&row, &[])?;
    }
    for term in ["跟踪", "项目跟踪"] {
        assert_eq!(ids(&db, term)?, (1..=40).collect::<Vec<_>>());
        let old = db.search_sessions(term, None, Some("Archive"), 10, 80)?;
        assert_eq!(old.len(), 1);
        assert_eq!(old[0].started_at, 200);
        assert!(db
            .search_sessions(term, Some(211), Some("Archive"), 10, 80)?
            .is_empty());
    }
    Ok(())
}

#[test]
fn resume_keeps_long_companions_overlapping_the_window() -> Result<()> {
    let mut db = CapyDb::in_memory(Path::new(":memory:"))?;
    let mut long = session("notes", 100);
    long.ended_at = 4000;
    let companion = db.insert_session_with_frames(&long, &[])?;
    let primary = db.insert_session_with_frames(&session("海棠", 1000), &[])?;
    db.insert_session_with_frames(&session("outside", 1600), &[])?;
    let bundle = db.resume_context("海棠", 1, 1, 5000)?;
    assert_eq!(bundle.primary_sessions[0].id, primary);
    assert_eq!(bundle.companion_sessions.len(), 1);
    assert_eq!(bundle.companion_sessions[0].session_id, companion);
    Ok(())
}

#[test]
fn scoped_topics_keep_anchor_only_matches_and_filter_before_limit() -> Result<()> {
    let mut db = CapyDb::in_memory(Path::new(":memory:"))?;
    let mut source = session("no mention", 100);
    source.context_anchor = Some("git:store_123456".into());
    db.insert_session_with_frames(&source, &[])?;
    for i in 1..=12 {
        let mut other = session("store_123456", 100 + i);
        other.app_name = "Other".into();
        other.app_bundle_id = "test.other".into();
        db.insert_session_with_frames(&other, &[])?;
    }
    let find =
        |term: &str| -> Result<bool> { Ok(db.resume_from("Editor", term, 1, None, 1000)?.found) };
    assert!(find("STORE_123456")? && find("store_")? && find("re")?);
    assert!(!find("store_923456")? && !find("store%123456")?);
    db.conn
        .execute_batch("UPDATE sessions SET context_anchor='git:ledger' WHERE id=1;")?;
    assert!(!find("store_123456")? && find("ledger")?);
    db.conn.execute_batch("DROP TRIGGER anchor_ai; DROP TRIGGER anchor_ad; DROP TRIGGER anchor_au; DROP TABLE anchors_fts; PRAGMA query_only=ON;")?;
    assert!(find("ledger")?);
    db.conn.execute_batch("PRAGMA query_only=OFF;")?;
    db.init_schema()?;
    assert!(find("ledger")?);
    db.conn.execute_batch("DELETE FROM sessions WHERE id=1")?;
    assert!(!find("ledger")?);
    Ok(())
}

#[test]
fn numeric_references_are_checked_as_whole_literals() -> Result<()> {
    let mut db = CapyDb::in_memory(Path::new(":memory:"))?;
    for (i, text) in [
        "ref_80012345%end",
        "refX80012345Yend",
        "ref_90012345%end",
        "other12345",
    ]
    .iter()
    .enumerate()
    {
        db.insert_session_with_frames(&session(text, 100 + i as i64), &[])?;
    }
    assert!(db.search_sessions("\0", None, None, 10, 80)?.is_empty());
    assert_eq!(ids(&db, "REF_80012345%end")?, [1]);
    assert_eq!(ids(&db, "12345")?, [4, 3, 2, 1]);
    assert_eq!(ids(&db, "80012345")?, [2, 1]);
    Ok(())
}
