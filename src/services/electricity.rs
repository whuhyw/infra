mod api;
mod application;
mod config;
mod dto;
mod error;
mod model;
mod ports;
mod scheduler;
mod store;
pub mod whu_api;

pub use error::{Error, Result};
pub use model::{
    ArchitectureSummary, AreaSummary, DayUsageItem, ReserveInfo, RoomMeterInfo, RoomSummary,
};
pub use whu_api::{WhuApi, WhuApiOptions};

pub async fn run() -> std::result::Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use std::{future::IntoFuture, sync::Arc};
    use tokio::net::TcpListener;

    let config = config::AppConfig::from_env();
    let store = store::Store::connect(&config.database_url).await?;
    let whu = Arc::new(WhuApi::new(config.whu.clone())?);
    let state = application::Electricity::new(store, whu.clone(), whu, config.clone());
    let listener = TcpListener::bind(&config.bind_address).await?;
    let (stop, receive) = tokio::sync::watch::channel(false);
    let mut background = tokio::spawn(scheduler::run(state.clone(), receive));
    tracing::info!(address = %config.bind_address, "Infrastructure service listening");
    let server = axum::serve(listener, api::router(state))
        .with_graceful_shutdown(shutdown_signal())
        .into_future();
    let result = tokio::select! {
        result = server => result,
        result = &mut background => {
            result?;
            return Err("background worker stopped unexpectedly".into());
        }
    };
    let _ = stop.send(true);
    background.await?;
    result?;
    Ok(())
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("failed to register SIGTERM handler");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = terminate.recv() => {},
        }
    }

    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}
