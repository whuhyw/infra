use std::{
    collections::HashSet,
    sync::{
        Mutex as StdMutex,
        atomic::{AtomicBool, Ordering},
    },
};

use super::*;
use crate::services::electricity::{api, scheduler};
use crate::{ArchitectureSummary, AreaSummary, RoomMeterInfo, RoomSummary, WhuApiOptions};

#[derive(Default)]
struct FakeWhu {
    failures: StdMutex<HashSet<String>>,
    invalid_usage: AtomicBool,
    block_usage: AtomicBool,
    usage_started: Notify,
    calls: StdMutex<Vec<(String, NaiveDate, NaiveDate)>>,
}

#[async_trait::async_trait]
impl WhuGateway for FakeWhu {
    async fn get_room_meter_info(&self, room: &str) -> Result<RoomMeterInfo> {
        Ok(RoomMeterInfo {
            room_id: room.into(),
            room_name: "room".into(),
            meter_id: room.into(),
        })
    }

    async fn get_reserve(&self, meter: &str) -> Result<ReserveInfo> {
        if self.failures.lock().unwrap().contains(meter) {
            return Err(Error::InvalidData("private upstream diagnostics".into()));
        }
        Ok(ReserveInfo {
            balance: 99.0,
            cumulative_usage: 100.0,
            read_time: String::new(),
        })
    }

    async fn get_meter_day_value(
        &self,
        meter: &str,
        start: NaiveDate,
        end: NaiveDate,
    ) -> Result<Vec<DayUsageItem>> {
        self.calls.lock().unwrap().push((meter.into(), start, end));
        if self.block_usage.load(Ordering::SeqCst) {
            self.usage_started.notify_one();
            std::future::pending::<()>().await;
        }
        if self.failures.lock().unwrap().contains(meter) {
            return Err(Error::InvalidData("private upstream diagnostics".into()));
        }
        let history_start = today() - chrono::Duration::days(10);
        Ok(start
            .iter_days()
            .take_while(|date| *date <= end)
            .filter(|date| *date >= history_start)
            .map(|date| DayUsageItem {
                date: if self.invalid_usage.load(Ordering::SeqCst) {
                    end + chrono::Duration::days(1)
                } else {
                    date
                },
                usage: 1.5,
                cost: 0.9,
                start_reading: String::new(),
                end_reading: String::new(),
            })
            .collect())
    }
}

#[async_trait::async_trait]
impl RoomDirectory for FakeWhu {
    async fn get_areas(&self) -> Result<Vec<AreaSummary>> {
        Ok(Vec::new())
    }
    async fn get_architectures(&self, _: &str) -> Result<Vec<ArchitectureSummary>> {
        Ok(Vec::new())
    }
    async fn get_rooms(&self, _: &str, _: i32) -> Result<Vec<RoomSummary>> {
        Ok(Vec::new())
    }
}

async fn setup() -> (Electricity, Arc<FakeWhu>) {
    let fake = Arc::new(FakeWhu::default());
    let state = Electricity::new(
        Store::connect("sqlite::memory:").await.unwrap(),
        fake.clone(),
        fake.clone(),
        AppConfig {
            bind_address: "127.0.0.1:0".into(),
            database_url: "sqlite::memory:".into(),
            whu: WhuApiOptions::default(),
            refresh_interval: Duration::from_secs(1800),
            refresh_enabled: true,
            scheduled_time: (0, 0),
            retry_interval: Duration::from_secs(900),
            max_concurrent: 1,
            backfill_chunk_days: 2,
        },
    );
    (state, fake)
}

async fn subscribe_at(state: &Electricity, room: &str, date: NaiveDate) {
    state
        .store
        .insert_subscription(room, "room", room, 10.0, &date.to_string())
        .await
        .unwrap();
}

