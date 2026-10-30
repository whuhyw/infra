//! InformationProvider HTTP request/response contracts.
//! Model-to-wire conversions belong here, not in transaction models.

use serde::{Deserialize, Serialize};

use super::model::{self, RoomSyncState};

#[derive(Serialize)]
pub struct ErrorBody {
    pub error: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AreaDto {
    pub area_id: String,
    pub area_name: String,
}

impl From<model::AreaSummary> for AreaDto {
    fn from(value: model::AreaSummary) -> Self {
        Self {
            area_id: value.area_id,
            area_name: value.area_name,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildingDto {
    pub architecture_id: String,
    pub architecture_name: String,
    pub story_count: i32,
}

impl From<model::ArchitectureSummary> for BuildingDto {
    fn from(value: model::ArchitectureSummary) -> Self {
        Self {
            architecture_id: value.architecture_id,
            architecture_name: value.architecture_name,
            story_count: value.story_count,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomDto {
    pub room_no: String,
    pub room_name: String,
}

impl From<model::RoomSummary> for RoomDto {
    fn from(value: model::RoomSummary) -> Self {
        Self {
            room_no: value.room_no,
            room_name: value.room_name,
        }
    }
}

#[derive(Deserialize)]
pub struct FloorQuery {
    pub floor: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscribeRequest {
    pub room_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionResponse {
    pub room_id: String,
    pub room_name: String,
    pub subscribed_at: String,
    pub balance: f64,
    pub backfill_status: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackfillStatusDto {
    pub room_id: String,
    pub status: String,
    pub started_at: Option<String>,
    pub updated_at: String,
    pub error: Option<String>,
}

impl From<RoomSyncState> for BackfillStatusDto {
    fn from(state: RoomSyncState) -> Self {
        Self {
            room_id: state.room_id,
            status: state.backfill_status,
            started_at: state.backfill_started_at,
            updated_at: state.backfill_updated_at,
            error: state.backfill_error,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BalanceDto {
    pub room_id: String,
    pub balance: f64,
    pub date: String,
}

impl From<model::BalanceRow> for BalanceDto {
    fn from(row: model::BalanceRow) -> Self {
        Self {
            room_id: row.room_id,
            balance: row.balance,
            date: row.date,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DateQuery {
    pub date: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageDto {
    pub room_id: String,
    pub date: String,
    pub usage: f64,
    pub cost: f64,
}

impl From<model::UsageRow> for UsageDto {
    fn from(row: model::UsageRow) -> Self {
        Self {
            room_id: row.room_id,
            date: row.date,
            usage: row.usage,
            cost: row.cost,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrendQuery {
    pub start_date: String,
    pub end_date: String,
}

#[derive(Serialize)]
pub struct TrendValue {
    pub date: String,
    pub value: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrendDto {
    pub room_id: String,
    pub start_date: String,
    pub end_date: String,
    pub usage: Vec<TrendValue>,
    pub cost: Vec<TrendValue>,
    pub balance: Vec<TrendValue>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshDto {
    pub room_id: String,
    pub balance: f64,
    pub usage: Option<UsageValue>,
}

#[derive(Serialize)]
pub struct UsageValue {
    pub date: String,
    pub usage: f64,
    pub cost: f64,
}

impl From<model::DayUsageItem> for UsageValue {
    fn from(value: model::DayUsageItem) -> Self {
        Self {
            date: value.date.to_string(),
            usage: value.usage,
            cost: value.cost,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthDto {
    pub status: &'static str,
    pub db_connected: bool,
    pub last_scheduled_run: Option<String>,
    pub subscribed_rooms: i64,
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;
    use serde_json::json;

    use super::*;

    #[test]
    fn directory_dtos_preserve_the_existing_http_field_names() {
        let area = AreaDto::from(model::AreaSummary {
            area_id: "001".into(),
            area_name: "area".into(),
        });
        assert_eq!(
            serde_json::to_value(area).unwrap(),
            json!({"areaId": "001", "areaName": "area"})
        );
        let building = BuildingDto::from(model::ArchitectureSummary {
            architecture_id: "002".into(),
            architecture_name: "building".into(),
            story_count: 7,
        });
        assert_eq!(
            serde_json::to_value(building).unwrap(),
            json!({"architectureId": "002", "architectureName": "building", "storyCount": 7})
        );
        let room = RoomDto::from(model::RoomSummary {
            room_no: "003".into(),
            room_name: "room".into(),
        });
        assert_eq!(
            serde_json::to_value(room).unwrap(),
            json!({"roomNo": "003", "roomName": "room"})
        );
    }

    #[test]
    fn backfill_dto_does_not_expose_transaction_checkpoints() {
        let value = BackfillStatusDto::from(RoomSyncState {
            room_id: "001".into(),
            backfill_status: "pending".into(),
            backfill_started_at: None,
            backfill_updated_at: "2026-07-28T00:00:00Z".into(),
            backfill_error: None,
            backfill_next_end: NaiveDate::from_ymd_opt(2026, 7, 27),
            usage_through: NaiveDate::from_ymd_opt(2026, 7, 26),
            daily_completed_on: NaiveDate::from_ymd_opt(2026, 7, 27),
        });
        assert_eq!(
            serde_json::to_value(value).unwrap(),
            json!({
                "roomId": "001", "status": "pending", "startedAt": null,
                "updatedAt": "2026-07-28T00:00:00Z", "error": null
            })
        );
    }

    #[test]
    fn usage_dto_formats_model_dates_without_exposing_meter_readings() {
        let value = UsageValue::from(model::DayUsageItem {
            date: NaiveDate::from_ymd_opt(2026, 7, 28).unwrap(),
            usage: 1.5,
            cost: 0.9,
            start_reading: "10".into(),
            end_reading: "11.5".into(),
        });
        assert_eq!(
            serde_json::to_value(value).unwrap(),
            json!({"date": "2026-07-28", "usage": 1.5, "cost": 0.9})
        );
    }
}
