use super::*;

pub(crate) struct Fixture(pub(crate) Database);
impl Fixture {
    pub(crate) fn new() -> Self {
        Self(Database::new(format!("/tmp/mantice-usage-stats-{}.db", random_secret())).unwrap())
    }
    /// Rows written before the statistics existed, as on a database upgraded
    /// from an earlier release.
    pub(crate) fn legacy(rows: std::ops::Range<i64>, now: i64) -> Self {
        let fixture = Self::new();
        fixture
            .0
            .exec("DROP TRIGGER usage_events_stats; DELETE FROM usage_stats_backfill;")
            .unwrap();
        fixture.insert(rows, now);
        initialize_usage_stats(&fixture.0).unwrap();
        fixture
    }
    /// Deterministic rows spread over the 20 days before `now`, including
    /// NULL and empty identities. Costs are exact binary fractions.
    pub(crate) fn insert(&self, rows: std::ops::Range<i64>, now: i64) {
        let connection = self.0.connect().unwrap();
        connection.exec("BEGIN").unwrap();
        for i in rows {
            let mut insert = connection
                .prepare(
                    "INSERT INTO usage_events(at,token_hash,provider_id,deployment_id,model,status,
                      latency_ms,input_tokens,cached_input_tokens,output_tokens,cost_usd)
                     VALUES(?,NULLIF(?,'null'),?,?,?,?,?,?,?,?,?)",
                )
                .unwrap();
            insert
                .bind_i64(1, now - (i * 7_919) % (20 * STATS_DAY as i64))
                .unwrap();
            for (index, values) in [
                (2, ["", "tok-a", "tok-b", "null"].as_slice()),
                (3, &["p1", "p2", "none", ""]),
                (4, &["d1", "d2", ""]),
                (5, &["m1", "m2"]),
            ] {
                insert
                    .bind_text(index, values[i as usize % values.len()])
                    .unwrap();
            }
            insert
                .bind_i64(6, [200, 429, 502, 200, 201][i as usize % 5])
                .unwrap();
            insert.bind_i64(7, i % 977).unwrap();
            insert.bind_i64(8, 100 + i % 31).unwrap();
            insert.bind_i64(9, i % 17).unwrap();
            insert.bind_i64(10, 7 + i % 11).unwrap();
            insert.bind_f64(11, (i % 13) as f64 / 1024.0).unwrap();
            insert.done().unwrap();
        }
        connection.exec("COMMIT").unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.0.path));
        }
    }
}

const NOW: i64 = 1_800_000_000 + 1_234;

/// Every figure the admin pages read, for each range they offer plus odd ones.
fn snapshot(db: &Database) -> Vec<String> {
    let to = NOW as u64 + 1;
    let mut figures = vec![db.total_usage_cost().unwrap().to_string()];
    for window in [
        None,
        Some(900),
        Some(3_600),
        Some(21_600),
        Some(86_400),
        Some(604_800),
        Some(7),
    ] {
        let from = window.map(|seconds| to - seconds);
        figures.push(db.usage_stats_range("r", from, to, false).unwrap().encode());
        let connection = db.connect().unwrap();
        let window = UsageWindow::new(&connection, from, to).unwrap();
        let mut rows = connection
            .prepare(&usage_totals_sql(&[
                "token_hash",
                "provider_id",
                "model",
                "status",
            ]))
            .unwrap();
        window.bind(&mut rows).unwrap();
        while rows.step().unwrap() == SQLITE_ROW {
            figures.push(
                (0..11)
                    .map(|column| rows.text(column))
                    .collect::<Vec<_>>()
                    .join("|"),
            );
        }
    }
    figures
}

fn backfill(db: &Database) {
    while backfill_usage_stats(db, 7).unwrap() {}
}

#[test]
fn statistics_answer_every_window_exactly_like_raw_rows() {
    let fixture = Fixture::legacy(0..400, NOW);
    fixture.insert(400..700, NOW);
    let connection = fixture.0.connect().unwrap();
    assert!(!usage_stats_ready(&connection).unwrap());
    // Not ready: every window still reads raw rows only, the old behaviour.
    let raw = snapshot(&fixture.0);

    backfill(&fixture.0);
    assert!(usage_stats_ready(&connection).unwrap());
    assert_eq!(snapshot(&fixture.0), raw);

    let raw_before = (NOW as u64) - crate::usage_retention::RAW_RETENTION_SECONDS;
    while compact_usage_stats(&fixture.0, raw_before - raw_before % STATS_DAY).unwrap() {}
    while crate::usage_retention::delete_raw_usage(&fixture.0, raw_before, 50).unwrap() > 0 {}
    let mut kept = connection
        .prepare("SELECT COUNT(*),MIN(at) FROM usage_events")
        .unwrap();
    kept.step().unwrap();
    assert!(kept.integer(0) < 700 && kept.integer(1) >= raw_before as i64);
    drop(kept);
    let mut daily = connection
        .prepare("SELECT COUNT(*) FROM usage_stats WHERE span=86400")
        .unwrap();
    daily.step().unwrap();
    assert!(daily.integer(0) > 0);
    drop(daily);
    assert_eq!(snapshot(&fixture.0), raw);
}

#[test]
fn a_new_database_needs_no_backfill_and_counts_every_insert() {
    let fixture = Fixture::new();
    fixture.insert(0..50, NOW);
    let connection = fixture.0.connect().unwrap();
    assert!(usage_stats_ready(&connection).unwrap());
    let mut totals = connection
        .prepare("SELECT SUM(requests),SUM(input_tokens) FROM usage_stats")
        .unwrap();
    totals.step().unwrap();
    assert_eq!(totals.integer(0), 50);
    assert_eq!(
        totals.integer(1),
        (0..50).map(|i| 100 + i % 31).sum::<i64>()
    );
}

#[test]
fn reopening_keeps_the_trigger_and_backfill_state() {
    let fixture = Fixture::legacy(0..30, NOW);
    let reopened = Database::new(fixture.0.path.to_string()).unwrap();
    let connection = reopened.connect().unwrap();
    assert!(!usage_stats_ready(&connection).unwrap());
    backfill(&reopened);
    fixture.insert(30..40, NOW);
    let mut totals = connection
        .prepare("SELECT SUM(requests) FROM usage_stats")
        .unwrap();
    totals.step().unwrap();
    assert_eq!(totals.integer(0), 40);
}
