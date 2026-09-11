use crate::dbus::BUS_NAME;
use crate::state::DaemonState;
use anyhow::Result;
use std::process::Command;
use std::sync::Arc;
use zbus::zvariant::OwnedObjectPath;
use zbus::{Connection, Proxy};

const TRAY_PATH: &str = "/io/github/budsft/Krotrek/StatusNotifierItem";
const WATCHER_DESTINATION: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const WATCHER_INTERFACE: &str = "org.kde.StatusNotifierWatcher";

#[derive(Clone)]
pub struct TrayItem {
    state: Arc<DaemonState>,
}

impl TrayItem {
    pub fn new(state: Arc<DaemonState>) -> Self {
        Self { state }
    }

    pub async fn register(connection: &Connection, state: Arc<DaemonState>) -> Result<()> {
        let item = Self::new(state);
        connection.object_server().at(TRAY_PATH, item).await?;
        let watcher = Proxy::new(
            connection,
            WATCHER_DESTINATION,
            WATCHER_PATH,
            WATCHER_INTERFACE,
        )
        .await?;
        // The watcher accepts either the well-known service or the unique
        // name.  The well-known name remains stable across daemon restarts.
        let _: () = watcher
            .call("RegisterStatusNotifierItem", &(BUS_NAME.to_owned(),))
            .await?;
        Ok(())
    }
}

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl TrayItem {
    #[zbus(property)]
    fn category(&self) -> String {
        "ApplicationStatus".to_owned()
    }

    #[zbus(property)]
    fn id(&self) -> String {
        "krotrek".to_owned()
    }

    #[zbus(property)]
    fn title(&self) -> String {
        "Krotrek".to_owned()
    }

    #[zbus(property)]
    fn status(&self) -> String {
        if self
            .state
            .status()
            .map(|status| status.paused)
            .unwrap_or(false)
        {
            "Passive".to_owned()
        } else {
            "Active".to_owned()
        }
    }

    #[zbus(property, name = "IconName")]
    fn icon_name(&self) -> String {
        "applications-games".to_owned()
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from("/").expect("static object path")
    }

    async fn activate(&self, _x: i32, _y: i32) -> zbus::fdo::Result<()> {
        Command::new("krotrek")
            .spawn()
            .map(|_| ())
            .map_err(|error| zbus::fdo::Error::Failed(format!("could not open settings: {error}")))
    }

    async fn secondary_activate(&self, _x: i32, _y: i32) -> zbus::fdo::Result<()> {
        self.state
            .sync_now()
            .await
            .map_err(|error| zbus::fdo::Error::Failed(error.to_string()))
    }

    async fn context_menu(&self, _x: i32, _y: i32) -> zbus::fdo::Result<()> {
        Ok(())
    }
}
