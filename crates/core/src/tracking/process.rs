//! Lightweight same-user `/proc` scanning and executable matching.
//!
//! The scanner is intentionally pull-based.  The daemon can run it from a
//! three-second timer, cache identities between scans, and use a filesystem
//! watcher only for achievement files.  No process is treated as the same
//! process solely because its PID was reused: the Linux start-time tick and
//! boot id are part of every identity.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// A process identity that survives PID reuse during one boot and is
/// unambiguous across reboot recovery.
#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
pub struct ProcessIdentity {
    pub boot_id: String,
    pub pid: u32,
    pub start_ticks: u64,
}

impl ProcessIdentity {
    pub fn stable_key(&self) -> String {
        format!("{}:{}:{}", self.boot_id, self.pid, self.start_ticks)
    }
}

/// A process candidate shown by the guided profile flow or fed to a matcher.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ProcessCandidate {
    pub identity: ProcessIdentity,
    /// The executable reported by `/proc/<pid>/exe` (the Wine host binary for
    /// Wine games).
    pub host_executable_path: PathBuf,
    /// The logical game executable.  For native processes this is the host
    /// path; for Wine it is the `.exe` argument when one can be identified.
    pub executable_path: PathBuf,
    pub executable_name: String,
    pub command_line: Vec<String>,
    /// A stable, display-friendly tail of the command line.  Matchers compare
    /// their configured suffix against this value.
    pub command_line_suffix: String,
    pub wine_prefix: Option<PathBuf>,
    pub is_wine: bool,
    /// The AppID of the game the Steam client launched this process for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam_app_id: Option<String>,
}

impl ProcessCandidate {
    pub fn command_line_text(&self) -> String {
        self.command_line.join(" ")
    }
}

/// A profile's process matching constraints.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ProcessMatcher {
    /// Case-insensitive basename, such as `mygame` or `mygame.exe`.
    pub executable_name: String,
    /// Optional exact path constraint.  This is especially useful when two
    /// prefixes contain an executable with the same basename.
    pub executable_path: Option<PathBuf>,
    /// Optional directory prefix constraint.  Unlike `executable_path`, this
    /// permits a profile to match several binaries in one game directory.
    pub path_prefix: Option<PathBuf>,
    /// Optional command-line tail (without the executable token).
    pub command_line_suffix: Option<String>,
    /// Optional Wine prefix constraint.
    pub wine_prefix: Option<PathBuf>,
}

impl ProcessMatcher {
    pub fn new(executable_name: impl Into<String>) -> Self {
        Self {
            executable_name: executable_name.into(),
            executable_path: None,
            path_prefix: None,
            command_line_suffix: None,
            wine_prefix: None,
        }
    }

    /// Return a short explanation when a candidate matches this matcher.
    pub fn matches(&self, candidate: &ProcessCandidate) -> Option<String> {
        let expected_name = normalize_name(&self.executable_name);
        if expected_name.is_empty() || expected_name != normalize_name(&candidate.executable_name) {
            return None;
        }

        let mut reasons = vec![format!("executable name `{}`", candidate.executable_name)];
        if let Some(expected_path) = &self.executable_path {
            if !path_equal(expected_path, &candidate.executable_path) {
                return None;
            }
            reasons.push("path constraint".to_string());
        }
        if let Some(expected_prefix) = &self.path_prefix {
            if !path_has_prefix(expected_prefix, &candidate.executable_path)
                && !wine_drive_path_has_prefix(
                    expected_prefix,
                    &candidate.executable_path,
                    candidate
                        .wine_prefix
                        .as_deref()
                        .or(self.wine_prefix.as_deref()),
                )
            {
                return None;
            }
            reasons.push("path-prefix constraint".to_string());
        }
        if let Some(expected_suffix) = &self.command_line_suffix {
            let expected_suffix = normalize_command_line(expected_suffix);
            if expected_suffix.is_empty()
                || !normalize_command_line(&candidate.command_line_suffix)
                    .ends_with(&expected_suffix)
            {
                return None;
            }
            reasons.push("command-line suffix".to_string());
        }
        if let Some(expected_prefix) = &self.wine_prefix {
            if let Some(candidate_prefix) = &candidate.wine_prefix {
                if !path_equal(expected_prefix, candidate_prefix) {
                    return None;
                }
                reasons.push("Wine prefix".to_string());
            } else {
                // Sandboxed launchers can hide /proc/<pid>/environ from the
                // daemon. Only infer this prefix for the game process itself:
                // its Windows drive must resolve through this prefix to the
                // bound install directory, and argv[0] must be that .exe.
                let direct_game = candidate
                    .command_line
                    .first()
                    .is_some_and(|first| path_equal(Path::new(first), &candidate.executable_path));
                let mapped_path = self.path_prefix.as_ref().is_some_and(|directory| {
                    wine_drive_path_has_prefix(
                        directory,
                        &candidate.executable_path,
                        Some(expected_prefix),
                    )
                });
                if !direct_game || !mapped_path {
                    return None;
                }
                reasons.push("Wine drive mapped through configured prefix".to_string());
            }
        }
        Some(reasons.join(", "))
    }
}

