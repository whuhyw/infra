//! Typed application values and persisted transaction models.
//! No HTTP/WHU field names or serialization policy belongs here.

use chrono::NaiveDate;
use sqlx::FromRow;

#[derive(Clone, Debug, PartialEq)]
pub struct RoomMeterInfo {
    pub room_id: String,
    pub room_name: String,
    pub meter_id: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReserveInfo {
    pub balance: f64,
    pub cumulative_usage: f64,
    pub read_time: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DayUsageItem {
    pub date: NaiveDate,
    pub usage: f64,
    pub cost: f64,
    pub start_reading: String,
    pub end_reading: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AreaSummary {
    pub area_id: String,
    pub area_name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchitectureSummary {
    pub architecture_id: String,
    pub architecture_name: String,
    pub story_count: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomSummary {
    pub room_no: String,
    pub room_name: String,
}

#[derive(Clone, Debug, FromRow)]
pub struct Subscription {
    pub room_id: String,
    pub room_name: String,
    pub meter_id: String,
    pub subscribed_at: String,
}

#[derive(Clone, Debug, FromRow)]
pub struct RoomSyncState {
    pub room_id: String,
    pub usage_through: Option<NaiveDate>,
    pub daily_completed_on: Option<NaiveDate>,
    pub backfill_next_end: Option<NaiveDate>,
    pub backfill_status: String,
    pub backfill_started_at: Option<String>,
    pub backfill_updated_at: String,
    pub backfill_error: Option<String>,
}

#[derive(Clone, Debug, FromRow)]
pub struct BalanceRow {
    pub room_id: String,
    pub date: String,
    pub balance: f64,
}

#[derive(Clone, Debug, FromRow)]
pub struct UsageRow {
    pub room_id: String,
    pub date: String,
    pub usage: f64,
    pub cost: f64,
}
