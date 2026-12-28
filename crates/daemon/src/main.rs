use anyhow::{Result, bail};
use krotrek_core::Timestamp;
use krotrek_core::{AppPaths, ConfigStore, Database};
use krotrekd::{
    dbus::{BUS_NAME, DbusApi, OBJECT_PATH},
    observer::Observer,
    state::DaemonState,
    tray::TrayItem,
};
use tracing::info;
use zbus::Connection;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    // Starting opens the real history, so no argument may start the daemon by accident.
    if let Some(argument) = std::env::args_os().nth(1) {
        if argument == "--version" || argument == "-V" {
            println!("krotrekd {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        bail!(
            "unknown argument {argument:?}; run krotrekd without arguments to start it, or with --version"
        );
    }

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
    let recovered = state.recover_sessions(Timestamp::now())?;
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
    TrayItem::install(&connection, state.clone()).await?;
    tokio::spawn(TrayItem::maintain_registration(connection.clone()));
    info!("krotrekd started");

    let observer = Observer::new(state.clone());
    let sync_scheduler = state.clone().run_sync_scheduler();
    let discovery_scheduler = state.clone().run_discovery_scheduler();
    let binding_scheduler = state.clone().run_binding_scheduler();
    let icon_scheduler = state.clone().run_icon_scheduler();
    let token_scheduler = state.clone().run_token_scheduler(connection.clone());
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
        result = icon_scheduler => {
            result?;
        }
        result = token_scheduler => {
            result?;
        }
        result = tokio::signal::ctrl_c() => {
            result?;
            info!("shutdown requested");
        }
    }
    Ok(())
}
