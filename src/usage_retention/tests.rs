use super::*;
use crate::UsageFixture as Fixture;

const NOW: i64 = 1_800_000_000;

fn count(db: &Database, sql: &str) -> i64 {
    let connection = db.connect().unwrap();
    let mut row = connection.prepare(sql).unwrap();
    row.step().unwrap();
    row.integer(0)
}

#[test]
fn raw_rows_survive_until_statistics_hold_them() {
    let fixture = Fixture::legacy(0..40, NOW);
    let all = count(&fixture.0, "SELECT COUNT(*) FROM usage_events");
    assert_eq!(
        delete_raw_usage(&fixture.0, NOW as u64 + 1, 1_000).unwrap(),
        0
    );
    assert_eq!(count(&fixture.0, "SELECT COUNT(*) FROM usage_events"), all);
    while backfill_usage_stats(&fixture.0, 1_000).unwrap() {}
    assert_eq!(
        delete_raw_usage(&fixture.0, NOW as u64 + 1, 1_000).unwrap(),
        all
    );
    assert_eq!(
        count(&fixture.0, "SELECT SUM(requests) FROM usage_stats"),
        all
    );
}

#[test]
fn newest_reports_keep_their_bytes_within_the_budget() {
    let fixture = Fixture::new();
    fixture.insert(0..10, NOW);
    fixture
        .0
        .exec(&format!(
            "UPDATE usage_events SET accounting_json='{{\"r\":\"{}\"}}'",
            "x".repeat(92)
        ))
        .unwrap();
    // Each report is 100 bytes: three fit in 350, the fourth newest does not.
    let boundary = payload_boundary(&fixture.0, 0, 350).unwrap().unwrap();
    assert_eq!(boundary, 7);
    let mut cursor = 0;
    while let Some(last) = rewrite_rows(&fixture.0, &USAGE_PAYLOAD, cursor, boundary, 2).unwrap() {
        cursor = last;
    }
    assert_eq!(
        count(
            &fixture.0,
            "SELECT COUNT(*) FROM usage_events WHERE accounting_json='{}'"
        ),
        7
    );
    assert_eq!(
        count(
            &fixture.0,
            "SELECT MIN(id) FROM usage_events WHERE accounting_json<>'{}'"
        ),
        8
    );
    assert_eq!(payload_boundary(&fixture.0, boundary, 350).unwrap(), None);
    // Stripping touches the report only, never the counted numbers.
    assert_eq!(
        count(&fixture.0, "SELECT SUM(input_tokens) FROM usage_events"),
        { (0..10).map(|i| 100 + i % 31).sum::<i64>() }
    );
}

#[test]
fn finished_batch_bodies_go_and_their_counts_stay() {
    let fixture = Fixture::new();
    let db = &fixture.0;
    for (batch, status, terminal_at) in [
        ("old", "completed", NOW - 10),
        ("fresh", "completed", NOW + 10),
        ("running", "in_progress", 0),
    ] {
        db.exec(&format!(
            "INSERT INTO call_batches(batch_id,idempotency_key,owner,purpose,suite_id,batch_sha256,
              call_count,status,max_concurrency,routing_revision,price_evidence_digest,config_json,
              created_at,updated_at,terminal_at)
             VALUES('{batch}','{batch}','o','openai_batch','','',2,'{status}',1,'','','{{}}',0,0,{terminal_at});
             INSERT INTO call_batch_items(batch_id,custom_id,position,request_json,state,result_json)
             VALUES('{batch}','a',0,'{{\"model\":\"m\"}}','completed','{{\"ok\":1}}'),
                   ('{batch}','b',1,'{{\"model\":\"m\"}}','failed','{{\"error\":1}}');
             INSERT INTO upstream_batches(id,batch_id,provider_id,deployment_id,upstream_id,state,
              metadata_json,updated_at) VALUES('job-{batch}','{batch}','p','d','u','finished','{{\"lines\":[]}}',0);"
        ))
        .unwrap();
    }
    for rewrite in [&BATCH_ITEM_BODIES, &UPSTREAM_BATCH_METADATA] {
        let mut cursor = 0;
        while let Some(last) = rewrite_rows(db, rewrite, cursor, NOW, 1).unwrap() {
            cursor = last;
        }
    }
    assert_eq!(
        count(
            db,
            "SELECT COUNT(*) FROM call_batch_items WHERE request_json='{}' AND result_json='null'"
        ),
        2
    );
    assert_eq!(
        count(
            db,
            "SELECT COUNT(*) FROM call_batch_items WHERE batch_id='old' AND state='failed'"
        ),
        1
    );
    assert_eq!(
        count(
            db,
            "SELECT COUNT(*) FROM upstream_batches WHERE metadata_json='{}'"
        ),
        1
    );
    assert_eq!(
        count(
            db,
            "SELECT COUNT(*) FROM upstream_batches WHERE metadata_json='{}' AND batch_id='old'"
        ),
        1
    );
}