#[tokio::test]
async fn failing_room_does_not_block_healthy_room_or_next_day() {
    let (state, fake) = setup().await;
    let date = today();
    subscribe_at(&state, "001", date).await;
    subscribe_at(&state, "002", date).await;
    fake.failures.lock().unwrap().insert("001".into());

    tokio::time::timeout(
        Duration::from_secs(2),
        scheduler::run_round(&state, Utc::now()),
    )
    .await
    .unwrap();
    let failed = state.store.sync_state("001").await.unwrap().unwrap();
    assert!(state.next_retry_delay().await.is_some());
    assert!(failed.daily_completed_on.is_none());
    assert_eq!(
        state
            .store
            .sync_state("002")
            .await
            .unwrap()
            .unwrap()
            .daily_completed_on,
        Some(date)
    );
    assert!(
        state
            .store
            .usage_for_date("002", date - chrono::Duration::days(1))
            .await
            .unwrap()
            .is_some()
    );

    state
        .collect(
            "002",
            date + chrono::Duration::days(1),
            date + chrono::Duration::days(1),
        )
        .await
        .unwrap();
    assert_eq!(
        state
            .store
            .sync_state("002")
            .await
            .unwrap()
            .unwrap()
            .daily_completed_on,
        Some(date + chrono::Duration::days(1))
    );
}

#[tokio::test]
async fn downtime_is_caught_up_in_committed_chunks_without_fabricating_balances() {
    let (state, _) = setup().await;
    let date = today();
    let subscribed = date - chrono::Duration::days(4);
    subscribe_at(&state, "001", subscribed).await;
    assert!(state.collect("001", date, date).await.unwrap());
    let through = state
        .store
        .sync_state("001")
        .await
        .unwrap()
        .unwrap()
        .usage_through
        .unwrap();
    assert_eq!(through, subscribed);

    // Recompose over the same database, simulating loss of all in-memory state.
    let restarted = Electricity::new(
        state.store.clone(),
        state.whu.clone(),
        state.rooms.clone(),
        state.config.clone(),
    );
    while restarted.collect("001", date, date).await.unwrap() {}
    for offset in 1..=5 {
        assert!(
            state
                .store
                .usage_for_date("001", date - chrono::Duration::days(offset))
                .await
                .unwrap()
                .is_some()
        );
    }
    let (_, balances) = state.store.trend("001", subscribed, date).await.unwrap();
    assert_eq!(balances.len(), 2);
    assert_eq!(balances[0].date, subscribed.to_string());
    assert_eq!(balances[1].date, date.to_string());
}

#[tokio::test]
async fn failed_backfill_can_retry_and_restart_from_its_last_committed_chunk() {
    let (state, fake) = setup().await;
    subscribe_at(&state, "001", today()).await;
    assert!(state.backfill("001").await.unwrap());
    let next_end = state
        .store
        .sync_state("001")
        .await
        .unwrap()
        .unwrap()
        .backfill_next_end;
    fake.failures.lock().unwrap().insert("001".into());
    assert!(state.backfill("001").await.is_err());
    let job = state.store.sync_state("001").await.unwrap().unwrap();
    assert_eq!(job.backfill_status, "failed");
    assert_eq!(job.backfill_next_end, next_end);
    assert!(!job.backfill_error.unwrap().contains("private"));
    let calls = fake.calls.lock().unwrap().len();
    assert!(!state.backfill("001").await.unwrap());
    assert_eq!(
        fake.calls.lock().unwrap().len(),
        calls,
        "retry delay must prevent upstream calls"
    );

    let restarted = Electricity::new(
        state.store.clone(),
        fake.clone(),
        fake.clone(),
        state.config.clone(),
    );
    fake.failures.lock().unwrap().clear();
    assert!(restarted.next_retry_delay().await.is_none());
    assert!(restarted.backfill("001").await.unwrap());
    assert_eq!(
        fake.calls.lock().unwrap().last().unwrap().2,
        next_end.unwrap()
    );
    while restarted.backfill("001").await.unwrap() {}
    assert_eq!(
        state
            .store
            .sync_state("001")
            .await
            .unwrap()
            .unwrap()
            .backfill_status,
        "completed"
    );
    assert!(matches!(
        restarted.retry_backfill("001").await,
        Err(Error::BackfillNotRetryable)
    ));
}

