//! Usage statistics. A trigger adds every `usage_events` insert to an hourly
//! bucket, so totals never scan the raw ledger, which keeps only a short debug
//! trail. Hourly buckets older than the raw trail are merged into daily ones.

use crate::*;

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::Fixture as UsageFixture;

pub(crate) const STATS_HOUR: u64 = 3_600;
pub(crate) const STATS_DAY: u64 = 86_400;

const KEY: &str = "bucket,span,token_hash,provider_id,deployment_id,model,status";
const COLUMNS: &str = "bucket,span,token_hash,provider_id,deployment_id,model,status,requests,\
    latency_ms,input_tokens,cached_input_tokens,output_tokens,cost_usd,last_at";
const ADD: &str = "requests=requests+excluded.requests,latency_ms=latency_ms+excluded.latency_ms,\
    input_tokens=input_tokens+excluded.input_tokens,\
    cached_input_tokens=cached_input_tokens+excluded.cached_input_tokens,\
    output_tokens=output_tokens+excluded.output_tokens,cost_usd=cost_usd+excluded.cost_usd,\
    last_at=max(last_at,excluded.last_at)";
/// Raw columns as statistics store them. NULL and '' already read the same.
const RAW_KEY: &str = "COALESCE(token_hash,''),COALESCE(provider_id,''),\
    COALESCE(deployment_id,''),COALESCE(model,''),COALESCE(status,0)";
const RAW_TOTALS: &str = "COUNT(*),COALESCE(SUM(latency_ms),0),COALESCE(SUM(input_tokens),0),\
    COALESCE(SUM(cached_input_tokens),0),COALESCE(SUM(output_tokens),0),\
    COALESCE(SUM(cost_usd),0),MAX(at)";

pub(crate) fn initialize_usage_stats(db: &Database) -> Result<(), String> {
    let connection = db.connect()?;
    connection.exec("BEGIN IMMEDIATE")?;
    let result = (|| {
        connection.exec(&format!(
            "CREATE TABLE IF NOT EXISTS usage_stats(
              bucket INTEGER NOT NULL,span INTEGER NOT NULL,token_hash TEXT NOT NULL,
              provider_id TEXT NOT NULL,deployment_id TEXT NOT NULL,model TEXT NOT NULL,
              status INTEGER NOT NULL,requests INTEGER NOT NULL,latency_ms INTEGER NOT NULL,
              input_tokens INTEGER NOT NULL,cached_input_tokens INTEGER NOT NULL,
              output_tokens INTEGER NOT NULL,cost_usd REAL NOT NULL,last_at INTEGER NOT NULL,
              PRIMARY KEY({KEY})) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS usage_stats_backfill(
              id INTEGER PRIMARY KEY CHECK(id=1),through_id INTEGER NOT NULL,cursor_id INTEGER NOT NULL);"
        ))?;
        let mut trigger = connection.prepare(
            "SELECT 1 FROM sqlite_schema WHERE type='trigger' AND name='usage_events_stats'",
        )?;
        if trigger.step()? == SQLITE_ROW {
            return Ok(());
        }
        drop(trigger);
        // One transaction: rows up to MAX(id) are left to the backfill and every
        // later row reaches the trigger, so nothing is missed or counted twice.
        connection.exec(&format!(
            "CREATE TRIGGER usage_events_stats AFTER INSERT ON usage_events BEGIN
              INSERT INTO usage_stats({COLUMNS}) VALUES(NEW.at-NEW.at%3600,3600,
               COALESCE(NEW.token_hash,''),COALESCE(NEW.provider_id,''),
               COALESCE(NEW.deployment_id,''),COALESCE(NEW.model,''),COALESCE(NEW.status,0),1,
               COALESCE(NEW.latency_ms,0),COALESCE(NEW.input_tokens,0),
               COALESCE(NEW.cached_input_tokens,0),COALESCE(NEW.output_tokens,0),
               COALESCE(NEW.cost_usd,0),NEW.at)
              ON CONFLICT({KEY}) DO UPDATE SET {ADD};
             END;
             INSERT OR REPLACE INTO usage_stats_backfill(id,through_id,cursor_id)
              SELECT 1,COALESCE(MAX(id),0),0 FROM usage_events;"
        ))
    })();
    commit_or_rollback(&connection, result)
}

/// False until every row older than the trigger has been counted.
pub(crate) fn usage_stats_ready(connection: &DbConnection) -> Result<bool, String> {
    let mut row =
        connection.prepare("SELECT 1 FROM usage_stats_backfill WHERE cursor_id<through_id")?;
    Ok(row.step()? != SQLITE_ROW)
}

/// Counts the next `rows` pre-trigger ids. Returns whether any remain.
pub(crate) fn backfill_usage_stats(db: &Database, rows: i64) -> Result<bool, String> {
    let connection = db.connect()?;
    connection.exec("BEGIN IMMEDIATE")?;
    let result = (|| {
        let mut state = connection.prepare(
            "SELECT through_id,cursor_id FROM usage_stats_backfill WHERE cursor_id<through_id",
        )?;
        if state.step()? != SQLITE_ROW {
            return Ok(false);
        }
        let (through, cursor) = (state.integer(0), state.integer(1));
        drop(state);
        let next = cursor.saturating_add(rows.max(1)).min(through);
        let mut insert = connection.prepare(&format!(
            "INSERT INTO usage_stats({COLUMNS}) SELECT at-at%3600,3600,{RAW_KEY},{RAW_TOTALS}
             FROM usage_events WHERE id>?1 AND id<=?2 GROUP BY 1,3,4,5,6,7
             ON CONFLICT({KEY}) DO UPDATE SET {ADD}"
        ))?;
        insert.bind_i64(1, cursor)?;
        insert.bind_i64(2, next)?;
        insert.done()?;
        drop(insert);
        let mut advance = connection.prepare("UPDATE usage_stats_backfill SET cursor_id=?")?;
        advance.bind_i64(1, next)?;
        advance.done()?;
        Ok(next < through)
    })();
    commit_or_rollback(&connection, result)
}

