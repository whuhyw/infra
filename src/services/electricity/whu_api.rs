//! WHU adapter: one public interface; authentication, transport and wire DTOs
//! are private implementation details.
//!
//! ```no_run
//! use infra_service::whu_api::{WhuApi, WhuApiOptions};
//! # async fn example() -> infra_service::Result<()> {
//! let whu = WhuApi::new(WhuApiOptions::default())?;
//! let balance = whu.get_reserve("meter-id").await?;
//! # Ok(())
//! # }
//! ```
//!
//! Low-level client and raw DTOs are intentionally not public:
//!
//! ```compile_fail
//! use infra_service::whu_api::client::WhuApiClient;
//! ```
//!
//! ```compile_fail
//! use infra_service::whu_api::dto::ReserveData;
//! ```

mod client;
mod crypto;
mod directory;
mod dto;
mod electricity;
mod token;
mod transport;

pub use super::model::{
    ArchitectureSummary, AreaSummary, DayUsageItem, ReserveInfo, RoomMeterInfo, RoomSummary,
};

use crate::Result;
use client::WhuApiClient;

/// Cloneable WHU query interface sharing one HTTP client and token cache.
#[derive(Clone)]
pub struct WhuApi {
    client: WhuApiClient,
}

impl WhuApi {
    pub fn new(options: WhuApiOptions) -> Result<Self> {
        Ok(Self {
            client: WhuApiClient::new(options)?,
        })
    }
}

/// Configuration for the WHU electricity API client.
#[derive(Clone, Debug)]
pub struct WhuApiOptions {
    pub base_url: String,
    pub account_id: String,
    pub account_pass: String,
    pub sys_id: String,
    pub sm2_public_key: String,
}

impl Default for WhuApiOptions {
    fn default() -> Self {
        Self {
            base_url: "http://zwhqbsd.whu.edu.cn/ICBS_V2_Server".into(),
            account_id: "ph".into(),
            account_pass: "phAPI".into(),
            sys_id: "1".into(),
            sm2_public_key: "04b238b7d42c87a25e1a4eaddca81e8f33fd95773ccd471408e4195db62aa4085f6e0a3b695cad8d60acece1af348f534b7f72d312f2966b144248c9c590c930fc".into(),
        }
    }
}
