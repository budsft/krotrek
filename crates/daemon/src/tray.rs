use crate::dbus::BUS_NAME;
use crate::state::DaemonState;
use anyhow::Result;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::process::Command;
use tokio::time::{sleep, Duration};
use tracing::{info, warn};
use zbus::{Connection, Proxy};
use zbus::{OwnedObjectPath, OwnedVariant, Str, Variant};

const TRAY_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/MenuBar";
const WATCHER_DESTINATION: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const WATCHER_INTERFACE: &str = "org.kde.StatusNotifierWatcher";
const SYSTEMD_DESTINATION: &str = "org.freedesktop.systemd1";
const SYSTEMD_PATH: &str = "/org/freedesktop/systemd1";
const SYSTEMD_INTERFACE: &str = "org.freedesktop.systemd1.Manager";
const DAEMON_UNIT: &str = "krotrekd.service";

const OPEN_ID: i32 = 1;
const SEPARATOR_ID: i32 = 2;
const QUIT_ID: i32 = 3;
type MenuProperties = HashMap<String, OwnedVariant>;
type MenuLayout = (i32, MenuProperties, Vec<OwnedVariant>);

fn is_our_tray_item(item: &str, unique_item: Option<&str>) -> bool {
    item == BUS_NAME || item.strip_prefix(BUS_NAME) == Some(TRAY_PATH) || unique_item == Some(item)
}

#[derive(Clone)]
pub struct TrayItem {
    state: Arc<DaemonState>,
}

impl TrayItem {
    pub fn new(state: Arc<DaemonState>) -> Self {
        Self { state }
    }

    pub async fn install(connection: &Connection, state: Arc<DaemonState>) -> Result<()> {
        connection
            .object_server()
            .at(TRAY_PATH, Self::new(state))
            .await?;
        connection
            .object_server()
            .at(MENU_PATH, TrayMenu::new(connection.clone()))
            .await?;
        Ok(())
    }

    async fn register_with_watcher(connection: &Connection) -> Result<bool> {
        let watcher = Proxy::new(
            connection,
            WATCHER_DESTINATION,
            WATCHER_PATH,
            WATCHER_INTERFACE,
        )
        .await?;
        let items: Vec<String> = watcher
            .get_property("RegisteredStatusNotifierItems")
            .await?;
        let unique_item = connection
            .unique_name()
            .map(|name| format!("{name}{TRAY_PATH}"));
        if items
            .iter()
            .any(|item| is_our_tray_item(item, unique_item.as_deref()))
        {
            return Ok(false);
        }
        // The watcher may appear after the user service starts, or restart
        // during the session. Re-register only when our item is absent.
        let _: () = watcher
            .call("RegisterStatusNotifierItem", &(BUS_NAME.to_owned(),))
            .await?;
        Ok(true)
    }

    pub async fn maintain_registration(connection: Connection) {
        let mut watcher_available = true;
        loop {
            match Self::register_with_watcher(&connection).await {
                Ok(registered) => {
                    if registered {
                        info!("registered Krotrek tray icon with StatusNotifierWatcher");
                    }
                    watcher_available = true;
                }
                Err(error) => {
                    if watcher_available {
                        warn!(error = %error, "StatusNotifierWatcher unavailable; retrying tray registration");
                    }
                    watcher_available = false;
                }
            }
            sleep(Duration::from_secs(5)).await;
        }
    }
}

async fn open_krotrek() -> zbus::fdo::Result<()> {
    // A direct child would inherit krotrekd's read-only home mount namespace.
    // A transient user service is launched by the user manager outside it.
    let status = Command::new("/usr/bin/systemd-run")
        .args([
            "--user",
            "--quiet",
            "--collect",
            "--property=Type=exec",
            "--",
            "/usr/bin/krotrek",
        ])
        .status()
        .await
        .map_err(|error| zbus::fdo::Error::Failed(format!("could not open Krotrek: {error}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(zbus::fdo::Error::Failed(format!(
            "could not open Krotrek: systemd-run exited with {status}"
        )))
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
        "io.github.budsft.krotrek".to_owned()
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from(MENU_PATH).expect("static object path")
    }

    async fn activate(&self, _x: i32, _y: i32) -> zbus::fdo::Result<()> {
        open_krotrek().await
    }

    async fn secondary_activate(&self, _x: i32, _y: i32) -> zbus::fdo::Result<()> {
        self.state
            .sync_now()
            .await
            .map_err(|error| zbus::fdo::Error::Failed(error.to_string()))
    }

    async fn context_menu(&self, _x: i32, _y: i32) -> zbus::fdo::Result<()> {
        // Hosts that support the Menu property display /MenuBar themselves.
        Ok(())
    }
}

#[derive(Clone)]
struct TrayMenu {
    connection: Connection,
}

impl TrayMenu {
    fn new(connection: Connection) -> Self {
        Self { connection }
    }

    async fn stop_service(&self) -> zbus::fdo::Result<()> {
        let manager = Proxy::new(
            &self.connection,
            SYSTEMD_DESTINATION,
            SYSTEMD_PATH,
            SYSTEMD_INTERFACE,
        )
        .await
        .map_err(|error| zbus::fdo::Error::Failed(error.to_string()))?;
        let _: OwnedObjectPath = manager
            .call("StopUnit", &(DAEMON_UNIT, "replace"))
            .await
            .map_err(|error| zbus::fdo::Error::Failed(error.to_string()))?;
        Ok(())
    }
}