/// Errors that prevent a meaningful scan.  Individual process read failures
/// are skipped because `/proc` is inherently racy (a process can exit between
/// directory enumeration and file reads).
#[derive(Debug)]
pub enum ProcessScanError {
    Io(io::Error),
    InvalidBootId,
}

impl std::fmt::Display for ProcessScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "could not scan processes: {error}"),
            Self::InvalidBootId => write!(f, "kernel boot id is empty or invalid"),
        }
    }
}

impl std::error::Error for ProcessScanError {}

impl From<io::Error> for ProcessScanError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

/// A pull-based scanner rooted at `/proc` (or a fixture root in tests).
#[derive(Clone, Debug)]
pub struct ProcScanner {
    proc_root: PathBuf,
    uid: u32,
    boot_id: String,
}

impl ProcScanner {
    pub fn new() -> Result<Self, ProcessScanError> {
        Self::with_root(Path::new("/proc"))
    }

    pub fn with_root(proc_root: impl Into<PathBuf>) -> Result<Self, ProcessScanError> {
        Self::with_root_and_uid(proc_root, current_uid())
    }

    pub fn with_root_and_uid(
        proc_root: impl Into<PathBuf>,
        uid: u32,
    ) -> Result<Self, ProcessScanError> {
        let proc_root = proc_root.into();
        let boot_id = fs::read_to_string(proc_root.join("sys/kernel/random/boot_id"))?
            .trim()
            .to_string();
        if boot_id.is_empty() {
            return Err(ProcessScanError::InvalidBootId);
        }
        Ok(Self {
            proc_root,
            uid,
            boot_id,
        })
    }

    pub fn boot_id(&self) -> &str {
        &self.boot_id
    }

    pub fn uid(&self) -> u32 {
        self.uid
    }

    /// Return candidates that match at least one configured matcher.  A
    /// candidate is returned once even when multiple matchers match it.
    pub fn scan(
        &self,
        matchers: &[ProcessMatcher],
    ) -> Result<Vec<ProcessCandidate>, ProcessScanError> {
        let all = self.scan_all_with_wine_prefix(!matchers.is_empty());
        let mut candidates = Vec::new();
        for candidate in all? {
            if matchers
                .iter()
                .any(|matcher| matcher.matches(&candidate).is_some())
            {
                candidates.push(candidate);
            }
        }
        Ok(candidates)
    }

    /// Return every plausible game process with its environment read, so one
    /// scan can be matched against all profiles.
    pub fn scan_processes(&self) -> Result<Vec<ProcessCandidate>, ProcessScanError> {
        self.scan_all_with_wine_prefix(true)
    }

    /// Return all plausible game candidates (used by the guided profile flow).
    pub fn scan_all(&self) -> Result<Vec<ProcessCandidate>, ProcessScanError> {
        Ok(self
            .scan_all_with_wine_prefix(true)?
            .into_iter()
            .filter(is_guided_candidate)
            .collect())
    }

