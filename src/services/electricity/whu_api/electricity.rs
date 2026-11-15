use super::{
    DayUsageItem, ReserveInfo, RoomMeterInfo, WhuApi,
    dto::{
        DayUsageData, DayValueQuery, MeterQuery, ReserveData, RoomIdQuery, RoomMeterData,
        format_date, parse_api_date, parse_number,
    },
};
use crate::{Error, Result};
use chrono::NaiveDate;

impl WhuApi {
    pub async fn get_room_meter_info(&self, room_id: &str) -> Result<RoomMeterInfo> {
        let query = RoomIdQuery { room_id };
        let response: RoomMeterData = self
            .client
            .get_data("/v3/XINTF/GetRoomMeterInfo", Some(&query))
            .await?;
        if response.result != 0 {
            return Err(Error::InvalidData(format!(
                "查询房间失败: {}",
                response.message
            )));
        }
        let meter_id = response
            .meter_list
            .first()
            .map(|meter| meter.meter_id.clone())
            .filter(|id| !id.is_empty())
            .ok_or_else(|| Error::InvalidData("该房间未绑定电表".into()))?;
        Ok(RoomMeterInfo {
            room_id: room_id.to_owned(),
            room_name: response
                .room_info
                .map(|room| room.full_name)
                .unwrap_or_default(),
            meter_id,
        })
    }

    pub async fn get_reserve(&self, meter_id: &str) -> Result<ReserveInfo> {
        let response: ReserveData = self
            .client
            .get_data("/v3/XINTF/GetReserve", Some(&MeterQuery { meter_id }))
            .await?;
        Ok(ReserveInfo {
            balance: parse_number(&response.remain_power)?,
            cumulative_usage: parse_number(&response.cumulative_usage)?,
            read_time: response.read_time,
        })
    }

