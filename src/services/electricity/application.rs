use std::{
    collections::HashMap,
    sync::{Arc, Weak},
    time::Duration,
};

use chrono::{NaiveDate, Utc};
use chrono_tz::Asia::Shanghai;
use tokio::{
    sync::{Mutex, Notify, OwnedMutexGuard, RwLock},
    time::Instant,
};

use super::{
    config::AppConfig,
    model::{DayUsageItem, ReserveInfo, Subscription},
    ports::{RoomDirectory, WhuGateway},
    store::Store,
};
use crate::{Error, Result};

// The existing application state owns operations and their concurrency policy;
// HTTP and the background worker share it rather than wrapping each other.
#[derive(Clone)]
pub struct Electricity {
    pub store: Store,
    pub whu: Arc<dyn WhuGateway>,
    pub rooms: Arc<dyn RoomDirectory>,
    pub config: AppConfig,
    refresh_limits: Arc<Mutex<HashMap<String, Instant>>>,
    collection_retries: Arc<Mutex<HashMap<String, Instant>>>,
    backfill_retries: Arc<Mutex<HashMap<String, Instant>>>,
    room_locks: Arc<Mutex<HashMap<String, Weak<Mutex<()>>>>>,
    pub last_scheduled_run: Arc<RwLock<Option<String>>>,
    pub wake: Arc<Notify>,
}

impl Electricity {
    pub fn new(
        store: Store,
        whu: Arc<dyn WhuGateway>,
        rooms: Arc<dyn RoomDirectory>,
        config: AppConfig,
    ) -> Self {
        Self {
            store,
            whu,
            rooms,
            config,
            refresh_limits: Arc::new(Mutex::new(HashMap::new())),
            collection_retries: Arc::new(Mutex::new(HashMap::new())),
            backfill_retries: Arc::new(Mutex::new(HashMap::new())),
            room_locks: Arc::new(Mutex::new(HashMap::new())),
            last_scheduled_run: Arc::new(RwLock::new(None)),
            wake: Arc::new(Notify::new()),
        }
    }