#[tokio::test]
async fn refresh_validation_failure_changes_neither_balance_nor_usage() {
    let (mut state, fake) = setup().await;
    subscribe_at(&state, "001", today()).await;
    fake.invalid_usage.store(true, Ordering::SeqCst);
    assert!(state.refresh("001").await.is_err());
    assert_eq!(
        state
            .store
            .latest_balance("001")
            .await
            .unwrap()
            .unwrap()
            .balance,
        10.0
    );
    assert!(
        state
            .store
            .usage_for_date("001", today())
            .await
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        state.refresh("001").await,
        Err(Error::RefreshLimited)
    ));
    state.config.refresh_interval = Duration::ZERO;
    fake.invalid_usage.store(false, Ordering::SeqCst);
    state.refresh("001").await.unwrap();
    assert_eq!(
        state
            .store
            .latest_balance("001")
            .await
            .unwrap()
            .unwrap()
            .balance,
        99.0
    );
    state.config.refresh_interval = Duration::from_secs(1800);
    assert!(matches!(
        state.refresh("001").await,
        Err(Error::RefreshLimited)
    ));
}

#[tokio::test]
async fn refresh_and_backfill_share_the_same_room_lock() {
    let (state, fake) = setup().await;
    subscribe_at(&state, "001", today()).await;
    let guard = state.lock_room("001").await;
    let refresh = state.refresh("001");
    let backfill = state.backfill("001");
    tokio::pin!(refresh, backfill);
    assert!(
        tokio::time::timeout(Duration::from_millis(10), &mut refresh)
            .await
            .is_err()
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(10), &mut backfill)
            .await
            .is_err()
    );
    assert!(fake.calls.lock().unwrap().is_empty());
    drop(guard);
    refresh.await.unwrap();
    assert!(backfill.await.unwrap());
}

#[tokio::test]
async fn worker_resumes_running_backfill_and_can_be_stopped_and_joined() {
    let (state, fake) = setup().await;
    subscribe_at(&state, "001", today()).await;
    state
        .store
        .save_collection("001", &[], (today(), 10.0), None, Some(today()))
        .await
        .unwrap();
    fake.block_usage.store(true, Ordering::SeqCst);
    let cursor = state
        .store
        .sync_state("001")
        .await
        .unwrap()
        .unwrap()
        .backfill_next_end;
    let (stop, receive) = tokio::sync::watch::channel(false);
    let worker = tokio::spawn(scheduler::run(state.clone(), receive));
    tokio::time::timeout(Duration::from_secs(1), fake.usage_started.notified())
        .await
        .unwrap();
    stop.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(1), worker)
        .await
        .unwrap()
        .unwrap();
    let interrupted = state.store.sync_state("001").await.unwrap().unwrap();
    assert_eq!(interrupted.backfill_status, "running");
    assert_eq!(interrupted.backfill_next_end, cursor);

    fake.block_usage.store(false, Ordering::SeqCst);
    let (stop, receive) = tokio::sync::watch::channel(false);
    let worker = tokio::spawn(scheduler::run(state.clone(), receive));
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if state
                .store
                .sync_state("001")
                .await
                .unwrap()
                .unwrap()
                .backfill_status
                == "completed"
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    stop.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(1), worker)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn due_failures_are_retried_automatically_without_manual_requeue() {
    let (state, fake) = setup().await;
    subscribe_at(&state, "001", today()).await;
    fake.failures.lock().unwrap().insert("001".into());
    scheduler::run_round(&state, Utc::now()).await;
    assert_eq!(
        state
            .store
            .sync_state("001")
            .await
            .unwrap()
            .unwrap()
            .backfill_status,
        "failed"
    );
    assert!(state.next_retry_delay().await.unwrap() > Duration::ZERO);
    let calls = fake.calls.lock().unwrap().len();
    fake.failures.lock().unwrap().clear();
    scheduler::run_round(&state, Utc::now()).await;
    assert_eq!(fake.calls.lock().unwrap().len(), calls);
    // Expire only the process-local deadlines; no sleeps or database updates.
    let due = Instant::now() - Duration::from_secs(1);
    state
        .collection_retries
        .lock()
        .await
        .insert("001".into(), due);
    state
        .backfill_retries
        .lock()
        .await
        .insert("001".into(), due);
    tokio::time::timeout(Duration::from_secs(2), async {
        while scheduler::run_round(&state, Utc::now()).await {}
    })
    .await
    .unwrap();
    assert_eq!(
        state
            .store
            .sync_state("001")
            .await
            .unwrap()
            .unwrap()
            .backfill_status,
        "completed"
    );
    assert_eq!(
        state
            .store
            .sync_state("001")
            .await
            .unwrap()
            .unwrap()
            .daily_completed_on,
        Some(today())
    );
    assert!(state.next_retry_delay().await.is_none());
}

