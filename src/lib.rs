mod services;

pub use services::electricity::{
    ArchitectureSummary, AreaSummary, DayUsageItem, Error, ReserveInfo, Result, RoomMeterInfo,
    RoomSummary, WhuApi, WhuApiOptions, whu_api,
};

pub async fn run_server() -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    services::electricity::run().await
}
