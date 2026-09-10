use anyhow::Result;
use std::collections::HashMap;
use zbus::zvariant::OwnedValue;
use zbus::{Connection, Proxy};

const NOTIFICATIONS_DESTINATION: &str = "org.freedesktop.Notifications";
const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";
const NOTIFICATIONS_INTERFACE: &str = "org.freedesktop.Notifications";

#[derive(Clone)]
pub struct Notifier {
    connection: Connection,
}

impl Notifier {
    pub fn new(connection: Connection) -> Self {
        Self { connection }
    }

    /// Send a native Plasma notification.  Failure is deliberately
    /// best-effort: achievement persistence and server sync do not depend on
    /// a notification daemon being installed or reachable.
    pub async fn achievement_unlocked(
        &self,
        game_name: &str,
        achievement_key: &str,
        display_name: Option<&str>,
        description: Option<&str>,
        icon: Option<&str>,
        unlocked_at: Option<&str>,
    ) -> Result<()> {
        let proxy = Proxy::new(
            &self.connection,
            NOTIFICATIONS_DESTINATION,
            NOTIFICATIONS_PATH,
            NOTIFICATIONS_INTERFACE,
        )
        .await?;
        let title = display_name.unwrap_or(achievement_key);
        let mut body = description.unwrap_or(achievement_key).to_owned();
        if let Some(time) = unlocked_at {
            body.push_str("\nUnlocked at ");
            body.push_str(time);
        }
        let actions: Vec<&str> = Vec::new();
        let hints: HashMap<&str, OwnedValue> = HashMap::new();
        let _: u32 = proxy
            .call(
                "Notify",
                &(
                    "Krotrek",
                    0u32,
                    icon.unwrap_or("achievement-unlocked"),
                    format!("{game_name} achievement unlocked"),
                    format!("{title}\n{body}"),
                    actions,
                    hints,
                    5000i32,
                ),
            )
            .await?;
        Ok(())
    }
}