    pub async fn get_meter_day_value(
        &self,
        meter_id: &str,
        start_date: NaiveDate,
        end_date: NaiveDate,
    ) -> Result<Vec<DayUsageItem>> {
        let query = DayValueQuery {
            meter_id,
            start_date: format_date(start_date),
            end_date: format_date(end_date),
        };
        let response: DayUsageData = self
            .client
            .get_data("/v3/XINTF/GetMeterDayValue", Some(&query))
            .await?;
        // Verified WHU response at the end of available history. Other nulls
        // and business failures must remain errors, not silently end backfill.
        if response.result == 1
            && response.code == "200"
            && response.message.trim() == "暂无该表具的日用量信息"
            && response.day_values.is_none()
        {
            return Ok(Vec::new());
        }
        if response.result != 0 || response.code != "200" {
            return Err(Error::Api {
                path: "/v3/XINTF/GetMeterDayValue".into(),
                message: response.message,
            });
        }
        response
            .day_values
            .ok_or_else(|| {
                Error::InvalidData("missing daily usage values in successful response".into())
            })?
            .into_iter()
            .map(|item| {
                Ok(DayUsageItem {
                    date: parse_api_date(&item.date)
                        .filter(|date| *date >= start_date && *date <= end_date)
                        .ok_or_else(|| {
                            Error::InvalidData("invalid or out-of-range usage date".into())
                        })?,
                    usage: parse_number(&item.day_value)?,
                    cost: parse_number(&item.day_use_money)?,
                    start_reading: item.start_reading,
                    end_reading: item.end_reading,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use axum::{Json, Router, routing::get};
    use serde_json::json;

    use super::*;
    use crate::WhuApiOptions;

    async fn mock_client(app: Router) -> (WhuApi, tokio::task::JoinHandle<()>) {
        let app = app.route("/v3/XINTFLg/SpecialSignIn", get(|| async {
                Json(json!({"Code": 0, "Data": {"Result": 0, "access_Jwt": "header.eyJleHAiOjQxMDI0NDQ4MDB9.sig"}}))
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = WhuApi::new(WhuApiOptions {
            base_url: format!("http://{}", listener.local_addr().unwrap()),
            ..WhuApiOptions::default()
        })
        .unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (client, server)
    }

    #[tokio::test]
    async fn explicit_no_history_response_returns_an_empty_collection() {
        let app = Router::new().route(
            "/v3/XINTF/GetMeterDayValue",
            get(|| async {
                Json(json!({"Code": 0, "Data": {
                    "Result": 1, "Code": "200", "Msg": "暂无该表具的日用量信息", "DayValues": null
                }}))
            }),
        );
        let (whu, server) = mock_client(app).await;
        let date = NaiveDate::from_ymd_opt(2026, 2, 26).unwrap();
        let result = whu.get_meter_day_value("meter", date, date).await;
        server.abort();
        assert!(result.unwrap().is_empty());
    }

    #[tokio::test]
    async fn unrelated_business_errors_and_malformed_nulls_do_not_end_history() {
        use std::sync::{Arc, Mutex};

        let response = Arc::new(Mutex::new(json!({})));
        let payload = response.clone();
        let app = Router::new().route(
            "/v3/XINTF/GetMeterDayValue",
            get(move || {
                let payload = payload.clone();
                async move { Json(payload.lock().unwrap().clone()) }
            }),
        );
        let (whu, server) = mock_client(app).await;
        let date = NaiveDate::from_ymd_opt(2026, 2, 26).unwrap();
        for invalid in [
            json!({"Code": 0, "Data": {"Result": 1, "Code": "200", "Msg": "请求过于频繁", "DayValues": null}}),
            json!({"Code": 0, "Data": {"Result": 0, "Code": "200", "DayValues": null}}),
            json!({"Code": 0, "Data": {"Result": 2, "Code": "200", "Msg": "暂无该表具的日用量信息", "DayValues": null}}),
            json!({"Code": 0, "Data": {"Result": 1, "Code": "500", "Msg": "暂无该表具的日用量信息", "DayValues": null}}),
            json!({"Code": 0, "Data": {"Result": 1, "Code": "200", "Msg": "暂无该表具的日用量信息"}}),
            json!({"Code": 0, "Data": {"Result": 1, "Code": "200", "Msg": "暂无该表具的日用量信息", "DayValues": [{"curDayTime": "2026-02-26", "dayValue": "1.5", "dayUseMeony": "0.9"}]}}),
            json!({"Code": 1, "Data": {"Result": 1, "Code": "200", "Msg": "暂无该表具的日用量信息", "DayValues": null}}),
            json!({"Code": 0, "Data": null}),
        ] {
            *response.lock().unwrap() = invalid.clone();
            assert!(
                whu.get_meter_day_value("meter", date, date).await.is_err(),
                "must reject {invalid}"
            );
        }
        server.abort();
    }

    #[tokio::test]
    async fn invalid_upstream_data_is_not_a_successful_zero_or_empty_result() {
        let app = Router::new()
            .route(
                "/v3/XINTF/GetReserve",
                get(|| async {
                    Json(json!({"Code": 0, "Data": {"remainPower": "broken", "ZVlaue": "10"}}))
                }),
            )
            .route(
                "/v3/XINTF/GetAreaInfo",
                get(|| async {
                    Json(json!({"Code": 1, "Mess": "temporarily unavailable", "Data": null}))
                }),
            )
            .route(
                "/v3/XINTF/GetArchitectureInfo",
                get(|| async {
                    Json(json!({"Code": 0, "Data": {"Result": 1, "architectureInfoList": []}}))
                }),
            );
        let (client, server) = mock_client(app).await;
        let reserve = client.get_reserve("meter").await;
        let areas = client.get_areas().await;
        let buildings = client.get_architectures("area").await;
        server.abort();
        assert!(
            reserve.is_err(),
            "invalid balance must not become a real zero balance"
        );
        assert!(
            areas.is_err(),
            "upstream failure must not become an empty directory"
        );
        assert!(buildings.is_err());
    }

    #[tokio::test]
    async fn usage_dates_and_numbers_are_validated_inside_the_adapter() {
        use std::sync::{Arc, Mutex};

        let data = Arc::new(Mutex::new(
            json!({"Result": 0, "Code": "200", "DayValues": [{
                "curDayTime": "2026/07/28 00:00:00", "dayValue": "1.5", "dayUseMeony": "0.9"
            }]}),
        ));
        let response = data.clone();
        let app = Router::new().route(
            "/v3/XINTF/GetMeterDayValue",
            get(move || {
                let response = response.clone();
                async move { Json(json!({"Code": 0, "Data": response.lock().unwrap().clone()})) }
            }),
        );
        let (client, server) = mock_client(app).await;
        let whu = client;
        let date = NaiveDate::from_ymd_opt(2026, 7, 28).unwrap();
        let values = whu.get_meter_day_value("meter", date, date).await.unwrap();
        assert_eq!(values[0].date, date);
        assert_eq!(values[0].usage, 1.5);
        for invalid in [
            json!({"Result": 0, "Code": "200", "DayValues": [{"curDayTime": "2026-07-28", "dayValue": "NaN", "dayUseMeony": "0.9"}]}),
            json!({"Result": 0, "Code": "200", "DayValues": [{"curDayTime": "2026-07-29", "dayValue": "1.5", "dayUseMeony": "0.9"}]}),
            json!({"Result": 0, "Code": "200", "DayValues": [{"curDayTime": "broken", "dayValue": "1.5", "dayUseMeony": "0.9"}]}),
            json!({}),
        ] {
            *data.lock().unwrap() = invalid;
            assert!(whu.get_meter_day_value("meter", date, date).await.is_err());
        }
        *data.lock().unwrap() = json!({"Result": 0, "Code": "200", "DayValues": []});
        assert!(
            whu.get_meter_day_value("meter", date, date)
                .await
                .unwrap()
                .is_empty()
        );
        server.abort();
    }
}