/// Merges the oldest day of hourly buckets before `before`, a day boundary,
/// into one daily bucket. Returns whether a day was merged.
pub(crate) fn compact_usage_stats(db: &Database, before: u64) -> Result<bool, String> {
    let connection = db.connect()?;
    connection.exec("BEGIN IMMEDIATE")?;
    let result = (|| {
        let mut oldest = connection.prepare(
            "SELECT bucket FROM usage_stats WHERE span=3600 AND bucket<? ORDER BY bucket LIMIT 1",
        )?;
        oldest.bind_i64(1, before as i64)?;
        if oldest.step()? != SQLITE_ROW {
            return Ok(false);
        }
        let hour = oldest.integer(0);
        drop(oldest);
        let day = hour - hour.rem_euclid(STATS_DAY as i64);
        let end = (day + STATS_DAY as i64).min(before as i64);
        let mut merge = connection.prepare(&format!(
            "INSERT INTO usage_stats({COLUMNS}) SELECT ?1,86400,token_hash,provider_id,
              deployment_id,model,status,SUM(requests),SUM(latency_ms),SUM(input_tokens),
              SUM(cached_input_tokens),SUM(output_tokens),SUM(cost_usd),MAX(last_at)
             FROM usage_stats WHERE span=3600 AND bucket>=?1 AND bucket<?2
             GROUP BY token_hash,provider_id,deployment_id,model,status
             ON CONFLICT({KEY}) DO UPDATE SET {ADD}"
        ))?;
        merge.bind_i64(1, day)?;
        merge.bind_i64(2, end)?;
        merge.done()?;
        drop(merge);
        let mut delete = connection
            .prepare("DELETE FROM usage_stats WHERE span=3600 AND bucket>=? AND bucket<?")?;
        delete.bind_i64(1, day)?;
        delete.bind_i64(2, end)?;
        delete.done()?;
        Ok(true)
    })();
    commit_or_rollback(&connection, result)
}

/// `[raw_from, edge)` is answered from raw rows and `[edge, to)` from
/// statistics. Raw rows answer only a window's partial first hour, or the whole
/// window until the backfill is complete.
#[derive(Clone, Copy, Debug)]
pub(crate) struct UsageWindow {
    pub(crate) raw_from: i64,
    pub(crate) edge: i64,
    pub(crate) to: i64,
}

impl UsageWindow {
    pub(crate) fn new(
        connection: &DbConnection,
        from: Option<u64>,
        to_exclusive: u64,
    ) -> Result<Self, String> {
        let to = to_exclusive.min(i64::MAX as u64) as i64;
        let raw_from = from.unwrap_or(0).min(to as u64) as i64;
        let edge = if usage_stats_ready(connection)? {
            from.map_or(0, |from| {
                from.div_ceil(STATS_HOUR).saturating_mul(STATS_HOUR)
            })
            .min(to as u64) as i64
        } else {
            to
        };
        Ok(Self {
            raw_from,
            edge: edge.max(raw_from),
            to,
        })
    }

    /// Binds `?1..?3` of [`usage_totals_sql`].
    pub(crate) fn bind(&self, statement: &mut DbStatement) -> Result<(), String> {
        statement.bind_i64(1, self.raw_from)?;
        statement.bind_i64(2, self.edge)?;
        statement.bind_i64(3, self.to)
    }
}

/// Usage totals grouped by `keys` over a [`UsageWindow`]. Columns: the keys,
/// then requests, latency_ms, input, cached input, output, cost_usd, last_at.
pub(crate) fn usage_totals_sql(keys: &[&str]) -> String {
    let list = keys.join(",");
    let raw_keys = keys
        .iter()
        .map(|key| match *key {
            "status" => "COALESCE(status,0) AS status".to_string(),
            key => format!("COALESCE({key},'') AS {key}"),
        })
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "SELECT {list},SUM(requests),SUM(latency_ms),SUM(input_tokens),SUM(cached_input_tokens),
          SUM(output_tokens),SUM(cost_usd),MAX(last_at) FROM (
          SELECT {raw_keys},COUNT(*) AS requests,COALESCE(SUM(latency_ms),0) AS latency_ms,
           COALESCE(SUM(input_tokens),0) AS input_tokens,
           COALESCE(SUM(cached_input_tokens),0) AS cached_input_tokens,
           COALESCE(SUM(output_tokens),0) AS output_tokens,COALESCE(SUM(cost_usd),0) AS cost_usd,
           MAX(at) AS last_at FROM usage_events WHERE at>=?1 AND at<?2 GROUP BY {list}
          UNION ALL
          SELECT {list},SUM(requests),SUM(latency_ms),SUM(input_tokens),SUM(cached_input_tokens),
           SUM(output_tokens),SUM(cost_usd),MAX(last_at) FROM usage_stats
           WHERE bucket>=?2 AND bucket<?3 GROUP BY {list}
         ) GROUP BY {list}"
    )
}

fn commit_or_rollback<T>(
    connection: &DbConnection,
    result: Result<T, String>,
) -> Result<T, String> {
    match result {
        Ok(value) => connection.exec("COMMIT").map(|()| value),
        Err(error) => {
            let _ = connection.exec("ROLLBACK");
            Err(error)
        }
    }
}