    fn scan_all_with_wine_prefix(
        &self,
        read_wine_environment: bool,
    ) -> Result<Vec<ProcessCandidate>, ProcessScanError> {
        let entries = fs::read_dir(&self.proc_root)?;
        let mut pids = BTreeSet::new();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if let Ok(pid) = name.parse::<u32>() {
                pids.insert(pid);
            }
        }

        let mut candidates = Vec::new();
        for pid in pids {
            let Some(candidate) = self.read_candidate(pid, read_wine_environment) else {
                continue;
            };
            if is_plausible_game(&candidate) {
                candidates.push(candidate);
            }
        }
        Ok(candidates)
    }

    fn read_candidate(&self, pid: u32, read_wine_environment: bool) -> Option<ProcessCandidate> {
        let process_dir = self.proc_root.join(pid.to_string());
        let metadata = fs::metadata(&process_dir).ok()?;
        if metadata.uid() != self.uid {
            return None;
        }

        let stat = fs::read_to_string(process_dir.join("stat")).ok()?;
        let start_ticks = parse_start_ticks(&stat)?;
        // A hardened systemd --user service can read another same-user
        // process's stat, comm, and cmdline while the kernel denies exe and
        // environ across the service's user namespace.  Keep tracking useful
        // in that environment by falling back to the kernel's process name.
        let host_executable_path = fs::read_link(process_dir.join("exe")).ok().or_else(|| {
            let comm = fs::read_to_string(process_dir.join("comm")).ok()?;
            let comm = comm.trim();
            (!comm.is_empty()).then(|| PathBuf::from(comm))
        })?;
        let host_executable_name = host_executable_path
            .file_name()?
            .to_string_lossy()
            .into_owned();
        let command_line = parse_command_line(&fs::read(process_dir.join("cmdline")).ok()?);
        let wine_executable = command_line
            .iter()
            .rev()
            .find(|argument| looks_like_windows_executable(argument))
            .cloned();
        let is_wine = wine_executable.is_some() || is_wine_host(&host_executable_name);
        let executable_path = wine_executable
            .as_deref()
            .map(|argument| {
                let path = PathBuf::from(argument);
                let bytes = argument.as_bytes();
                let windows_drive = bytes.len() >= 2 && bytes[1] == b':';
                if path.is_relative() && !windows_drive {
                    fs::read_link(process_dir.join("cwd"))
                        .map(|cwd| cwd.join(&path))
                        .unwrap_or(path)
                } else {
                    path
                }
            })
            .unwrap_or_else(|| host_executable_path.clone());
        let executable_name =
            executable_basename(&executable_path).unwrap_or_else(|| host_executable_name.clone());
        let environ = (read_wine_environment || is_wine)
            .then(|| fs::read(process_dir.join("environ")).ok())
            .flatten();
        let wine_prefix = if read_wine_environment || is_wine {
            read_wine_prefix(environ.as_deref(), &command_line, &executable_path)
        } else {
            None
        };
        let steam_app_id = environ
            .as_deref()
            .and_then(steam_app_id_from_environ)
            .or_else(|| steam_app_id_from_reaper(&command_line));
        let command_line_suffix = command_line_suffix(&command_line, wine_executable.as_deref());

        Some(ProcessCandidate {
            identity: ProcessIdentity {
                boot_id: self.boot_id.clone(),
                pid,
                start_ticks,
            },
            host_executable_path,
            executable_path,
            executable_name,
            command_line,
            command_line_suffix,
            wine_prefix,
            is_wine,
            steam_app_id,
        })
    }
}

/// Steam sets `SteamAppId` for every process of a game it launches.
fn steam_app_id_from_environ(environ: &[u8]) -> Option<String> {
    environ
        .split(|byte| *byte == 0)
        .find_map(|entry| entry.strip_prefix(b"SteamAppId="))
        .and_then(|value| steam_app_id(std::str::from_utf8(value).ok()?))
}

