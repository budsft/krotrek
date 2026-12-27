use std::process::{Command, Output};

/// Runs the daemon with an empty home and no session bus, and checks that it
/// left the home empty.
fn krotrekd(argument: &str) -> Output {
    let home = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_krotrekd"))
        .arg(argument)
        .env_clear()
        .env("HOME", home.path())
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
        .output()
        .unwrap();
    assert_eq!(home.path().read_dir().unwrap().count(), 0, "{argument}");
    output
}

#[test]
fn version_is_printed_without_starting_the_daemon() {
    for argument in ["--version", "-V"] {
        let output = krotrekd(argument);
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            format!("krotrekd {}\n", env!("CARGO_PKG_VERSION"))
        );
    }
}

#[test]
fn unknown_arguments_do_not_start_the_daemon() {
    let output = krotrekd("--help");
    assert!(!output.status.success());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .contains("unknown argument \"--help\"")
    );
}
