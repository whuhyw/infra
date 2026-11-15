//! Private WHU wire formats and their parsing rules, never database models.

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
#[serde(bound(deserialize = "T: serde::Deserialize<'de>"))]
pub struct WhuApiResponse<T> {
    #[serde(rename = "Code", alias = "code")]
    pub code: i32,
    #[serde(rename = "Mess", alias = "mess", default)]
    pub message: String,
    #[serde(rename = "Data", alias = "data", default)]
    pub data: Option<T>,
}

#[derive(Debug, Deserialize)]
pub struct SignInData {
    #[serde(rename = "access_Jwt", default)]
    pub access_jwt: String,
    #[serde(rename = "refresh_Jwt", default)]
    #[allow(dead_code)]
    pub refresh_jwt: String,
    #[serde(rename = "Result", default)]
    pub result: i32,
    #[serde(rename = "Msg", default)]
    pub message: String,
}

#[derive(Debug, Deserialize)]
pub struct RoomMeterData {
    #[serde(rename = "roomInfo", default)]
    pub room_info: Option<RoomInfoData>,
    #[serde(rename = "meterList", default)]
    pub meter_list: Vec<MeterItem>,
    #[serde(rename = "Result", default)]
    pub result: i32,
    #[serde(rename = "Msg", default)]
    pub message: String,
}

#[derive(Debug, Deserialize)]
pub struct RoomInfoData {
    #[serde(rename = "RoomEntierName", default)]
    pub full_name: String,
}

#[derive(Debug, Deserialize)]
pub struct MeterItem {
    #[serde(rename = "meterId", default)]
    pub meter_id: String,
}

#[derive(Debug, Deserialize)]
pub struct ReserveData {
    #[serde(rename = "remainPower")]
    pub remain_power: String,
    #[serde(rename = "ZVlaue")]
    pub cumulative_usage: String,
    #[serde(rename = "readTime", default)]
    pub read_time: String,
}

#[derive(Debug, Deserialize)]
pub struct DayUsageData {
    // The field must be present, but WHU uses null for its explicit no-data
    // business response. Do not treat a missing field as an empty collection.
    #[serde(rename = "DayValues", deserialize_with = "Option::deserialize")]
    pub day_values: Option<Vec<DayValueRaw>>,
    #[serde(rename = "Result")]
    pub result: i32,
    #[serde(rename = "Code")]
    pub code: String,
    #[serde(rename = "Msg", alias = "Mess", default)]
    pub message: String,
}

#[derive(Debug, Deserialize)]
pub struct DayValueRaw {
    #[serde(rename = "dayValue")]
    pub day_value: String,
    #[serde(rename = "dayUseMeony")]
    pub day_use_money: String,
    #[serde(rename = "StarZValueZY", default)]
    pub start_reading: String,
    #[serde(rename = "EndZValueZY", default)]
    pub end_reading: String,
    #[serde(rename = "curDayTime")]
    pub date: String,
}

#[derive(Debug, Deserialize)]
pub struct AreaData {
    #[serde(rename = "areaInfoList", default)]
    pub areas: Vec<AreaRaw>,
}

#[derive(Debug, Deserialize)]
pub struct AreaRaw {
    #[serde(rename = "AreaID", default)]
    pub id: String,
    #[serde(rename = "AreaName", default)]
    pub name: String,
}

#[derive(Debug, Deserialize)]
pub struct ArchitectureData {
    #[serde(rename = "architectureInfoList", default)]
    pub architectures: Vec<ArchitectureRaw>,
    #[serde(rename = "Result", default)]
    pub result: i32,
}

#[derive(Debug, Deserialize)]
pub struct ArchitectureRaw {
    #[serde(rename = "ArchitectureID", default)]
    pub id: String,
    #[serde(rename = "ArchitectureName", default)]
    pub name: String,
    #[serde(rename = "ArchitectureStorys", default)]
    pub stories: i32,
}

#[derive(Debug, Deserialize)]
pub struct RoomListData {
    #[serde(rename = "roomInfoList", default)]
    pub rooms: Vec<RoomRaw>,
}

#[derive(Debug, Deserialize)]
pub struct RoomRaw {
    #[serde(rename = "RoomNo", default)]
    pub number: String,
    #[serde(rename = "RoomName", default)]
    pub name: String,
}

pub fn parse_number(value: &str) -> crate::Result<f64> {
    value
        .parse::<f64>()
        .ok()
        .filter(|number| number.is_finite())
        .ok_or_else(|| crate::Error::InvalidData("invalid numeric value".into()))
}

pub fn format_date(date: NaiveDate) -> String {
    format!("{}-{}-{}", date.year(), date.month(), date.day())
}

pub fn parse_api_date(value: &str) -> Option<NaiveDate> {
    [
        "%Y-%m-%d",
        "%Y/%m/%d",
        "%Y-%m-%d %H:%M:%S",
        "%Y/%m/%d %H:%M:%S",
    ]
    .iter()
    .find_map(|format| NaiveDate::parse_from_str(value, format).ok())
    .or_else(|| {
        ["%Y-%m-%d %H:%M:%S", "%Y/%m/%d %H:%M:%S"]
            .iter()
            .find_map(|format| {
                chrono::NaiveDateTime::parse_from_str(value, format)
                    .ok()
                    .map(|dt| dt.date())
            })
    })
}

use chrono::Datelike;

#[derive(Serialize)]
pub struct RoomIdQuery<'a> {
    #[serde(rename = "RoomID")]
    pub room_id: &'a str,
}

#[derive(Serialize)]
pub struct MeterQuery<'a> {
    #[serde(rename = "MeterID")]
    pub meter_id: &'a str,
}

#[derive(Serialize)]
pub struct DayValueQuery<'a> {
    #[serde(rename = "MeterID")]
    pub meter_id: &'a str,
    #[serde(rename = "startDate")]
    pub start_date: String,
    #[serde(rename = "endDate")]
    pub end_date: String,
}

#[derive(Serialize)]
pub struct AreaQuery<'a> {
    #[serde(rename = "AreaID")]
    pub area_id: &'a str,
}

#[derive(Serialize)]
pub struct RoomQuery<'a> {
    #[serde(rename = "ArchitectureID")]
    pub building_id: &'a str,
    #[serde(rename = "Floor")]
    pub floor: i32,
}

#[derive(Serialize)]
pub struct SignInQuery<'a> {
    pub p1: &'a str,
    pub p2: &'a str,
    pub p3: &'a str,
    pub t: i64,
    pub s: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_api_dates_without_zero_padding() {
        let date = NaiveDate::from_ymd_opt(2026, 7, 8).unwrap();
        assert_eq!(format_date(date), "2026-7-8");
    }

    #[test]
    fn invalid_numeric_api_values_are_rejected() {
        for value in ["not-a-number", "", "NaN", "inf", "-inf"] {
            assert!(parse_number(value).is_err());
        }
        assert_eq!(parse_number("0").unwrap(), 0.0);
        assert_eq!(parse_number("-1.25").unwrap(), -1.25);
    }

    #[test]
    fn normalizes_whu_date_formats() {
        assert_eq!(
            parse_api_date("2026/07/08"),
            NaiveDate::from_ymd_opt(2026, 7, 8)
        );
        assert_eq!(
            parse_api_date("2026-07-08 12:30:00"),
            NaiveDate::from_ymd_opt(2026, 7, 8)
        );
    }
}