/// Steam starts each game as `reaper SteamLaunch AppId=<appid> -- <game>`,
/// and reaper lives as long as the game.  This also works where a sandbox
/// hides other processes' environments.
fn steam_app_id_from_reaper(command_line: &[String]) -> Option<String> {
    let launch = command_line
        .iter()
        .position(|argument| argument == "SteamLaunch")?;
    command_line[launch + 1..]
        .iter()
        .take_while(|argument| *argument != "--")
        .find_map(|argument| argument.strip_prefix("AppId="))
        .and_then(steam_app_id)
}

/// Non-Steam shortcuts use AppID 0 or an id with the top bit set; neither is
/// a store AppID.
fn steam_app_id(value: &str) -> Option<String> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let id = value.parse::<u32>().ok()?;
    (id != 0 && id < 0x8000_0000).then(|| id.to_string())
}

fn parse_start_ticks(stat: &str) -> Option<u64> {
    // `comm` can contain spaces and parentheses.  The final `)` before the
    // state field is the only safe delimiter.
    let close = stat.rfind(')')?;
    let fields: Vec<&str> = stat.get(close + 1..)?.split_whitespace().collect();
    // fields[0] is state (field 3); field 22 (starttime) is index 19 here.
    fields.get(19)?.parse().ok()
}

fn parse_command_line(bytes: &[u8]) -> Vec<String> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|argument| !argument.is_empty())
        .map(|argument| String::from_utf8_lossy(argument).into_owned())
        .collect()
}

fn command_line_suffix(command_line: &[String], wine_executable: Option<&str>) -> String {
    if command_line.is_empty() {
        return String::new();
    }
    if let Some(wine_executable) = wine_executable
        && let Some(index) = command_line.iter().position(|arg| arg == wine_executable)
    {
        return command_line[index + 1..].join(" ");
    }
    command_line[1..].join(" ")
}

