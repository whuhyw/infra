use chrono::{NaiveDate, Utc};
use sqlx::{Sqlite, SqlitePool, Transaction, sqlite::SqlitePoolOptions};
use std::time::Duration;

use super::model::{BalanceRow, DayUsageItem, RoomSyncState, Subscription, UsageRow};
use crate::Result;

#[derive(Clone)]
pub struct Store {
    pool: SqlitePool,
}

impl Store {
    pub async fn connect(database_url: &str) -> Result<Self> {
        let options = sqlx::sqlite::SqliteConnectOptions::from_str(database_url)?
            .create_if_missing(true)
            .foreign_keys(true)
            .busy_timeout(Duration::from_secs(10))
            .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal);
        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(options)
            .await?;
        sqlx::migrate!("./migrations").run(&pool).await?;
        Ok(Self { pool })
    }

    pub async fn insert_subscription(
        &self,
        room_id: &str,
        room_name: &str,
        meter_id: &str,
        initial_balance: f64,
        balance_date: &str,
    ) -> Result<bool> {
        let now = Utc::now().to_rfc3339();
        let mut tx = self.pool.begin().await?;
        let result = sqlx::query(
            "INSERT OR IGNORE INTO subscriptions(room_id, room_name, meter_id, subscribed_at) VALUES (?, ?, ?, ?)",
        )
        .bind(room_id).bind(room_name).bind(meter_id).bind(&now)
        .execute(&mut *tx).await?;
        if result.rows_affected() == 0 {
            tx.rollback().await?;
            return Ok(false);
        }
        sqlx::query(
            "INSERT INTO room_sync_state(room_id, usage_through, backfill_next_end, backfill_updated_at) VALUES (?, date(?, '-2 days'), date(?, '-1 day'), ?)",
        )
        .bind(room_id)
        .bind(balance_date)
        .bind(balance_date)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        sqlx::query("INSERT INTO daily_balance_records(room_id, date, balance) VALUES (?, ?, ?)")
            .bind(room_id)
            .bind(balance_date)
            .bind(initial_balance)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(true)
    }

    pub async fn get_subscription(&self, room_id: &str) -> Result<Option<Subscription>> {
        Ok(
            sqlx::query_as::<_, Subscription>("SELECT * FROM subscriptions WHERE room_id = ?")
                .bind(room_id)
                .fetch_optional(&self.pool)
                .await?,
        )
    }

    pub async fn subscriptions(&self) -> Result<Vec<Subscription>> {
        Ok(
            sqlx::query_as::<_, Subscription>("SELECT * FROM subscriptions ORDER BY room_id")
                .fetch_all(&self.pool)
                .await?,
        )
    }

    pub async fn pending_backfills(&self) -> Result<Vec<RoomSyncState>> {
        Ok(sqlx::query_as::<_, RoomSyncState>(
            "SELECT * FROM room_sync_state WHERE backfill_status != 'completed' ORDER BY room_id",
        )
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn sync_state(&self, room_id: &str) -> Result<Option<RoomSyncState>> {
        Ok(
            sqlx::query_as::<_, RoomSyncState>("SELECT * FROM room_sync_state WHERE room_id = ?")
                .bind(room_id)
                .fetch_optional(&self.pool)
                .await?,
        )
    }

    pub async fn latest_balance(&self, room_id: &str) -> Result<Option<BalanceRow>> {
        Ok(sqlx::query_as::<_, BalanceRow>("SELECT room_id, date, balance FROM daily_balance_records WHERE room_id = ? ORDER BY date DESC LIMIT 1")
            .bind(room_id).fetch_optional(&self.pool).await?)
    }

    pub async fn usage_for_date(&self, room_id: &str, date: NaiveDate) -> Result<Option<UsageRow>> {
        Ok(sqlx::query_as::<_, UsageRow>("SELECT room_id, date, usage, cost FROM daily_usage_records WHERE room_id = ? AND date = ?")
            .bind(room_id).bind(date.to_string()).fetch_optional(&self.pool).await?)
    }

    pub async fn trend(
        &self,
        room_id: &str,
        start: NaiveDate,
        end: NaiveDate,
    ) -> Result<(Vec<UsageRow>, Vec<BalanceRow>)> {
        let mut tx = self.pool.begin().await?;
        let usage = sqlx::query_as::<_, UsageRow>("SELECT room_id, date, usage, cost FROM daily_usage_records WHERE room_id = ? AND date >= ? AND date <= ? ORDER BY date")
            .bind(room_id)
            .bind(start.to_string())
            .bind(end.to_string())
            .fetch_all(&mut *tx)
            .await?;
        let balance = sqlx::query_as::<_, BalanceRow>("SELECT room_id, date, balance FROM daily_balance_records WHERE room_id = ? AND date >= ? AND date <= ? ORDER BY date")
            .bind(room_id)
            .bind(start.to_string())
            .bind(end.to_string())
            .fetch_all(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok((usage, balance))
    }

    // Data and the collection checkpoint commit together. HTTP refresh uses the
    // same operation without advancing the scheduled collection checkpoint.
    pub async fn save_collection(
        &self,
        room_id: &str,
        values: &[DayUsageItem],
        balance: (NaiveDate, f64),
        through: Option<NaiveDate>,
        completed_on: Option<NaiveDate>,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        write_readings(&mut tx, room_id, values, Some(balance)).await?;
        if through.is_some() || completed_on.is_some() {
            let result = sqlx::query("UPDATE room_sync_state SET usage_through = COALESCE(?, usage_through), daily_completed_on = COALESCE(?, daily_completed_on) WHERE room_id = ?")
                .bind(through).bind(completed_on).bind(room_id).execute(&mut *tx).await?;
            if result.rows_affected() != 1 {
                return Err(crate::Error::InvalidData(
                    "missing room synchronization state".into(),
                ));
            }
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn start_backfill(&self, room_id: &str) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        sqlx::query("UPDATE room_sync_state SET backfill_status = 'running', backfill_started_at = COALESCE(backfill_started_at, ?), backfill_updated_at = ?, backfill_error = NULL WHERE room_id = ?")
            .bind(&now).bind(&now).bind(room_id).execute(&self.pool).await?;
        Ok(())
    }

    pub async fn save_backfill_chunk(
        &self,
        room_id: &str,
        values: &[DayUsageItem],
        next_end: Option<NaiveDate>,
        balance: Option<(NaiveDate, f64)>,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        write_readings(&mut tx, room_id, values, balance).await?;
        let status = if next_end.is_some() {
            "pending"
        } else {
            "completed"
        };
        let result = sqlx::query("UPDATE room_sync_state SET backfill_status = ?, backfill_next_end = ?, backfill_updated_at = ?, backfill_error = NULL WHERE room_id = ?")
            .bind(status).bind(next_end).bind(Utc::now().to_rfc3339()).bind(room_id)
            .execute(&mut *tx).await?;
        if result.rows_affected() != 1 {
            return Err(crate::Error::InvalidData(
                "missing room synchronization state".into(),
            ));
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn fail_backfill(&self, room_id: &str) -> Result<()> {
        // Never persist raw upstream/database diagnostics in a public job status.
        sqlx::query("UPDATE room_sync_state SET backfill_status = 'failed', backfill_error = '历史回填暂时失败，将自动重试', backfill_updated_at = ? WHERE room_id = ?")
            .bind(Utc::now().to_rfc3339()).bind(room_id)
            .execute(&self.pool).await?;
        Ok(())
    }

    pub async fn retry_backfill(&self, room_id: &str) -> Result<bool> {
        Ok(sqlx::query("UPDATE room_sync_state SET backfill_status = 'pending', backfill_error = NULL, backfill_updated_at = ? WHERE room_id = ? AND backfill_status = 'failed'")
            .bind(Utc::now().to_rfc3339()).bind(room_id)
            .execute(&self.pool).await?.rows_affected() == 1)
    }

    pub async fn room_count(&self) -> Result<i64> {
        Ok(sqlx::query_scalar("SELECT COUNT(*) FROM subscriptions")
            .fetch_one(&self.pool)
            .await?)
    }
}

async fn write_readings(
    tx: &mut Transaction<'_, Sqlite>,
    room_id: &str,
    values: &[DayUsageItem],
    balance: Option<(NaiveDate, f64)>,
) -> Result<()> {
    for item in values {
        if !item.usage.is_finite() || !item.cost.is_finite() {
            return Err(crate::Error::InvalidData("non-finite usage or cost".into()));
        }
        sqlx::query("INSERT INTO daily_usage_records(room_id, date, usage, cost) VALUES (?, ?, ?, ?) ON CONFLICT(room_id, date) DO UPDATE SET usage = excluded.usage, cost = excluded.cost")
            .bind(room_id).bind(item.date).bind(item.usage).bind(item.cost)
            .execute(&mut **tx).await?;
    }
    if let Some((date, balance)) = balance {
        if !balance.is_finite() {
            return Err(crate::Error::InvalidData("non-finite balance".into()));
        }
        sqlx::query("INSERT INTO daily_balance_records(room_id, date, balance) VALUES (?, ?, ?) ON CONFLICT(room_id, date) DO UPDATE SET balance = excluded.balance")
            .bind(room_id).bind(date).bind(balance).execute(&mut **tx).await?;
    }
    Ok(())
}

use std::str::FromStr;

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[tokio::test]
    async fn migrations_and_daily_upserts_work() {
        let store = Store::connect("sqlite::memory:").await.unwrap();
        assert!(
            store
                .insert_subscription("00123", "room", "meter", 10.0, "2026-07-28")
                .await
                .unwrap()
        );
        assert!(
            !store
                .insert_subscription("00123", "room", "meter", 10.0, "2026-07-28")
                .await
                .unwrap()
        );
        let date = NaiveDate::from_ymd_opt(2026, 7, 28).unwrap();
        for (usage, cost) in [(1.5, 2.5), (3.5, 4.5)] {
            let values = [DayUsageItem {
                date,
                usage,
                cost,
                start_reading: String::new(),
                end_reading: String::new(),
            }];
            store
                .save_collection("00123", &values, (date, 10.0), None, None)
                .await
                .unwrap();
        }
        let usage = store
            .usage_for_date("00123", NaiveDate::from_ymd_opt(2026, 7, 28).unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!((usage.usage, usage.cost), (3.5, 4.5));
    }

    #[tokio::test]
    async fn failed_commit_rolls_back_readings_and_checkpoints_together() {
        let store = Store::connect("sqlite::memory:").await.unwrap();
        let date = NaiveDate::from_ymd_opt(2026, 7, 28).unwrap();
        store
            .insert_subscription("001", "room", "meter", 10.0, &date.to_string())
            .await
            .unwrap();
        sqlx::raw_sql("CREATE TRIGGER reject_balance BEFORE UPDATE ON daily_balance_records BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;")
            .execute(&store.pool).await.unwrap();
        let values = [DayUsageItem {
            date,
            usage: 1.5,
            cost: 0.9,
            start_reading: String::new(),
            end_reading: String::new(),
        }];
        assert!(
            store
                .save_collection("001", &values, (date, 99.0), Some(date), Some(date))
                .await
                .is_err()
        );
        assert!(store.usage_for_date("001", date).await.unwrap().is_none());
        let subscription = store.sync_state("001").await.unwrap().unwrap();
        assert_eq!(
            subscription.usage_through,
            Some(date - chrono::Duration::days(2))
        );
        assert!(subscription.daily_completed_on.is_none());
        assert_eq!(
            store.latest_balance("001").await.unwrap().unwrap().balance,
            10.0
        );

        let cursor = store
            .sync_state("001")
            .await
            .unwrap()
            .unwrap()
            .backfill_next_end;
        assert!(
            store
                .save_backfill_chunk("001", &values, None, Some((date, 99.0)))
                .await
                .is_err()
        );
        assert!(store.usage_for_date("001", date).await.unwrap().is_none());
        let job = store.sync_state("001").await.unwrap().unwrap();
        assert_eq!(job.backfill_status, "pending");
        assert_eq!(job.backfill_next_end, cursor);
    }

    #[tokio::test]
    async fn existing_database_upgrade_preserves_data_and_sanitizes_old_errors() {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::raw_sql(include_str!("../../../migrations/0001_initial.sql"))
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO subscriptions VALUES ('001', 'room', 'meter', '2026-07-27T20:00:00+00:00')").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO subscriptions VALUES ('002', 'room', 'meter', '2026-07-27T20:00:00+00:00'), ('003', 'room', 'meter', '2026-07-27T20:00:00+00:00'), ('004', 'room', 'meter', '2026-07-27T20:00:00+00:00')").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO daily_balance_records(room_id, date, balance) VALUES ('001', '2026-07-28', 42.5)").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO daily_usage_records(room_id, date, usage, cost) VALUES ('001', '2026-07-28', 1.5, 0.9)").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO backfill_jobs(room_id, status, updated_at, error) VALUES ('001', 'failed', '2026-07-28', 'private database details')").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO backfill_jobs(room_id, status, started_at, updated_at) VALUES ('002', 'completed', '2026-07-28T00:00:00Z', '2026-07-28'), ('003', 'running', '2026-07-28T00:00:00Z', '2026-07-28')").execute(&pool).await.unwrap();
        sqlx::raw_sql(include_str!("../../../migrations/0002_sync_progress.sql"))
            .execute(&pool)
            .await
            .unwrap();
        let store = Store { pool };
        let subscription = store.sync_state("001").await.unwrap().unwrap();
        assert_eq!(
            subscription.usage_through.unwrap().to_string(),
            "2026-07-26"
        );
        assert_eq!(
            store.latest_balance("001").await.unwrap().unwrap().balance,
            42.5
        );
        let jobs = store.pending_backfills().await.unwrap();
        assert_eq!(jobs.len(), 3);
        assert!(!jobs[0].backfill_error.as_ref().unwrap().contains("private"));
        let completed = store.sync_state("002").await.unwrap().unwrap();
        assert_eq!(completed.backfill_status, "completed");
        assert!(completed.backfill_next_end.is_none());
        let interrupted = store.sync_state("003").await.unwrap().unwrap();
        assert_eq!(interrupted.backfill_status, "pending");
        assert_eq!(
            interrupted.backfill_started_at.as_deref(),
            Some("2026-07-28T00:00:00Z")
        );
        assert_eq!(
            store
                .sync_state("004")
                .await
                .unwrap()
                .unwrap()
                .backfill_status,
            "pending"
        );
        assert_eq!(store.room_count().await.unwrap(), 4);
        assert_eq!(
            store
                .usage_for_date("001", NaiveDate::from_ymd_opt(2026, 7, 28).unwrap())
                .await
                .unwrap()
                .unwrap()
                .usage,
            1.5
        );
        let columns: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM pragma_table_info('subscriptions')")
                .fetch_one(&store.pool)
                .await
                .unwrap();
        assert_eq!(
            columns, 4,
            "subscriptions must contain only business attributes"
        );
        let old_table: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'backfill_jobs'",
        )
        .fetch_one(&store.pool)
        .await
        .unwrap();
        assert_eq!(old_table, 0);
        assert!(
            sqlx::query("PRAGMA foreign_key_check")
                .fetch_all(&store.pool)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn checkpoints_and_failure_state_survive_closing_and_reopening_sqlite() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "sync-restart-{}-{}.db",
                std::process::id(),
                Utc::now().timestamp_nanos_opt().unwrap()
            ));
        let url = format!("sqlite://{}", path.display());
        let store = Store::connect(&url).await.unwrap();
        let date = NaiveDate::from_ymd_opt(2026, 7, 28).unwrap();
        let next_end = date - chrono::Duration::days(3);
        store
            .insert_subscription("001", "room", "meter", 10.0, &date.to_string())
            .await
            .unwrap();
        let values = [DayUsageItem {
            date,
            usage: 1.5,
            cost: 0.9,
            start_reading: String::new(),
            end_reading: String::new(),
        }];
        store
            .save_collection("001", &values, (date, 20.0), Some(date), Some(date))
            .await
            .unwrap();
        store
            .save_backfill_chunk("001", &values, Some(next_end), None)
            .await
            .unwrap();
        store.fail_backfill("001").await.unwrap();
        store.pool.close().await;

        let reopened = Store::connect(&url).await.unwrap();
        let progress = reopened.sync_state("001").await.unwrap().unwrap();
        assert_eq!(progress.usage_through, Some(date));
        assert_eq!(progress.daily_completed_on, Some(date));
        assert_eq!(progress.backfill_next_end, Some(next_end));
        assert_eq!(progress.backfill_status, "failed");
        assert_eq!(reopened.pending_backfills().await.unwrap().len(), 1);
        let retry_columns: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM pragma_table_info('room_sync_state') WHERE name = 'retry_after'",
        )
        .fetch_one(&reopened.pool)
        .await
        .unwrap();
        assert_eq!(retry_columns, 0);
        assert_eq!(
            reopened
                .usage_for_date("001", date)
                .await
                .unwrap()
                .unwrap()
                .usage,
            1.5
        );
        reopened.pool.close().await;
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn trend_reads_a_coherent_snapshot_while_collection_commits() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "sync-snapshot-{}-{}.db",
                std::process::id(),
                Utc::now().timestamp_nanos_opt().unwrap()
            ));
        let store = Store::connect(&format!("sqlite://{}", path.display()))
            .await
            .unwrap();
        let date = NaiveDate::from_ymd_opt(2026, 7, 28).unwrap();
        store
            .insert_subscription("001", "room", "meter", 0.0, &date.to_string())
            .await
            .unwrap();
        let mut values = [DayUsageItem {
            date,
            usage: 0.0,
            cost: 0.0,
            start_reading: String::new(),
            end_reading: String::new(),
        }];
        store
            .save_collection("001", &values, (date, 0.0), None, None)
            .await
            .unwrap();
        let writer = async {
            for value in 1..=20 {
                values[0].usage = f64::from(value);
                values[0].cost = f64::from(value) * 2.0;
                store
                    .save_collection("001", &values, (date, f64::from(value)), None, None)
                    .await
                    .unwrap();
                tokio::task::yield_now().await;
            }
        };
        let reader = async {
            for _ in 0..20 {
                let (usage, balance) = store.trend("001", date, date).await.unwrap();
                assert_eq!(usage[0].usage, balance[0].balance);
                assert_eq!(usage[0].cost, usage[0].usage * 2.0);
                tokio::task::yield_now().await;
            }
        };
        tokio::join!(writer, reader);
        store.pool.close().await;
        std::fs::remove_file(path).unwrap();
    }
}