fn text_property(value: &'static str) -> OwnedVariant {
    OwnedVariant::from(Str::from(value))
}

fn menu_properties(id: i32, requested: &[String]) -> MenuProperties {
    let mut properties = HashMap::new();
    let (name, value) = match id {
        0 => ("children-display", "submenu"),
        OPEN_ID => ("label", "Open Krotrek"),
        SEPARATOR_ID => ("type", "separator"),
        QUIT_ID => ("label", "Quit"),
        _ => return properties,
    };
    if requested.is_empty() || requested.iter().any(|requested| requested == name) {
        properties.insert(name.to_owned(), text_property(value));
    }
    properties
}

fn menu_layout(id: i32, depth: i32, requested: &[String]) -> zbus::fdo::Result<MenuLayout> {
    if !matches!(id, 0 | OPEN_ID | SEPARATOR_ID | QUIT_ID) {
        return Err(zbus::fdo::Error::InvalidArgs(
            "unknown menu item".to_owned(),
        ));
    }
    let mut children = Vec::new();
    if id == 0 && depth != 0 {
        for child_id in [OPEN_ID, SEPARATOR_ID, QUIT_ID] {
            let child = (
                child_id,
                menu_properties(child_id, requested),
                Vec::<OwnedVariant>::new(),
            );
            children.push(
                OwnedVariant::try_from(Variant::new(child))
                    .map_err(|error| zbus::fdo::Error::Failed(error.to_string()))?,
            );
        }
    }
    Ok((id, menu_properties(id, requested), children))
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl TrayMenu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        2
    }

    #[zbus(property)]
    fn status(&self) -> &'static str {
        "normal"
    }

    fn get_layout(
        &self,
        parent_id: i32,
        recursion_depth: i32,
        property_names: Vec<String>,
    ) -> zbus::fdo::Result<(u32, MenuLayout)> {
        Ok((1, menu_layout(parent_id, recursion_depth, &property_names)?))
    }

    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        property_names: Vec<String>,
    ) -> Vec<(i32, MenuProperties)> {
        let ids = if ids.is_empty() {
            vec![0, OPEN_ID, SEPARATOR_ID, QUIT_ID]
        } else {
            ids
        };
        ids.into_iter()
            .filter(|id| matches!(*id, 0 | OPEN_ID | SEPARATOR_ID | QUIT_ID))
            .map(|id| (id, menu_properties(id, &property_names)))
            .collect()
    }

    fn get_property(&self, id: i32, name: String) -> zbus::fdo::Result<OwnedVariant> {
        menu_properties(id, std::slice::from_ref(&name))
            .remove(&name)
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs("unknown menu property".to_owned()))
    }

    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    async fn event(
        &self,
        id: i32,
        event_id: String,
        _data: OwnedVariant,
        _timestamp: u32,
    ) -> zbus::fdo::Result<()> {
        if event_id != "clicked" {
            return Ok(());
        }
        match id {
            OPEN_ID => open_krotrek().await,
            QUIT_ID => self.stop_service().await,
            SEPARATOR_ID => Ok(()),
            _ => Err(zbus::fdo::Error::InvalidArgs(
                "unknown menu item".to_owned(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_our_registered_tray_item() {
        let unique_item = format!(":1.42{TRAY_PATH}");
        assert!(is_our_tray_item(&unique_item, Some(&unique_item)));
        assert!(is_our_tray_item(BUS_NAME, Some(&unique_item)));
        assert!(is_our_tray_item(
            &format!("{BUS_NAME}{TRAY_PATH}"),
            Some(&unique_item)
        ));
        assert!(!is_our_tray_item(
            ":1.43/StatusNotifierItem",
            Some(&unique_item)
        ));
    }

    #[test]
    fn menu_has_open_separator_and_quit_in_order() {
        let (root, properties, children) = menu_layout(0, -1, &[]).unwrap();
        assert_eq!(root, 0);
        assert_eq!(
            String::try_from(properties["children-display"].clone()).unwrap(),
            "submenu"
        );
        assert_eq!(children.len(), 3);
        let ids: Vec<i32> = children
            .into_iter()
            .map(|child| {
                let (id, _, _): MenuLayout = child.try_into().unwrap();
                id
            })
            .collect();
        assert_eq!(ids, [OPEN_ID, SEPARATOR_ID, QUIT_ID]);
        assert_eq!(
            String::try_from(menu_properties(OPEN_ID, &[])["label"].clone()).unwrap(),
            "Open Krotrek"
        );
        assert_eq!(
            String::try_from(menu_properties(SEPARATOR_ID, &[])["type"].clone()).unwrap(),
            "separator"
        );
        assert_eq!(
            String::try_from(menu_properties(QUIT_ID, &[])["label"].clone()).unwrap(),
            "Quit"
        );
    }

    #[test]
    fn menu_respects_depth_and_property_filter() {
        assert!(menu_layout(0, 0, &[]).unwrap().2.is_empty());
        assert!(menu_layout(0, 1, &[]).unwrap().2.len() == 3);
        assert!(menu_layout(99, 1, &[]).is_err());
        assert!(menu_properties(OPEN_ID, &["type".to_owned()]).is_empty());
    }
}