fn read_wine_prefix(
    environ: Option<&[u8]>,
    command_line: &[String],
    executable_path: &Path,
) -> Option<PathBuf> {
    if let Some(environ) = environ {
        for entry in environ.split(|byte| *byte == 0) {
            let entry = String::from_utf8_lossy(entry);
            if let Some(prefix) = entry.strip_prefix("WINEPREFIX=")
                && !prefix.is_empty()
            {
                return Some(PathBuf::from(prefix));
            }
        }
    }

    command_line
        .iter()
        .find_map(|argument| {
            argument
                .strip_prefix("WINEPREFIX=")
                .filter(|prefix| !prefix.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| infer_wine_prefix(executable_path))
}

fn infer_wine_prefix(executable_path: &Path) -> Option<PathBuf> {
    let components: Vec<_> = executable_path.components().collect();
    let drive_c = components.iter().position(|component| {
        component
            .as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case("drive_c")
    })?;
    if drive_c == 0 {
        return None;
    }
    let mut prefix = PathBuf::new();
    for component in &components[..drive_c] {
        prefix.push(component.as_os_str());
    }
    Some(prefix)
}

fn is_plausible_game(candidate: &ProcessCandidate) -> bool {
    let host_name = normalize_name(
        candidate
            .host_executable_path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default(),
    );
    if is_ignored_host(&host_name) {
        return candidate.is_wine && looks_like_windows_executable(&candidate.executable_name);
    }
    !candidate.executable_name.is_empty()
}

fn is_guided_candidate(candidate: &ProcessCandidate) -> bool {
    // When systemd hides /proc/<pid>/exe, the fallback `comm` value is a
    // relative basename shared by every desktop process.  It remains useful
    // for matching an already configured native game, but would make the
    // guided picker list the whole desktop session.  A Windows executable in
    // cmdline is still explicit enough to present; native entries require the
    // full executable link.
    (candidate.is_wine && looks_like_windows_executable(&candidate.executable_name))
        || candidate.host_executable_path.is_absolute()
}

fn is_ignored_host(name: &str) -> bool {
    matches!(
        name,
        "wine"
            | "wine64"
            | "wine-preloader"
            | "wine64-preloader"
            | "wineserver"
            | "steam"
            | "steamwebhelper"
            | "heroic"
            | "lutris"
            | "flatpak"
            | "bwrap"
            | "pressure-vessel"
            | "umu-run"
            | "krotrek"
            | "krotrekd"
    )
}

fn is_wine_host(name: &str) -> bool {
    matches!(
        normalize_name(name).as_str(),
        "wine" | "wine64" | "wine-preloader" | "wine64-preloader"
    )
}

fn looks_like_windows_executable(value: &str) -> bool {
    let value = value.trim_matches('"').replace('\\', "/");
    value
        .strip_suffix(" (deleted)")
        .unwrap_or(&value)
        .to_ascii_lowercase()
        .ends_with(".exe")
}

fn executable_basename(path: &Path) -> Option<String> {
    let value = path.to_string_lossy().replace('\\', "/");
    let name = value.trim_matches('"').rsplit('/').next()?;
    let name = name.strip_suffix(" (deleted)").unwrap_or(name);
    (!name.is_empty()).then(|| name.to_owned())
}

fn normalize_name(value: &str) -> String {
    let value = value.trim_matches('"').replace('\\', "/");
    let name = value.rsplit('/').next().unwrap_or_default();
    name.strip_suffix(" (deleted)")
        .unwrap_or(name)
        .to_ascii_lowercase()
}

fn normalize_command_line(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn path_equal(left: &Path, right: &Path) -> bool {
    let left_text = left.to_string_lossy().replace('\\', "/");
    let right_text = right.to_string_lossy().replace('\\', "/");
    left_text
        .trim_end_matches('/')
        .eq_ignore_ascii_case(right_text.trim_end_matches('/'))
        || fs::canonicalize(left)
            .ok()
            .zip(fs::canonicalize(right).ok())
            .is_some_and(|(left, right)| left == right)
}

/// Resolve a Wine drive path through a known prefix's dosdevices links.
/// This works when a sandbox prevents reading the process's WINEPREFIX.
pub fn resolve_wine_drive_path(value: &Path, wine_prefix: &Path) -> Option<PathBuf> {
    let path = value.to_string_lossy().replace('\\', "/");
    let bytes = path.as_bytes();
    if bytes.len() < 3 || bytes[1] != b':' || bytes[2] != b'/' {
        return None;
    }
    let relative = Path::new(&path[3..]);
    if relative
        .components()
        .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return None;
    }
    let drive = bytes[0].to_ascii_lowercase();
    if !drive.is_ascii_alphabetic() {
        return None;
    }
    let drive_root = fs::canonicalize(
        wine_prefix
            .join("dosdevices")
            .join(format!("{}:", drive as char)),
    )
    .ok();
    let root = match (drive, drive_root) {
        (_, Some(root)) => root,
        (b'z', None) => PathBuf::from("/"),
        (b'c', None) => wine_prefix.join("drive_c"),
        _ => return None,
    };
    Some(root.join(relative))
}

fn wine_drive_path_has_prefix(prefix: &Path, value: &Path, wine_prefix: Option<&Path>) -> bool {
    if let Some(wine_prefix) = wine_prefix {
        return resolve_wine_drive_path(value, wine_prefix)
            .is_some_and(|path| path_has_prefix(prefix, &path));
    }
    // Z: is the standard host-root mapping even when no prefix is available.
    let path = value.to_string_lossy().replace('\\', "/");
    path.get(..3)
        .is_some_and(|head| head.eq_ignore_ascii_case("z:/"))
        && Path::new(&path[3..])
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
        && path_has_prefix(prefix, Path::new(&format!("/{}", &path[3..])))
}

fn path_has_prefix(prefix: &Path, value: &Path) -> bool {
    let prefix = prefix.to_string_lossy().replace('\\', "/");
    let value = value.to_string_lossy().replace('\\', "/");
    let prefix = prefix.trim_end_matches('/');
    let value = value.trim_end_matches('/');
    let Some(head) = value.get(..prefix.len()) else {
        return false;
    };
    head.eq_ignore_ascii_case(prefix)
        && (value.len() == prefix.len() || value.as_bytes().get(prefix.len()) == Some(&b'/'))
}

fn current_uid() -> u32 {
    fs::metadata("/proc/self")
        .map(|metadata| metadata.uid())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root() -> PathBuf {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("krotrek-proc-{}-{suffix}", std::process::id()))
    }

    fn stat_line(pid: u32, comm: &str, start_ticks: u64) -> String {
        let mut fields = vec!["0".to_string(); 19];
        fields[18] = start_ticks.to_string();
        format!("{pid} ({comm}) S {}\n", fields.join(" "))
    }

    fn fake_process(
        root: &Path,
        pid: u32,
        comm: &str,
        exe: &Path,
        cmdline: &[&str],
        start: u64,
        env: Option<&str>,
    ) {
        let dir = root.join(pid.to_string());
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("stat"), stat_line(pid, comm, start)).unwrap();
        symlink(exe, dir.join("exe")).unwrap();
        fs::write(dir.join("cmdline"), cmdline.join("\0")).unwrap();
        if let Some(env) = env {
            fs::write(dir.join("environ"), format!("WINEPREFIX={env}\0")).unwrap();
        }
    }

    fn scanner_root() -> PathBuf {
        let root = temp_root();
        fs::create_dir_all(root.join("sys/kernel/random")).unwrap();
        fs::write(root.join("sys/kernel/random/boot_id"), "boot-test\n").unwrap();
        root
    }

    #[test]
    fn identifies_start_ticks_and_matches_native_processes() {
        let root = scanner_root();
        let host_exe = root.join("games/native-game");
        fs::create_dir_all(host_exe.parent().unwrap()).unwrap();
        fs::write(&host_exe, "").unwrap();
        fake_process(
            &root,
            100,
            "native-game",
            &host_exe,
            &["/games/native-game", "--fullscreen"],
            42,
            None,
        );

        let scanner =
            ProcScanner::with_root_and_uid(&root, fs::metadata(".").unwrap().uid()).unwrap();
        let mut matcher = ProcessMatcher::new("native-game");
        matcher.path_prefix = Some(root.join("games"));
        matcher.command_line_suffix = Some("--fullscreen".to_string());
        let candidates = scanner.scan(&[matcher]).unwrap();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].identity.start_ticks, 42);
        assert_eq!(candidates[0].identity.stable_key(), "boot-test:100:42");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn recognizes_wine_game_argument_and_prefix_but_ignores_helpers() {
        let root = scanner_root();
        let wine = root.join("usr/bin/wine64");
        let wineserver = root.join("usr/bin/wineserver");
        fs::create_dir_all(wine.parent().unwrap()).unwrap();
        fs::write(&wine, "").unwrap();
        fs::write(&wineserver, "").unwrap();
        fake_process(
            &root,
            101,
            "wine64",
            &wine,
            &["wine64", "/home/me/.wine/drive_c/Games/Game.exe", "-novid"],
            10,
            Some("/home/me/.wine"),
        );
        fake_process(
            &root,
            102,
            "wineserver",
            &wineserver,
            &["wineserver"],
            11,
            None,
        );

        let scanner =
            ProcScanner::with_root_and_uid(&root, fs::metadata(".").unwrap().uid()).unwrap();
        let candidates = scanner.scan_all().unwrap();
        assert_eq!(candidates.len(), 1);
        let candidate = &candidates[0];
        assert_eq!(candidate.executable_name, "Game.exe");
        assert_eq!(candidate.wine_prefix, Some(PathBuf::from("/home/me/.wine")));

        let mut matcher = ProcessMatcher::new("game.exe");
        matcher.wine_prefix = Some(PathBuf::from("/home/me/.wine"));
        assert!(matcher.matches(candidate).is_some());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn pid_reuse_is_distinguished_by_start_ticks() {
        let first = ProcessIdentity {
            boot_id: "boot".into(),
            pid: 12,
            start_ticks: 1,
        };
        let second = ProcessIdentity {
            boot_id: "boot".into(),
            pid: 12,
            start_ticks: 2,
        };
        assert_ne!(first, second);
        assert_ne!(first.stable_key(), second.stable_key());
    }

    #[test]
    fn krotrek_processes_are_never_game_candidates() {
        let candidate = ProcessCandidate {
            identity: ProcessIdentity {
                boot_id: "boot".into(),
                pid: 42,
                start_ticks: 1,
            },
            host_executable_path: PathBuf::from("/usr/lib/krotrek/krotrekd"),
            executable_path: PathBuf::from("/usr/lib/krotrek/krotrekd"),
            executable_name: "krotrekd".into(),
            command_line: vec!["/usr/lib/krotrek/krotrekd".into()],
            command_line_suffix: String::new(),
            wine_prefix: None,
            is_wine: false,
            steam_app_id: None,
        };
        assert!(!is_plausible_game(&candidate));
    }

    #[test]
    fn identifies_steam_launched_games_by_app_id() {
        let root = scanner_root();
        let exe = root.join("bin/game");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, "").unwrap();
        let process = |pid: u32, cmdline: &[&str], environ: Option<&str>| {
            fake_process(&root, pid, "game", &exe, cmdline, 1, None);
            if let Some(environ) = environ {
                fs::write(root.join(pid.to_string()).join("environ"), environ).unwrap();
            }
        };
        // A game whose environment Steam set.
        process(200, &["/games/native"], Some("HOME=/h\0SteamAppId=480\0"));
        // Reaper's command line, readable where a sandbox hides environ.
        process(
            201,
            &["reaper", "SteamLaunch", "AppId=570", "--", "/games/other"],
            None,
        );
        // Non-Steam shortcuts.
        process(202, &["/games/shortcut"], Some("SteamAppId=0\0"));
        process(
            203,
            &["reaper", "SteamLaunch", "AppId=3000000000", "--", "/x"],
            None,
        );
        // An AppId argument of the game itself, after reaper's `--`.
        process(204, &["reaper", "SteamLaunch", "--", "AppId=10"], None);

        let scanner =
            ProcScanner::with_root_and_uid(&root, fs::metadata(".").unwrap().uid()).unwrap();
        let ids = scanner
            .scan_processes()
            .unwrap()
            .into_iter()
            .map(|candidate| (candidate.identity.pid, candidate.steam_app_id))
            .collect::<Vec<_>>();
        assert_eq!(
            ids,
            [
                (200, Some("480".to_owned())),
                (201, Some("570".to_owned())),
                (202, None),
                (203, None),
                (204, None),
            ]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn restricted_proc_uses_comm_and_cmdline_when_exe_and_environ_are_hidden() {
        let root = scanner_root();
        let dir = root.join("103");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("stat"), stat_line(103, "deadcells.exe", 12)).unwrap();
        fs::write(dir.join("comm"), "deadcells.exe\n").unwrap();
        fs::write(
            dir.join("cmdline"),
            "Z:\\home\\me\\Games\\Dead Cells\\deadcells.exe\x0012",
        )
        .unwrap();

        let scanner =
            ProcScanner::with_root_and_uid(&root, fs::metadata(".").unwrap().uid()).unwrap();
        let candidates = scanner.scan_all().unwrap();
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].executable_name, "deadcells.exe");
        assert_eq!(
            candidates[0].host_executable_path,
            PathBuf::from("deadcells.exe")
        );
        assert_eq!(candidates[0].wine_prefix, None);
        assert!(
            ProcessMatcher::new("deadcells.exe")
                .matches(&candidates[0])
                .is_some()
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn file_matcher_handles_common_wine_drive_paths() {
        let mut candidate = ProcessCandidate {
            identity: ProcessIdentity {
                boot_id: "boot".into(),
                pid: 1,
                start_ticks: 1,
            },
            host_executable_path: PathBuf::from("/usr/bin/wine"),
            executable_path: PathBuf::from("Z:\\home\\me\\Games\\Game.exe"),
            executable_name: "Game.exe".into(),
            command_line: Vec::new(),
            command_line_suffix: String::new(),
            wine_prefix: Some(PathBuf::from("/home/me/.wine")),
            is_wine: true,
            steam_app_id: None,
        };
        let mut matcher = ProcessMatcher::new("Game.exe");
        matcher.path_prefix = Some(PathBuf::from("/home/me/Games"));
        matcher.wine_prefix = candidate.wine_prefix.clone();
        assert!(matcher.matches(&candidate).is_some());
        candidate.executable_path = PathBuf::from("C:\\Games\\Game.exe");
        matcher.path_prefix = Some(PathBuf::from("/home/me/.wine/drive_c/Games"));
        assert!(matcher.matches(&candidate).is_some());
        matcher.path_prefix = Some(PathBuf::from("/home/me/.wine/drive_c/Other"));
        assert!(matcher.matches(&candidate).is_none());
    }

    #[test]
    fn faugus_drive_mapping_matches_real_game_without_readable_environ() {
        let root = temp_root();
        let prefix = root.join("Faugus/deadcells");
        let game_dir = root.join("Games/Dead Cells");
        fs::create_dir_all(prefix.join("dosdevices")).unwrap();
        fs::create_dir_all(&game_dir).unwrap();
        fs::write(game_dir.join("deadcells.exe"), "").unwrap();
        symlink(&root, prefix.join("dosdevices/s:")).unwrap();
        let windows_path = PathBuf::from("S:\\Games\\Dead Cells\\deadcells.exe");
        let game = ProcessCandidate {
            identity: ProcessIdentity {
                boot_id: "boot".into(),
                pid: 42,
                start_ticks: 1,
            },
            host_executable_path: PathBuf::from("deadcells.exe"),
            executable_path: windows_path.clone(),
            executable_name: "deadcells.exe".into(),
            command_line: vec![windows_path.to_string_lossy().into_owned()],
            command_line_suffix: String::new(),
            wine_prefix: None,
            is_wine: true,
            steam_app_id: None,
        };
        let matcher = ProcessMatcher {
            executable_name: "deadcells.exe".into(),
            executable_path: None,
            path_prefix: Some(game_dir.clone()),
            command_line_suffix: None,
            wine_prefix: Some(prefix.clone()),
        };
        assert!(matcher.matches(&game).is_some());
        let wrapper = ProcessCandidate {
            host_executable_path: PathBuf::from("python3"),
            command_line: vec![
                "python3".into(),
                windows_path.to_string_lossy().into_owned(),
            ],
            ..game.clone()
        };
        assert!(matcher.matches(&wrapper).is_none());
        let native_wrapper = ProcessCandidate {
            executable_path: game_dir.join("deadcells.exe"),
            command_line: vec![
                "python3".into(),
                game_dir
                    .join("deadcells.exe")
                    .to_string_lossy()
                    .into_owned(),
            ],
            ..game.clone()
        };
        assert!(matcher.matches(&native_wrapper).is_none());
        let other_prefix = root.join("Faugus/other");
        fs::create_dir_all(other_prefix.join("dosdevices")).unwrap();
        symlink(root.join("other-root"), other_prefix.join("dosdevices/s:")).unwrap();
        let wrong_matcher = ProcessMatcher {
            wine_prefix: Some(other_prefix),
            ..matcher
        };
        assert!(wrong_matcher.matches(&game).is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn relative_wine_executable_uses_process_working_directory() {
        let root = scanner_root();
        let game_dir = root.join("Games/Example");
        let wine = root.join("usr/bin/wine");
        fs::create_dir_all(&game_dir).unwrap();
        fs::create_dir_all(wine.parent().unwrap()).unwrap();
        fs::write(&wine, "").unwrap();
        fs::write(game_dir.join("Example.exe"), "").unwrap();
        fake_process(
            &root,
            107,
            "wine",
            &wine,
            &["wine", "Example.exe"],
            10,
            Some("/prefix/example"),
        );
        symlink(&game_dir, root.join("107/cwd")).unwrap();
        let scanner =
            ProcScanner::with_root_and_uid(&root, fs::metadata(".").unwrap().uid()).unwrap();
        let candidate = scanner.scan_all().unwrap().remove(0);
        assert_eq!(candidate.executable_path, game_dir.join("Example.exe"));
        let mut matcher = ProcessMatcher::new("Example.exe");
        matcher.path_prefix = Some(game_dir);
        matcher.wine_prefix = Some(PathBuf::from("/prefix/example"));
        assert!(matcher.matches(&candidate).is_some());
        fs::remove_dir_all(root).unwrap();
    }
}
