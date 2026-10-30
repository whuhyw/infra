use async_trait::async_trait;
use chrono::NaiveDate;

use super::{
    Result,
    model::{
        ArchitectureSummary, AreaSummary, DayUsageItem, ReserveInfo, RoomMeterInfo, RoomSummary,
    },
};

#[async_trait]
pub trait WhuGateway: Send + Sync {
    async fn get_room_meter_info(&self, room_id: &str) -> Result<RoomMeterInfo>;
    async fn get_reserve(&self, meter_id: &str) -> Result<ReserveInfo>;
    async fn get_meter_day_value(
        &self,
        meter_id: &str,
        start_date: NaiveDate,
        end_date: NaiveDate,
    ) -> Result<Vec<DayUsageItem>>;
}

#[async_trait]
impl WhuGateway for crate::WhuApi {
    async fn get_room_meter_info(&self, room_id: &str) -> Result<RoomMeterInfo> {
        crate::WhuApi::get_room_meter_info(self, room_id).await
    }

    async fn get_reserve(&self, meter_id: &str) -> Result<ReserveInfo> {
        crate::WhuApi::get_reserve(self, meter_id).await
    }

    async fn get_meter_day_value(
        &self,
        meter_id: &str,
        start_date: NaiveDate,
        end_date: NaiveDate,
    ) -> Result<Vec<DayUsageItem>> {
        crate::WhuApi::get_meter_day_value(self, meter_id, start_date, end_date).await
    }
}

#[async_trait]
pub trait RoomDirectory: Send + Sync {
    async fn get_areas(&self) -> Result<Vec<AreaSummary>>;
    async fn get_architectures(&self, area_id: &str) -> Result<Vec<ArchitectureSummary>>;
    async fn get_rooms(&self, building_id: &str, floor: i32) -> Result<Vec<RoomSummary>>;
}

#[async_trait]
impl RoomDirectory for crate::WhuApi {
    async fn get_areas(&self) -> Result<Vec<AreaSummary>> {
        crate::WhuApi::get_areas(self).await
    }

    async fn get_architectures(&self, area_id: &str) -> Result<Vec<ArchitectureSummary>> {
        crate::WhuApi::get_architectures(self, area_id).await
    }

    async fn get_rooms(&self, building_id: &str, floor: i32) -> Result<Vec<RoomSummary>> {
        crate::WhuApi::get_rooms(self, building_id, floor).await
    }
}
