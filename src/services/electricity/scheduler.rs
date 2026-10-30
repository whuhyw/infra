use std::time::Duration;

use chrono::{DateTime, Duration as ChronoDuration, NaiveDate, NaiveTime, TimeZone, Utc};
use chrono_tz::Asia::Shanghai;
use futures::{StreamExt, stream};
use tokio::{sync::watch, time};

use super::application::Electricity;

// This worker owns all background futures. Cancelling a round drops in-flight
// requests/transactions; committed chunks remain resumable in SQLite.
pub async fn run(state: Electricity, mut stop: watch::Receiver<bool>) {
    loop {
        if *stop.borrow() {
            return;
        }
        let more = tokio::select! {
            biased;
            _ = stop.changed() => return,
            more = run_round(&state, Utc::now()) => more,
        };
        if more {
            continue;
        }
        let mut wait = duration_until_next_run(
            Utc::now(),
            state.config.scheduled_time.0,
            state.config.scheduled_time.1,
        );
        // Polling is also a fallback if a status/checkpoint write failed.
        wait = wait.min(state.config.retry_interval.max(Duration::from_secs(1)));
        if let Some(retry) = state.next_retry_delay().await {
            wait = wait.min(retry);
        }
        tokio::select! {
            biased;
            _ = stop.changed() => return,
            _ = state.wake.notified() => {},
            _ = time::sleep(wait.max(Duration::from_millis(50))) => {},
        }
    }
}

pub async fn run_round(state: &Electricity, now: DateTime<Utc>) -> bool {
    let date = now.with_timezone(&Shanghai).date_naive();
    let due_date = due_date(now, state.config.scheduled_time);
    let concurrency = state.config.max_concurrent.max(1);
    let mut more = false;
    match state.store.subscriptions().await {
        Ok(subscriptions) => {
            let results = stream::iter(subscriptions)
                .map(|room| async move {
                    match state.collect(&room.room_id, date, due_date).await {
                        Ok(more) => more,
                        Err(error) => {
                            tracing::error!(room_id = %room.room_id, %error, "scheduled collection failed; retry queued");
                            false
                        }
                    }
                })
                .buffer_unordered(concurrency)
                .collect::<Vec<_>>()
                .await;
            more |= results.into_iter().any(|more| more);
        }
        Err(error) => tracing::error!(%error, "failed to list subscriptions"),
    }
    match state.store.pending_backfills().await {
        Ok(jobs) => {
            let results = stream::iter(jobs)
                .map(|job| async move {
                    match state.backfill(&job.room_id).await {
                        Ok(more) => more,
                        Err(error) => {
                            tracing::error!(room_id = %job.room_id, %error, "backfill failed; retry queued");
                            false
                        }
                    }
                })
                .buffer_unordered(concurrency)
                .collect::<Vec<_>>()
                .await;
            more |= results.into_iter().any(|more| more);
        }
        Err(error) => tracing::error!(%error, "failed to list backfills"),
    }
    more
}

fn due_date(now: DateTime<Utc>, scheduled_time: (u32, u32)) -> NaiveDate {
    let local = now.with_timezone(&Shanghai);
    let run_time =
        NaiveTime::from_hms_opt(scheduled_time.0, scheduled_time.1, 0).unwrap_or(NaiveTime::MIN);
    if local.time() < run_time {
        return local.date_naive() - ChronoDuration::days(1);
    }
    local.date_naive()
}

fn duration_until_next_run(now: DateTime<Utc>, hour: u32, minute: u32) -> Duration {
    let local = now.with_timezone(&Shanghai);
    let run_time = NaiveTime::from_hms_opt(hour, minute, 0).unwrap_or(NaiveTime::MIN);
    let mut next_date = local.date_naive();
    if next_date.and_time(run_time) <= local.naive_local() {
        next_date += ChronoDuration::days(1);
    }
    let next = Shanghai
        .from_local_datetime(&next_date.and_time(run_time))
        .single()
        .expect("Asia/Shanghai local time is unambiguous")
        .with_timezone(&Utc);
    (next - now).to_std().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheduled_date_and_next_run_obey_shanghai_time() {
        let before = DateTime::parse_from_rfc3339("2026-07-28T01:59:59+08:00")
            .unwrap()
            .to_utc();
        let at = before + ChronoDuration::seconds(1);
        assert_eq!(due_date(before, (2, 0)).to_string(), "2026-07-27");
        assert_eq!(due_date(at, (2, 0)).to_string(), "2026-07-28");
        assert_eq!(
            duration_until_next_run(before, 2, 0),
            Duration::from_secs(1)
        );
        assert_eq!(
            duration_until_next_run(at, 2, 0),
            Duration::from_secs(86400)
        );
    }
}
