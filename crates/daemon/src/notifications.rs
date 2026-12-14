use anyhow::Result;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use url::Url;
use zbus::{Connection, Proxy};
use zbus::{OwnedVariant, Str};

const NOTIFICATIONS_DESTINATION: &str = "org.freedesktop.Notifications";
const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";
const NOTIFICATIONS_INTERFACE: &str = "org.freedesktop.Notifications";

#[derive(Clone)]
pub struct Notifier {
    connection: Connection,
    cache_dir: PathBuf,
}

/// A transparent 1×18 image.  Plasma drops every spacing attribute from
/// notification markup, so this sets the gap between an achievement's name
/// and its description: at the start of the description it makes that line
/// a few pixels taller than the text.
const SPACER_PNG: &[u8] = include_bytes!("../assets/notification-spacer.png");

impl Notifier {
    /// `cache_dir` receives the spacer image the achievement layout uses.
    pub fn new(connection: Connection, cache_dir: PathBuf) -> Self {
        Self {
            connection,
            cache_dir,
        }
    }

    /// The spacer image's path, written on first use; `None` if it cannot
    /// be, which only loses the gap.
    fn spacer_file(&self) -> Option<PathBuf> {
        let path = self.cache_dir.join("notification-spacer.png");
        let current = std::fs::read(&path).is_ok_and(|bytes| bytes == SPACER_PNG);
        if !current {
            let partial = self.cache_dir.join(".notification-spacer.png.part");
            std::fs::create_dir_all(&self.cache_dir)
                .and_then(|()| std::fs::write(&partial, SPACER_PNG))
                .and_then(|()| std::fs::rename(&partial, &path))
                .ok()?;
        }
        Some(path)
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
    ) -> Result<u32> {
        let proxy = Proxy::new(
            &self.connection,
            NOTIFICATIONS_DESTINATION,
            NOTIFICATIONS_PATH,
            NOTIFICATIONS_INTERFACE,
        )
        .await?;
        let spacer = self.spacer_file();
        let (app_icon, body) = achievement_body(
            display_name.unwrap_or(achievement_key),
            description.unwrap_or(achievement_key),
            icon,
            spacer.as_deref(),
        );
        let actions: Vec<&str> = Vec::new();
        let hints = notification_hints();
        let notification_id: u32 = proxy
            .call(
                "Notify",
                &(
                    "Krotrek",
                    0u32,
                    app_icon,
                    format!("{game_name} achievement unlocked"),
                    body,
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

/// The notification icon and marked-up body for an unlock.  Plasma draws a
/// notification's icon small, on the right; an icon file is put in the body
/// instead, where Plasma shows it on the left at the file's own size (Steam's
/// are 64 pixels), larger than the icon slot.  Plasma keeps `table`, `tr` and
/// `td` but drops their attributes, so a one-row table lays it out: the icon,
/// a spacer cell, then the name level with the icon's top and the
/// description below it, a little apart through the spacer image.  A theme
/// icon keeps the icon slot.
fn achievement_body<'a>(
    title: &str,
    description: &str,
    icon: Option<&'a str>,
    spacer: Option<&Path>,
) -> (&'a str, String) {
    let title = escape_body_markup(title);
    let description = escape_body_markup(description);
    // URLs are percent-encoded, so they hold no quote or angle bracket.
    let spacer = spacer
        .and_then(|path| Url::from_file_path(path).ok())
        .map(|url| format!("<img src=\"{url}\" alt=\"\"/>"))
        .unwrap_or_default();
    match icon.and_then(|icon| Url::from_file_path(icon).ok()) {
        Some(url) => (
            "",
            format!(
                "<table><tr><td><img src=\"{url}\" alt=\"\"/></td><td>&#160;&#160;</td>\
                 <td><b>{title}</b><br/>{spacer}{description}</td></tr></table>"
            ),
        ),
        None => (
            icon.unwrap_or("io.github.budsft.krotrek-achievement"),
            format!("<b>{title}</b>\n{description}"),
        ),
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
    use super::{achievement_body, escape_body_markup, played_for};
    use std::path::Path;

    #[test]
    fn achievement_icon_files_go_in_the_body_on_the_left() {
        assert_eq!(
            achievement_body(
                "A <b>",
                "Do & win",
                Some("/data/icon one.jpg"),
                Some(Path::new("/cache/spacer.png"))
            ),
            (
                "",
                concat!(
                    r#"<table><tr><td><img src="file:///data/icon%20one.jpg" alt=""/></td>"#,
                    "<td>&#160;&#160;</td><td><b>A &lt;b&gt;</b><br/>",
                    r#"<img src="file:///cache/spacer.png" alt=""/>Do &amp; win</td>"#,
                    "</tr></table>"
                )
                .to_owned()
            )
        );
        assert_eq!(
            achievement_body("A", "Do", None, Some(Path::new("/cache/spacer.png"))),
            (
                "io.github.budsft.krotrek-achievement",
                "<b>A</b>\nDo".to_owned()
            )
        );
    }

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
