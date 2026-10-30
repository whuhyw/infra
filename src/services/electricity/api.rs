use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderValue, StatusCode, header::LOCATION},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use chrono::NaiveDate;

use super::{
    application::{Electricity, today},
    dto::{
        AreaDto, BackfillStatusDto, BalanceDto, BuildingDto, DateQuery, ErrorBody, FloorQuery,
        HealthDto, RefreshDto, RoomDto, SubscribeRequest, SubscriptionResponse, TrendDto,
        TrendQuery, TrendValue, UsageDto, UsageValue,
    },
};

pub fn router(state: Electricity) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/api/areas", get(areas))
        .route("/api/areas/{area_id}/buildings", get(buildings))
        .route("/api/buildings/{building_id}/rooms", get(rooms))
        .route("/api/rooms", post(subscribe))
        .route(
            "/api/rooms/{room_id}/backfill",
            get(backfill_status).post(retry_backfill),
        )
        .route("/api/rooms/{room_id}/balance", get(balance))
        .route("/api/rooms/{room_id}/daily-usage", get(daily_usage))
        .route("/api/rooms/{room_id}/trend", get(trend))
        .route("/api/rooms/{room_id}/refresh", post(refresh))
        .with_state(state)
}

#[derive(Debug)]
struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(ErrorBody { error: self.1 })).into_response()
    }
}

fn internal(error: crate::Error) -> ApiError {
    let status = match &error {
        crate::Error::NotSubscribed => Some(StatusCode::NOT_FOUND),
        crate::Error::AlreadySubscribed | crate::Error::BackfillNotRetryable => {
            Some(StatusCode::CONFLICT)
        }
        crate::Error::RefreshDisabled => Some(StatusCode::SERVICE_UNAVAILABLE),
        crate::Error::RefreshLimited => Some(StatusCode::TOO_MANY_REQUESTS),
        _ => None,
    };
    if let Some(status) = status {
        return ApiError(status, error.to_string());
    }
    tracing::error!(error = %error, "request failed");
    let status = match error {
        crate::Error::Database(_) | crate::Error::Migration(_) => StatusCode::INTERNAL_SERVER_ERROR,
        _ => StatusCode::BAD_GATEWAY,
    };
    ApiError(status, "上游服务或数据库暂时不可用".into())
}

fn invalid_query(message: &str) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, message.into())
}

async fn areas(State(state): State<Electricity>) -> Result<Json<Vec<AreaDto>>, ApiError> {
    state
        .rooms
        .get_areas()
        .await
        .map(|items| Json(items.into_iter().map(AreaDto::from).collect()))
        .map_err(internal)
}

async fn buildings(
    State(state): State<Electricity>,
    Path(area_id): Path<String>,
) -> Result<Json<Vec<BuildingDto>>, ApiError> {
    state
        .rooms
        .get_architectures(&area_id)
        .await
        .map(|items| Json(items.into_iter().map(BuildingDto::from).collect()))
        .map_err(internal)
}

async fn rooms(
    State(state): State<Electricity>,
    Path(building_id): Path<String>,
    query: Result<Query<FloorQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<Vec<RoomDto>>, ApiError> {
    let Query(query) = query.map_err(|_| invalid_query("floor 必须是正整数"))?;
    if query.floor < 1 {
        return Err(ApiError(StatusCode::BAD_REQUEST, "楼层号必须大于 0".into()));
    }
    state
        .rooms
        .get_rooms(&building_id, query.floor)
        .await
        .map(|items| Json(items.into_iter().map(RoomDto::from).collect()))
        .map_err(internal)
}

async fn subscribe(
    State(state): State<Electricity>,
    body: Result<Json<SubscribeRequest>, axum::extract::rejection::JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = body.map_err(|_| invalid_query("请求体必须是有效 JSON"))?;
    let room_id = request.room_id.trim();
    if room_id.is_empty() || !room_id.chars().all(|character| character.is_ascii_digit()) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "roomId 必须是数字字符串".into(),
        ));
    }
    let (subscription, balance) = state.subscribe(room_id).await.map_err(internal)?;

    let response = SubscriptionResponse {
        room_id: room_id.to_owned(),
        room_name: subscription.room_name,
        subscribed_at: subscription.subscribed_at,
        balance,
        backfill_status: "pending".into(),
    };
    let mut response = (StatusCode::ACCEPTED, Json(response)).into_response();
    response.headers_mut().insert(
        LOCATION,
        HeaderValue::from_str(&format!("/api/rooms/{room_id}/backfill")).unwrap(),
    );
    Ok(response)
}

