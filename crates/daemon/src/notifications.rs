use anyhow::Result;
use std::collections::HashMap;
use std::path::Path;
use zbus::{Connection, Proxy};
use zbus::{OwnedVariant, Str};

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
    ) -> Result<u32> {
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
        let hints = notification_hints();
        let notification_id: u32 = proxy
            .call(
                "Notify",
                &(
                    "Krotrek",
                    0u32,
                    icon.unwrap_or("io.github.budsft.krotrek-achievement"),
                    format!("{game_name} achievement unlocked"),
                    escape_body_markup(&format!("{title}\n{body}")),
                    actions,
                    hints,
                    5000i32,
                ),
            )
            .await?;
        Ok(notification_id)
    }

    /// Report a completed executable binding once its database write succeeds.
    pub async fn binding_completed(
        &self,
        game_name: &str,
        executable: &str,
        method: &str,
    ) -> Result<u32> {
        let proxy = Proxy::new(
            &self.connection,
            NOTIFICATIONS_DESTINATION,
            NOTIFICATIONS_PATH,
            NOTIFICATIONS_INTERFACE,
        )
        .await?;
        let notification_id: u32 = proxy
            .call(
                "Notify",
                &(
                    "Krotrek",
                    0u32,
                    "io.github.budsft.krotrek",
                    format!("{game_name} executable bound"),
                    escape_body_markup(&format!("{executable}\n{method}")),
                    Vec::<&str>::new(),
                    notification_hints(),
                    5000i32,
                ),
            )
            .await?;
        Ok(notification_id)
    }

    /// Notify once when process tracking transitions a configured game from
    /// stopped to running. SessionTracker owns de-duplication across helper
    /// processes and multiple instances.  `icon` is the game's icon file.
    pub async fn game_started(&self, game_name: &str, icon: Option<&Path>) -> Result<u32> {
        let proxy = Proxy::new(
            &self.connection,
            NOTIFICATIONS_DESTINATION,
            NOTIFICATIONS_PATH,
            NOTIFICATIONS_INTERFACE,
        )
        .await?;
        let actions: Vec<&str> = Vec::new();
        let hints = notification_hints();
        let notification_id: u32 = proxy
            .call(
                "Notify",
                &(
                    "Krotrek",
                    0u32,
                    icon.and_then(Path::to_str)
                        .unwrap_or("io.github.budsft.krotrek"),
                    format!("{game_name} started"),
                    "Krotrek is tracking this play session.",
                    actions,
                    hints,
                    4000i32,
                ),
            )
            .await?;
        Ok(notification_id)
    }
}

impl Notifier {
    /// Notify once when a tracked game's session ends, with its length.
    pub async fn game_stopped(
        &self,
        game_name: &str,
        icon: Option<&Path>,
        duration_seconds: u64,
    ) -> Result<u32> {
        let proxy = Proxy::new(
            &self.connection,
            NOTIFICATIONS_DESTINATION,
            NOTIFICATIONS_PATH,
            NOTIFICATIONS_INTERFACE,
        )
        .await?;
        let notification_id: u32 = proxy
            .call(
                "Notify",
                &(
                    "Krotrek",
                    0u32,
                    icon.and_then(Path::to_str)
                        .unwrap_or("io.github.budsft.krotrek"),
                    format!("{game_name} stopped"),
                    format!(
                        "Played for {}. Krotrek recorded the session.",
                        played_for(duration_seconds)
                    ),
                    Vec::<&str>::new(),
                    notification_hints(),
                    4000i32,
                ),
            )
            .await?;
        Ok(notification_id)
    }
}

/// "45 seconds", "12 minutes", "1 hour", or "2 hours 5 minutes".
fn played_for(seconds: u64) -> String {
    let plural =
        |count: u64, unit: &str| format!("{count} {unit}{}", if count == 1 { "" } else { "s" });
    let minutes = seconds / 60;
    if minutes == 0 {
        return plural(seconds, "second");
    }
    let (hours, minutes) = (minutes / 60, minutes % 60);
    match (hours, minutes) {
        (0, minutes) => plural(minutes, "minute"),
        (hours, 0) => plural(hours, "hour"),
        (hours, minutes) => format!("{} {}", plural(hours, "hour"), plural(minutes, "minute")),
    }
}

/// Notification servers that advertise `body-markup` (Plasma does) parse the
/// body as a small HTML subset.  Achievement text and paths come from game
/// files and remote metadata, so they are always shown literally.
fn escape_body_markup(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn notification_hints() -> HashMap<&'static str, OwnedVariant> {
    let mut hints = HashMap::new();
    hints.insert(
        "desktop-entry",
        OwnedVariant::from(Str::from("io.github.budsft.krotrek")),
    );
    hints.insert(
        "x-kde-display-appname",
        OwnedVariant::from(Str::from("Krotrek")),
    );
    hints
}

#[cfg(test)]
mod tests {
    use super::{escape_body_markup, played_for};

    #[test]
    fn session_lengths_read_naturally() {
        assert_eq!(played_for(1), "1 second");
        assert_eq!(played_for(45), "45 seconds");
        assert_eq!(played_for(60), "1 minute");
        assert_eq!(played_for(12 * 60 + 30), "12 minutes");
        assert_eq!(played_for(3600), "1 hour");
        assert_eq!(played_for(2 * 3600 + 5 * 60), "2 hours 5 minutes");
    }

    #[test]
    fn body_markup_is_escaped() {
        assert_eq!(
            escape_body_markup(r#"<img src="https://x/y">&co"#),
            r#"&lt;img src="https://x/y"&gt;&amp;co"#
        );
    }
}
