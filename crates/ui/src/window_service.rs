//! Keeps Krotrek to one window per session.
//!
//! The first window owns a D-Bus name.  A second launch, from the menu or
//! from the tray, asks that window to come forward and exits.  The tray also
//! asks it to quit when the user quits Krotrek.

use std::sync::Mutex;
use std::sync::mpsc;
use std::time::Duration;
use zbus::fdo::RequestNameFlags;
use zbus::{Connection, Proxy};

pub const WINDOW_BUS_NAME: &str = "io.github.budsft.Krotrek1.Window";
pub const WINDOW_PATH: &str = "/io/github/budsft/Krotrek1/Window";

/// Set while this process owns the name; sending on it gives the name up.
static RELEASE: Mutex<Option<tokio::sync::oneshot::Sender<mpsc::Sender<()>>>> = Mutex::new(None);

struct Window;

#[zbus::interface(name = "io.github.budsft.Krotrek1.Window")]
impl Window {
    /// Shows the window in front.  The token, from the caller's
    /// xdg-activation, lets the compositor give it focus; it may be empty.
    fn activate(&self, activation_token: String) {
        crate::ffi::activate_main_window(&activation_token);
    }

    fn quit(&self) {
        crate::ffi::quit_application();
    }
}

/// Whether this process should open its window.  `false` means another
/// Krotrek window was brought forward instead.
pub fn claim() -> bool {
    let token = std::env::var("XDG_ACTIVATION_TOKEN").unwrap_or_default();
    let (started, result) = mpsc::channel();
    // The name's connection is served on a thread of its own, which stays in
    // `block_on` for as long as the window is open.
    let spawned = std::thread::Builder::new()
        .name("krotrek-window-bus".to_owned())
        .spawn(move || zbus::block_on(serve(token, started)));
    if let Err(error) = spawned {
        eprintln!("krotrek: could not keep to a single window: {error}");
        return true;
    }
    result.recv().unwrap_or(true)
}

/// Gives the name up, so that a new window started by this one can own it.
pub fn release() {
    let Some(release) = RELEASE.lock().ok().and_then(|mut release| release.take()) else {
        return;
    };
    let (released, done) = mpsc::channel();
    if release.send(released).is_ok() {
        let _ = done.recv_timeout(Duration::from_secs(2));
    }
}

async fn serve(token: String, started: mpsc::Sender<bool>) {
    let connection = match Connection::session().await {
        Ok(connection) => connection,
        Err(error) => {
            eprintln!("krotrek: no session bus, so another window may open: {error}");
            let _ = started.send(true);
            return;
        }
    };
    // The object is in place before the name, so a caller never finds the
    // name without it.
    if let Err(error) = connection.object_server().at(WINDOW_PATH, Window).await {
        eprintln!("krotrek: could not keep to a single window: {error}");
        let _ = started.send(true);
        return;
    }
    match connection
        .request_name_with_flags(WINDOW_BUS_NAME, RequestNameFlags::DO_NOT_QUEUE)
        .await
    {
        Ok(_) => {
            let (release, released) = tokio::sync::oneshot::channel();
            if let Ok(mut slot) = RELEASE.lock() {
                *slot = Some(release);
            }
            let _ = started.send(true);
            // Serve until the window restarts itself; the process ends otherwise.
            if let Ok(done) = released.await {
                let _ = connection.release_name(WINDOW_BUS_NAME).await;
                let _ = done.send(());
            }
        }
        Err(zbus::Error::NameTaken) => {
            let forwarded = activate_existing(&connection, token).await;
            if let Err(error) = &forwarded {
                eprintln!("krotrek: could not bring the open window forward: {error}");
            }
            let _ = started.send(forwarded.is_err());
        }
        Err(error) => {
            eprintln!("krotrek: could not keep to a single window: {error}");
            let _ = started.send(true);
        }
    }
}

async fn activate_existing(connection: &Connection, token: String) -> zbus::Result<()> {
    let window = Proxy::new(connection, WINDOW_BUS_NAME, WINDOW_PATH, WINDOW_BUS_NAME).await?;
    let () = window.call("Activate", &(token,)).await?;
    Ok(())
}