    async fn lock_room(&self, room_id: &str) -> OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.room_locks.lock().await;
            locks.retain(|_, lock| lock.strong_count() > 0);
            match locks.get(room_id).and_then(Weak::upgrade) {
                Some(lock) => lock,
                None => {
                    let lock = Arc::new(Mutex::new(()));
                    locks.insert(room_id.to_owned(), Arc::downgrade(&lock));
                    lock
                }
            }
        };
        lock.lock_owned().await
    }

    async fn subscription(&self, room_id: &str) -> Result<Subscription> {
        self.store
            .get_subscription(room_id)
            .await?
            .ok_or(Error::NotSubscribed)
    }

    pub async fn subscribe(&self, room_id: &str) -> Result<(Subscription, f64)> {
        let _guard = self.lock_room(room_id).await;
        if self.store.get_subscription(room_id).await?.is_some() {
            return Err(Error::AlreadySubscribed);
        }
        let info = self.whu.get_room_meter_info(room_id).await?;
        let reserve = self.whu.get_reserve(&info.meter_id).await?;
        if !reserve.balance.is_finite() {
            return Err(Error::InvalidData("non-finite balance".into()));
        }
        if !self
            .store
            .insert_subscription(
                room_id,
                &info.room_name,
                &info.meter_id,
                reserve.balance,
                &today().to_string(),
            )
            .await?
        {
            return Err(Error::AlreadySubscribed);
        }
        self.wake.notify_one();
        Ok((self.subscription(room_id).await?, reserve.balance))
    }

    pub async fn refresh(&self, room_id: &str) -> Result<(ReserveInfo, Option<DayUsageItem>)> {
        if !self.config.refresh_enabled {
            return Err(Error::RefreshDisabled);
        }
        let _guard = self.lock_room(room_id).await;
        let subscription = self.subscription(room_id).await?;
        let now = Instant::now();
        {
            let mut limits = self.refresh_limits.lock().await;
            limits
                .retain(|_, previous| now.duration_since(*previous) < self.config.refresh_interval);
            if limits.contains_key(room_id) {
                tracing::warn!(%room_id, "refresh rate limit triggered");
                return Err(Error::RefreshLimited);
            }
            // Failed upstream attempts also consume quota, so a failing WHU
            // endpoint cannot be hammered by repeated manual refreshes.
            limits.insert(room_id.to_owned(), now);
        }
        let date = today();
        let (reserve, values) = tokio::try_join!(
            self.whu.get_reserve(&subscription.meter_id),
            self.whu
                .get_meter_day_value(&subscription.meter_id, date, date),
        )?;
        validate_usage(&values, date, date)?;
        self.store
            .save_collection(room_id, &values, (date, reserve.balance), None, None)
            .await?;
        Ok((reserve, values.into_iter().next()))
    }

    pub async fn retry_backfill(&self, room_id: &str) -> Result<()> {
        let _guard = self.lock_room(room_id).await;
        self.subscription(room_id).await?;
        if !self.store.retry_backfill(room_id).await? {
            return Err(Error::BackfillNotRetryable);
        }
        self.backfill_retries.lock().await.remove(room_id);
        self.wake.notify_one();
        Ok(())
    }

    // One bounded attempt: waiting for a retry never occupies a worker slot.
    // At most one history chunk is committed before giving other rooms a turn.
    pub async fn collect(
        &self,
        room_id: &str,
        date: NaiveDate,
        due_date: NaiveDate,
    ) -> Result<bool> {
        let _guard = self.lock_room(room_id).await;
        let subscription = self.subscription(room_id).await?;
        let progress = self
            .store
            .sync_state(room_id)
            .await?
            .ok_or_else(|| Error::InvalidData("missing room synchronization state".into()))?;
        if progress
            .daily_completed_on
            .is_some_and(|day| day >= due_date)
            || !retry_due(&self.collection_retries, room_id).await
        {
            return Ok(false);
        }
        *self.last_scheduled_run.write().await = Some(Utc::now().to_rfc3339());
        let result = async {
            let target = due_date - chrono::Duration::days(1);
            let start = progress
                .usage_through
                .and_then(|day| day.succ_opt())
                .unwrap_or(target);
            let end = chunk_end(start, target, self.config.backfill_chunk_days);
            let (reserve, values) =
                tokio::try_join!(self.whu.get_reserve(&subscription.meter_id), async {
                    if start > target {
                        return Ok(Vec::new());
                    }
                    self.whu
                        .get_meter_day_value(&subscription.meter_id, start, end)
                        .await
                },)?;
            validate_usage(&values, start, end)?;
            // A successful empty range means "no records", not zero usage.
            // Checkpoints describe queried ranges; missing dates remain absent.
            let through = (start <= target).then_some(end);
            let complete = start > target || end >= target;
            self.store
                .save_collection(
                    room_id,
                    &values,
                    (date, reserve.balance),
                    through,
                    complete.then_some(due_date),
                )
                .await?;
            tracing::info!(%room_id, through = %end, complete, "scheduled room collection committed");
            Ok(!complete)
        }
        .await;
        self.update_retry(&self.collection_retries, room_id, result.is_err())
            .await;
        result
    }

    pub async fn backfill(&self, room_id: &str) -> Result<bool> {
        let _guard = self.lock_room(room_id).await;
        let Some(progress) = self.store.sync_state(room_id).await? else {
            return Ok(false);
        };
        if progress.backfill_status == "completed"
            || !retry_due(&self.backfill_retries, room_id).await
        {
            return Ok(false);
        }
        let result = async {
            let subscription = self.subscription(room_id).await?;
            self.store.start_backfill(room_id).await?;
            let end = progress
                .backfill_next_end
                .unwrap_or_else(|| today() - chrono::Duration::days(1));
            let start = end
                .checked_sub_signed(chrono::Duration::days(
                    self.config.backfill_chunk_days.clamp(1, 3660) - 1,
                ))
                .unwrap_or(NaiveDate::MIN);
            let values = self
                .whu
                .get_meter_day_value(&subscription.meter_id, start, end)
                .await?;
            validate_usage(&values, start, end)?;
            // Follow the oldest returned date rather than assuming the upstream
            // returned the whole range (it may cap the number of records).
            let next_end = values
                .iter()
                .map(|value| value.date)
                .min()
                .and_then(|date| date.pred_opt());
            let balance = if next_end.is_none() {
                let reserve = self.whu.get_reserve(&subscription.meter_id).await?;
                Some((today(), reserve.balance))
            } else {
                None
            };
            self.store
                .save_backfill_chunk(room_id, &values, next_end, balance)
                .await?;
            tracing::info!(%room_id, completed = next_end.is_none(), "backfill chunk committed");
            Ok(next_end.is_some())
        }
        .await;
        self.update_retry(&self.backfill_retries, room_id, result.is_err())
            .await;
        if let Err(error) = &result {
            tracing::error!(%room_id, %error, "backfill attempt failed");
            self.store.fail_backfill(room_id).await?;
        }
        result
    }

    async fn update_retry(
        &self,
        retries: &Mutex<HashMap<String, Instant>>,
        room_id: &str,
        failed: bool,
    ) {
        let mut retries = retries.lock().await;
        if failed {
            let now = Instant::now();
            let deadline = now
                .checked_add(self.config.retry_interval.max(Duration::from_secs(1)))
                .unwrap_or_else(|| now + Duration::from_secs(86400));
            retries.insert(room_id.to_owned(), deadline);
            return;
        }
        retries.remove(room_id);
    }

    // These deadlines belong to this process, not the durable synchronization
    // model. A newly composed application may retry immediately after restart.
    pub async fn next_retry_delay(&self) -> Option<Duration> {
        let collection = self.collection_retries.lock().await;
        let backfill = self.backfill_retries.lock().await;
        let now = Instant::now();
        collection
            .values()
            .chain(backfill.values())
            .map(|deadline| deadline.saturating_duration_since(now))
            .min()
    }
}

pub fn today() -> NaiveDate {
    Utc::now().with_timezone(&Shanghai).date_naive()
}

async fn retry_due(retries: &Mutex<HashMap<String, Instant>>, room_id: &str) -> bool {
    retries
        .lock()
        .await
        .get(room_id)
        .is_none_or(|deadline| *deadline <= Instant::now())
}

fn chunk_end(start: NaiveDate, target: NaiveDate, days: i64) -> NaiveDate {
    start
        .checked_add_signed(chrono::Duration::days(days.clamp(1, 3660) - 1))
        .unwrap_or(NaiveDate::MAX)
        .min(target)
}

fn validate_usage(values: &[DayUsageItem], start: NaiveDate, end: NaiveDate) -> Result<()> {
    let mut dates = std::collections::HashSet::new();
    if values.iter().any(|value| {
        value.date < start
            || value.date > end
            || !value.usage.is_finite()
            || !value.cost.is_finite()
            || !dates.insert(value.date)
    }) {
        return Err(Error::InvalidData("invalid usage records".into()));
    }
    Ok(())
}

#[cfg(test)]
#[path = "application_tests.rs"]
mod tests;
