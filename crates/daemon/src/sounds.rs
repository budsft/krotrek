//! Notification sounds: the chimes synthesized for Vaemur, built into the
//! daemon and played out of process with the system's `pw-play`, `paplay`
//! or `aplay`, so the daemon loads no audio library.  A sound is written to
//! the cache directory the first time it plays.

use anyhow::{Context, Result, anyhow};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub struct Sound {
    pub key: &'static str,
    extension: &'static str,
    bytes: &'static [u8],
}

macro_rules! sound {
    ($key:literal, $extension:literal) => {
        Sound {
            key: $key,
            extension: $extension,
            bytes: include_bytes!(concat!("../sounds/", $key, ".", $extension)),
        }
    };
}

/// Keep in step with the sound list in the window's Settings page.
pub const SOUNDS: &[Sound] = &[
    sound!("classic", "wav"),
    sound!("softbell", "ogg"),
    sound!("crystal", "ogg"),
    sound!("marimba", "ogg"),
    sound!("bowl", "ogg"),
    sound!("musicbox", "ogg"),
    sound!("windchime", "ogg"),
    sound!("pulse", "ogg"),
    sound!("holo", "ogg"),
    sound!("starship", "ogg"),
    sound!("quantum", "ogg"),
    sound!("neon", "ogg"),
    sound!("netrunner", "ogg"),
    sound!("overdrive", "ogg"),
    sound!("chrome", "ogg"),
    sound!("glitch", "ogg"),
];

/// Whether `key` names a sound; the empty key means no sound.
pub fn is_valid_choice(key: &str) -> bool {
    key.is_empty() || SOUNDS.iter().any(|sound| sound.key == key)
}

/// Start playing `key` and return without waiting for it.  The empty key
/// plays nothing.  `aplay` knows only WAV, so with it every sound is the
/// Classic chime.
pub fn play(cache_dir: &Path, key: &str) -> Result<()> {
    if key.is_empty() {
        return Ok(());
    }
    let sound = find(key)?;
    let (player, sound) = ["pw-play", "paplay", "aplay"]
        .iter()
        .find_map(|name| {
            let path = executable(name)?;
            let sound = if *name == "aplay" {
                find("classic").ok()?
            } else {
                sound
            };
            Some((path, sound))
        })
        .ok_or_else(|| anyhow!("no sound player found (pw-play, paplay or aplay)"))?;
    let file = cached_file(cache_dir, sound)?;
    let mut command = Command::new(&player);
    // Tag the stream as a notification so the desktop's notification
    // volume (Plasma's "Notification Sounds" slider) applies to it.
    match player.file_name().and_then(|name| name.to_str()) {
        Some("pw-play") => command.args(["--media-role", "Notification"]),
        Some("paplay") => command.arg("--property=media.role=event"),
        _ => &mut command,
    };
    let mut child = command
        .arg(&file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("could not start the sound player")?;
    // Reap the player when it ends so it never lingers as a zombie.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

fn find(key: &str) -> Result<&'static Sound> {
    SOUNDS
        .iter()
        .find(|sound| sound.key == key)
        .ok_or_else(|| anyhow!("unknown sound {key:?}"))
}

/// The sound as a file below `cache_dir`, written whole the first time.
fn cached_file(cache_dir: &Path, sound: &Sound) -> Result<PathBuf> {
    let dir = cache_dir.join("sounds");
    let path = dir.join(format!("{}.{}", sound.key, sound.extension));
    let current = path
        .metadata()
        .is_ok_and(|metadata| metadata.len() == sound.bytes.len() as u64);
    if !current {
        std::fs::create_dir_all(&dir)?;
        let partial = dir.join(format!(".{}.{}.part", sound.key, sound.extension));
        std::fs::write(&partial, sound.bytes)?;
        std::fs::rename(&partial, &path)?;
    }
    Ok(path)
}

fn executable(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")?
        .to_str()?
        .split(':')
        .filter(|dir| Path::new(dir).is_absolute())
        .map(|dir| Path::new(dir).join(name))
        .find(|path| path.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sound_is_built_in_and_cached_once() {
        let cache = tempfile::tempdir().unwrap();
        for sound in SOUNDS {
            assert!(!sound.bytes.is_empty(), "{} is empty", sound.key);
            let path = cached_file(cache.path(), sound).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), sound.bytes);
            assert_eq!(cached_file(cache.path(), sound).unwrap(), path);
        }
        assert!(is_valid_choice(""));
        assert!(is_valid_choice("bowl"));
        assert!(!is_valid_choice("../bowl"));
        assert!(play(cache.path(), "").is_ok());
        assert!(play(cache.path(), "nope").is_err());
    }
}
