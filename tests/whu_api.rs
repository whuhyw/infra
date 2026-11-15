use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use axum::{Json, Router, extract::State, routing::get};
use chrono::NaiveDate;
use infra_service::whu_api::{AreaSummary, DayUsageItem, ReserveInfo, WhuApi, WhuApiOptions};
use serde_json::json;

#[tokio::test]
async fn public_interface_returns_typed_values_and_clones_share_authentication() {
    let sign_ins = Arc::new(AtomicUsize::new(0));
    let app = Router::new()
        .route("/v3/XINTFLg/SpecialSignIn", get(|State(count): State<Arc<AtomicUsize>>| async move {
            count.fetch_add(1, Ordering::SeqCst);
            Json(json!({"Code": 0, "Data": {"Result": 0, "access_Jwt": "header.eyJleHAiOjQxMDI0NDQ4MDB9.sig"}}))
        }))
        .route("/v3/XINTF/GetReserve", get(|| async {
            Json(json!({"Code": 0, "Data": {"remainPower": "42.5", "ZVlaue": "100"}}))
        }))
        .route("/v3/XINTF/GetAreaInfo", get(|| async {
            Json(json!({"Code": 0, "Data": {"areaInfoList": [{"AreaID": "001", "AreaName": "area"}]}}))
        }))
        .route("/v3/XINTF/GetMeterDayValue", get(|| async {
            Json(json!({"Code": 0, "Data": {"Result": 0, "Code": "200", "DayValues": [{"curDayTime": "2026/07/28", "dayValue": "1.5", "dayUseMeony": "0.9"}]}}))
        }))
        .with_state(sign_ins.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let whu = WhuApi::new(WhuApiOptions {
        base_url: format!("http://{}", listener.local_addr().unwrap()),
        ..WhuApiOptions::default()
    })
    .unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let cloned = whu.clone();
    let date = NaiveDate::from_ymd_opt(2026, 7, 28).unwrap();
    let (reserve, areas, usage): (ReserveInfo, Vec<AreaSummary>, Vec<DayUsageItem>) =
        tokio::try_join!(
            whu.get_reserve("meter"),
            cloned.get_areas(),
            whu.get_meter_day_value("meter", date, date),
        )
        .unwrap();
    server.abort();
    assert_eq!(reserve.balance, 42.5);
    assert_eq!(areas[0].area_id, "001");
    assert_eq!(usage[0].date, date);
    assert_eq!(sign_ins.load(Ordering::SeqCst), 1);
}
