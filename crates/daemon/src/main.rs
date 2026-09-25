use anyhow::Result;
use chrono::Utc;
use krotrek_core::{AppPaths, ConfigStore, Database};
use krotrekd::{
    dbus::{DbusApi, BUS_NAME, OBJECT_PATH},
    observer::Observer,
    state::DaemonState,
    tray::TrayItem,
};
use tracing::{info, warn};
use zbus::Connection;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("krotrekd=info")),
        )
        .with_target(false)
        .compact()
        .init();

    let paths = AppPaths::discover();
    let config_store = ConfigStore::new(paths.clone());
    let config = config_store.load()?;
    let database = Database::open(paths.database_file())?;
    let connection = Connection::session().await?;
    let state = DaemonState::new(paths, config, database, connection.clone())?;
    let recovered = state.recover_sessions(Utc::now())?;
    if recovered > 0 {
        info!(
            sessions = recovered,
            "recovered durable sessions after daemon restart"
        );
    }

    connection
        .object_server()
        .at(OBJECT_PATH, DbusApi::new(state.clone()))
        .await?;
    connection.request_name(BUS_NAME).await?;
    if let Err(error) = TrayItem::register(&connection, state.clone()).await {
        warn!(error = %error, "KDE StatusNotifierWatcher unavailable; continuing without tray icon");
    }
    info!("krotrekd started");

    let observer = Observer::new(state.clone());
    let sync_scheduler = state.clone().run_sync_scheduler();
    let discovery_scheduler = state.clone().run_discovery_scheduler();
    let binding_scheduler = state.clone().run_binding_scheduler();
    tokio::select! {
        result = observer.run() => {
            result?;
        }
        result = sync_scheduler => {
            result?;
        }
        result = discovery_scheduler => {
            result?;
        }
        result = binding_scheduler => {
            result?;
        }
        result = tokio::signal::ctrl_c() => {
            result?;
            info!("shutdown requested");
        }
    }
    Ok(())
}
