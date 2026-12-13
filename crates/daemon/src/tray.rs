use crate::dbus::BUS_NAME;
use crate::state::DaemonState;
use anyhow::Result;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::process::Command;
use tokio::time::{Duration, sleep};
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
// Owned by the open Krotrek window (crates/ui/src/window_service.rs).
const WINDOW_BUS_NAME: &str = "io.github.budsft.Krotrek1.Window";
const WINDOW_PATH: &str = "/io/github/budsft/Krotrek1/Window";

const OPEN_ID: i32 = 1;
const SEPARATOR_ID: i32 = 2;
const QUIT_ID: i32 = 3;
const RESTART_ID: i32 = 4;
const MENU_IDS: [i32; 4] = [OPEN_ID, SEPARATOR_ID, RESTART_ID, QUIT_ID];
type MenuProperties = HashMap<String, OwnedVariant>;
type MenuLayout = (i32, MenuProperties, Vec<OwnedVariant>);
/// The xdg-activation token the tray host gave for the next click, if any.
type ActivationToken = Arc<Mutex<Option<String>>>;

fn is_our_tray_item(item: &str, unique_item: Option<&str>) -> bool {
    item == BUS_NAME || item.strip_prefix(BUS_NAME) == Some(TRAY_PATH) || unique_item == Some(item)
}

#[derive(Clone)]
pub struct TrayItem {
    state: Arc<DaemonState>,
    connection: Connection,
    activation_token: ActivationToken,
}

impl TrayItem {
    pub async fn install(connection: &Connection, state: Arc<DaemonState>) -> Result<()> {
        let activation_token = ActivationToken::default();
        let item = Self {
            state,
            connection: connection.clone(),
            activation_token: activation_token.clone(),
        };
        connection.object_server().at(TRAY_PATH, item).await?;
        connection
            .object_server()
            .at(
                MENU_PATH,
                TrayMenu::new(connection.clone(), activation_token),
            )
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

fn take_token(token: &ActivationToken) -> String {
    token
        .lock()
        .ok()
        .and_then(|mut token| token.take())
        .unwrap_or_default()
}

async fn window_proxy(connection: &Connection) -> zbus::Result<Proxy<'static>> {
    Proxy::new(connection, WINDOW_BUS_NAME, WINDOW_PATH, WINDOW_BUS_NAME).await
}

async fn activate_window(connection: &Connection, activation_token: &str) -> zbus::Result<()> {
    window_proxy(connection)
        .await?
        .call("Activate", &(activation_token,))
        .await
}

/// Brings the open Krotrek window forward, or opens one.
async fn open_krotrek(connection: &Connection, activation_token: String) -> zbus::fdo::Result<()> {
    if activate_window(connection, &activation_token).await.is_ok() {
        return Ok(());
    }
    // A direct child would inherit krotrekd's read-only home mount namespace.
    // A transient user service is launched by the user manager outside it.
    // Should a window open meanwhile, the new one brings it forward instead.
    let mut command = Command::new("/usr/bin/systemd-run");
    command.args(["--user", "--quiet", "--collect", "--property=Type=exec"]);
    if !activation_token.is_empty() {
        command.arg(format!("--setenv=XDG_ACTIVATION_TOKEN={activation_token}"));
    }
    let status = command
        .args(["--", "/usr/bin/krotrek"])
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
        open_krotrek(&self.connection, take_token(&self.activation_token)).await
    }

    /// Plasma sends a token before Activate, so that the window may take focus.
    fn provide_xdg_activation_token(&self, token: String) {
        if let Ok(mut slot) = self.activation_token.lock() {
            *slot = Some(token);
        }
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
    activation_token: ActivationToken,
}

impl TrayMenu {
    fn new(connection: Connection, activation_token: ActivationToken) -> Self {
        Self {
            connection,
            activation_token,
        }
    }

    /// Quits Krotrek: its window, if one is open, and the service.
    async fn quit(&self) -> zbus::fdo::Result<()> {
        // No window to close is not an error.
        if let Ok(window) = window_proxy(&self.connection).await {
            let _: zbus::Result<()> = window.call("Quit", &()).await;
        }
        self.control_service("StopUnit").await
    }

    async fn control_service(&self, method: &str) -> zbus::fdo::Result<()> {
        let manager = Proxy::new(
            &self.connection,
            SYSTEMD_DESTINATION,
            SYSTEMD_PATH,
            SYSTEMD_INTERFACE,
        )
        .await
        .map_err(|error| zbus::fdo::Error::Failed(error.to_string()))?;
        let _: OwnedObjectPath = manager
            .call(method, &(DAEMON_UNIT, "replace"))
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
        RESTART_ID => ("label", "Restart Service"),
        QUIT_ID => ("label", "Quit"),
        _ => return properties,
    };
    if requested.is_empty() || requested.iter().any(|requested| requested == name) {
        properties.insert(name.to_owned(), text_property(value));
    }
    properties
}

fn menu_layout(id: i32, depth: i32, requested: &[String]) -> zbus::fdo::Result<MenuLayout> {
    if id != 0 && !MENU_IDS.contains(&id) {
        return Err(zbus::fdo::Error::InvalidArgs(
            "unknown menu item".to_owned(),
        ));
    }
    let mut children = Vec::new();
    if id == 0 && depth != 0 {
        for child_id in MENU_IDS {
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
            [0].into_iter().chain(MENU_IDS).collect()
        } else {
            ids
        };
        ids.into_iter()
            .filter(|id| *id == 0 || MENU_IDS.contains(id))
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
            OPEN_ID => open_krotrek(&self.connection, take_token(&self.activation_token)).await,
            RESTART_ID => self.control_service("RestartUnit").await,
            QUIT_ID => self.quit().await,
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
    fn menu_has_open_separator_restart_and_quit_in_order() {
        let (root, properties, children) = menu_layout(0, -1, &[]).unwrap();
        assert_eq!(root, 0);
        assert_eq!(
            String::try_from(properties["children-display"].clone()).unwrap(),
            "submenu"
        );
        assert_eq!(children.len(), 4);
        let ids: Vec<i32> = children
            .into_iter()
            .map(|child| {
                let (id, _, _): MenuLayout = child.try_into().unwrap();
                id
            })
            .collect();
        assert_eq!(ids, [OPEN_ID, SEPARATOR_ID, RESTART_ID, QUIT_ID]);
        assert_eq!(
            String::try_from(menu_properties(OPEN_ID, &[])["label"].clone()).unwrap(),
            "Open Krotrek"
        );
        assert_eq!(
            String::try_from(menu_properties(SEPARATOR_ID, &[])["type"].clone()).unwrap(),
            "separator"
        );
        assert_eq!(
            String::try_from(menu_properties(RESTART_ID, &[])["label"].clone()).unwrap(),
            "Restart Service"
        );
        assert_eq!(
            String::try_from(menu_properties(QUIT_ID, &[])["label"].clone()).unwrap(),
            "Quit"
        );
    }

    #[test]
    fn menu_respects_depth_and_property_filter() {
        assert!(menu_layout(0, 0, &[]).unwrap().2.is_empty());
        assert!(menu_layout(0, 1, &[]).unwrap().2.len() == 4);
        assert!(menu_layout(99, 1, &[]).is_err());
        assert!(menu_properties(OPEN_ID, &["type".to_owned()]).is_empty());
    }
}