#[tokio::test]
async fn retry_endpoint_requeues_failed_jobs_without_exposing_diagnostics() {
    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use tower::ServiceExt;

    let (state, fake) = setup().await;
    subscribe_at(&state, "001", today()).await;
    fake.failures.lock().unwrap().insert("001".into());
    assert!(state.backfill("001").await.is_err());
    let app = api::router(state.clone());
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/rooms/001/backfill")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    assert!(
        !String::from_utf8(body.to_vec())
            .unwrap()
            .contains("private")
    );
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/rooms/001/backfill")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let job = state.store.sync_state("001").await.unwrap().unwrap();
    assert_eq!(job.backfill_status, "pending");
    assert!(state.next_retry_delay().await.is_none());
    fake.failures.lock().unwrap().clear();
    assert!(state.backfill("001").await.unwrap());
}

#[tokio::test]
async fn manual_backfill_retry_does_not_clear_collection_wait_and_restart_clears_both() {
    let (state, fake) = setup().await;
    subscribe_at(&state, "001", today()).await;
    fake.failures.lock().unwrap().insert("001".into());
    scheduler::run_round(&state, Utc::now()).await;
    fake.failures.lock().unwrap().clear();
    state.retry_backfill("001").await.unwrap();
    let calls = fake.calls.lock().unwrap().len();
    assert!(!state.collect("001", today(), today()).await.unwrap());
    assert_eq!(fake.calls.lock().unwrap().len(), calls);
    assert!(state.next_retry_delay().await.is_some());
    assert!(state.backfill("001").await.unwrap());

    let restarted = Electricity::new(
        state.store.clone(),
        fake.clone(),
        fake.clone(),
        state.config.clone(),
    );
    assert!(restarted.next_retry_delay().await.is_none());
    assert!(!restarted.collect("001", today(), today()).await.unwrap());
    assert_eq!(
        restarted
            .store
            .sync_state("001")
            .await
            .unwrap()
            .unwrap()
            .daily_completed_on,
        Some(today())
    );
}

#[tokio::test]
async fn failed_backfill_completes_through_http_when_whu_reports_no_more_history() {
    use axum::{
        Json, Router,
        body::{Body, to_bytes},
        http::Request,
        routing::get,
    };
    use serde_json::json;
    use tower::ServiceExt;

    let upstream = Router::new()
        .route("/v3/XINTFLg/SpecialSignIn", get(|| async {
            Json(json!({"Code": 0, "Data": {"Result": 0, "access_Jwt": "header.eyJleHAiOjQxMDI0NDQ4MDB9.sig"}}))
        }))
        .route("/v3/XINTF/GetMeterDayValue", get(|| async {
            Json(json!({"Code": 0, "Data": {"Result": 1, "Code": "200", "Mess": "暂无该表具的日用量信息", "DayValues": null}}))
        }))
        .route("/v3/XINTF/GetReserve", get(|| async {
            Json(json!({"Code": 0, "Data": {"remainPower": "12.5", "ZVlaue": "100"}}))
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (mut state, _) = setup().await;
    state.whu = Arc::new(
        crate::WhuApi::new(WhuApiOptions {
            base_url: format!("http://{}", listener.local_addr().unwrap()),
            ..WhuApiOptions::default()
        })
        .unwrap(),
    );
    let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    subscribe_at(&state, "001", today()).await;
    state.store.fail_backfill("001").await.unwrap();
    let app = api::router(state.clone());
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/rooms/001/backfill")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let initial: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(initial["status"], "failed");

    let (stop, receive) = tokio::sync::watch::channel(false);
    let worker = tokio::spawn(scheduler::run(state, receive));
    let completed = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri("/api/rooms/001/backfill")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let status: serde_json::Value =
                serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap())
                    .unwrap();
            if status["status"] == "completed" {
                break status;
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
    stop.send(true).unwrap();
    worker.await.unwrap();
    server.abort();
    assert_eq!(completed.unwrap()["error"], serde_json::Value::Null);
    let response = app
        .oneshot(
            Request::builder()
                .uri("/api/rooms/001/balance")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let balance: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await.unwrap()).unwrap();
    assert_eq!(balance["balance"], 12.5);
}