async fn backfill_status(
    State(state): State<Electricity>,
    Path(room_id): Path<String>,
) -> Result<Json<BackfillStatusDto>, ApiError> {
    match state.store.sync_state(&room_id).await.map_err(internal)? {
        Some(job) => Ok(Json(BackfillStatusDto::from(job))),
        None => Err(ApiError(
            StatusCode::NOT_FOUND,
            "未找到该房间的回填任务".into(),
        )),
    }
}

async fn retry_backfill(
    State(state): State<Electricity>,
    Path(room_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    state.retry_backfill(&room_id).await.map_err(internal)?;
    Ok(StatusCode::ACCEPTED)
}

async fn balance(
    State(state): State<Electricity>,
    Path(room_id): Path<String>,
) -> Result<Json<BalanceDto>, ApiError> {
    match state
        .store
        .latest_balance(&room_id)
        .await
        .map_err(internal)?
    {
        Some(row) => Ok(Json(BalanceDto::from(row))),
        None => Err(ApiError(
            StatusCode::NOT_FOUND,
            "暂无该房间的余额数据".into(),
        )),
    }
}

fn parse_date(value: &str) -> Result<NaiveDate, ApiError> {
    NaiveDate::parse_from_str(value, "%Y-%m-%d")
        .ok()
        .filter(|date| date.format("%Y-%m-%d").to_string() == value)
        .ok_or_else(|| ApiError(StatusCode::BAD_REQUEST, "日期格式必须为 yyyy-MM-dd".into()))
}

async fn daily_usage(
    State(state): State<Electricity>,
    Path(room_id): Path<String>,
    query: Result<Query<DateQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<UsageDto>, ApiError> {
    let Query(query) = query.map_err(|_| invalid_query("必须提供 date 参数"))?;
    let date = parse_date(&query.date)?;
    if date > today() {
        return Err(ApiError(StatusCode::BAD_REQUEST, "不能查询未来日期".into()));
    }
    match state
        .store
        .usage_for_date(&room_id, date)
        .await
        .map_err(internal)?
    {
        Some(row) => Ok(Json(UsageDto::from(row))),
        None => Err(ApiError(
            StatusCode::NOT_FOUND,
            "暂无该日期的用量数据".into(),
        )),
    }
}

async fn trend(
    State(state): State<Electricity>,
    Path(room_id): Path<String>,
    query: Result<Query<TrendQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Json<TrendDto>, ApiError> {
    let Query(query) = query.map_err(|_| invalid_query("必须提供 startDate 和 endDate 参数"))?;
    let start = parse_date(&query.start_date)?;
    let end = parse_date(&query.end_date)?;
    if start > end {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "startDate 不能晚于 endDate".into(),
        ));
    }
    let (usage, balance) = state
        .store
        .trend(&room_id, start, end)
        .await
        .map_err(internal)?;
    Ok(Json(TrendDto {
        room_id,
        start_date: start.to_string(),
        end_date: end.to_string(),
        usage: usage
            .iter()
            .map(|row| TrendValue {
                date: row.date.clone(),
                value: row.usage,
            })
            .collect(),
        cost: usage
            .into_iter()
            .map(|row| TrendValue {
                date: row.date,
                value: row.cost,
            })
            .collect(),
        balance: balance
            .into_iter()
            .map(|row| TrendValue {
                date: row.date,
                value: row.balance,
            })
            .collect(),
    }))
}

async fn refresh(
    State(state): State<Electricity>,
    Path(room_id): Path<String>,
) -> Result<Json<RefreshDto>, ApiError> {
    let (reserve, usage) = state.refresh(&room_id).await.map_err(internal)?;
    Ok(Json(RefreshDto {
        room_id,
        balance: reserve.balance,
        usage: usage.map(UsageValue::from),
    }))
}

async fn health(State(state): State<Electricity>) -> Result<Json<HealthDto>, ApiError> {
    let count = state.store.room_count().await.map_err(internal)?;
    let last = state.last_scheduled_run.read().await.clone();
    Ok(Json(HealthDto {
        status: "healthy",
        db_connected: true,
        last_scheduled_run: last,
        subscribed_rooms: count,
    }))
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode},
    };
    use chrono::NaiveDate;
    use chrono::Utc;
    use tower::ServiceExt;

    use super::super::{
        WhuApiOptions,
        config::AppConfig,
        model::{
            ArchitectureSummary, AreaSummary, DayUsageItem, ReserveInfo, RoomMeterInfo, RoomSummary,
        },
        ports::{RoomDirectory, WhuGateway},
        store::Store,
    };
    use super::{Electricity, router, today};

    struct FakeWhu;

    #[async_trait::async_trait]
    impl WhuGateway for FakeWhu {
        async fn get_room_meter_info(&self, room_id: &str) -> crate::Result<RoomMeterInfo> {
            Ok(RoomMeterInfo {
                room_id: room_id.into(),
                room_name: "test room".into(),
                meter_id: "meter".into(),
            })
        }
        async fn get_reserve(&self, _: &str) -> crate::Result<ReserveInfo> {
            Ok(ReserveInfo {
                balance: 42.5,
                cumulative_usage: 10.0,
                read_time: String::new(),
            })
        }
        async fn get_meter_day_value(
            &self,
            _: &str,
            _: NaiveDate,
            _: NaiveDate,
        ) -> crate::Result<Vec<DayUsageItem>> {
            Ok(Vec::new())
        }
    }

    struct FakeRooms;

    #[async_trait::async_trait]
    impl RoomDirectory for FakeRooms {
        async fn get_areas(&self) -> crate::Result<Vec<AreaSummary>> {
            Ok(Vec::new())
        }
        async fn get_architectures(&self, _: &str) -> crate::Result<Vec<ArchitectureSummary>> {
            Ok(Vec::new())
        }
        async fn get_rooms(&self, _: &str, _: i32) -> crate::Result<Vec<RoomSummary>> {
            Ok(Vec::new())
        }
    }

    async fn test_state() -> Electricity {
        let store = Store::connect("sqlite::memory:").await.unwrap();
        Electricity::new(
            store.clone(),
            Arc::new(FakeWhu),
            Arc::new(FakeRooms),
            AppConfig {
                bind_address: "127.0.0.1:0".into(),
                database_url: "sqlite::memory:".into(),
                whu: WhuApiOptions::default(),
                refresh_interval: Duration::from_secs(1800),
                refresh_enabled: true,
                scheduled_time: (2, 0),
                retry_interval: Duration::from_secs(900),
                max_concurrent: 5,
                backfill_chunk_days: 100,
            },
        )
    }

    async fn test_app() -> (axum::Router, Store) {
        let state = test_state().await;
        (router(state.clone()), state.store)
    }

    #[tokio::test]
    async fn balance_query_reads_database_without_rate_limiting() {
        let (app, store) = test_app().await;
        store
            .insert_subscription("314", "room", "meter", 42.5, &today().to_string())
            .await
            .unwrap();
        let first = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/rooms/314/balance")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(first.status(), StatusCode::OK);
        let body = to_bytes(first.into_body(), usize::MAX).await.unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap()["balance"],
            42.5
        );

        let second = app
            .oneshot(
                Request::builder()
                    .uri("/api/rooms/314/balance")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(second.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn malformed_query_uses_standard_error_body() {
        let (app, _) = test_app().await;
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/buildings/1/rooms?floor=x")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert!(serde_json::from_slice::<serde_json::Value>(&body).unwrap()["error"].is_string());
    }

    #[tokio::test]
    async fn empty_trend_returns_three_empty_series() {
        let (app, _) = test_app().await;
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/rooms/314/trend?startDate=2026-07-01&endDate=2026-07-07")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["usage"].as_array().unwrap().len(), 0);
        assert_eq!(json["cost"].as_array().unwrap().len(), 0);
        assert_eq!(json["balance"].as_array().unwrap().len(), 0);
    }

    #[tokio::test]
    async fn future_usage_date_is_rejected() {
        let (app, _) = test_app().await;
        let future = (Utc::now().date_naive() + chrono::Duration::days(1)).to_string();
        let response = app
            .oneshot(
                Request::builder()
                    .uri(format!("/api/rooms/314/daily-usage?date={future}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn refresh_updates_database_from_whu_values() {
        let (app, store) = test_app().await;
        store
            .insert_subscription("314", "room", "meter", 42.5, &today().to_string())
            .await
            .unwrap();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/rooms/314/refresh")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let second = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/rooms/314/refresh")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(second.status(), StatusCode::TOO_MANY_REQUESTS);
        let row = store.latest_balance("314").await.unwrap().unwrap();
        assert_eq!(row.balance, 42.5);
    }

    #[tokio::test]
    async fn subscription_returns_accepted_and_persists_backfill_job() {
        let state = test_state().await;
        let store = state.store.clone();
        let app = router(state.clone());
        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/rooms")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"roomId":"00123"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
        assert_eq!(response.headers()["location"], "/api/rooms/00123/backfill");
        let job = store.sync_state("00123").await.unwrap().unwrap();
        assert_eq!(job.backfill_status, "pending");
        super::super::scheduler::run_round(&state, Utc::now()).await;
        assert_eq!(
            store
                .sync_state("00123")
                .await
                .unwrap()
                .unwrap()
                .backfill_status,
            "completed"
        );
        assert_eq!(
            store
                .latest_balance("00123")
                .await
                .unwrap()
                .unwrap()
                .balance,
            42.5
        );
    }
}
