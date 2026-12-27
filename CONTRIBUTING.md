# Contributing to Krotrek

Thanks for helping. Bug reports, ideas, and pull requests are all welcome.

## Reporting bugs and ideas

Use the [issue forms](https://github.com/budsft/krotrek/issues/new/choose).
For bugs, the version (at the bottom of **Settings**), your distribution, and
the daemon's log help the most:

```sh
journalctl --user -u krotrekd.service -b
```

The log can name your games and folders, so read it before posting it. Security
issues go through [private reporting](SECURITY.md) instead.

## Building

See [Build from a checkout](docs/development.md#build-from-a-checkout). The
[guide](docs/guide.md) describes how the parts are meant to behave.

To try a change without touching your own Library, run the daemon and window on
their own D-Bus session with scratch folders:

```sh
cargo build --release --workspace
export XDG_CONFIG_HOME=/tmp/krotrek-test/config XDG_DATA_HOME=/tmp/krotrek-test/data \
       XDG_CACHE_HOME=/tmp/krotrek-test/cache
dbus-run-session -- sh -c 'target/release/krotrekd & target/release/krotrek; kill $!'
```

## Before opening a pull request

The **Checks** workflow runs these; running them first saves a round trip:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

## Guidelines

- **Keep the daemon light.** It runs all day beside games: no Qt in `krotrekd`,
  bounded scans, and no work while nothing changes. See
  [Resource expectations](docs/guide.md#resource-expectations).
- **Never lose or invent history.** An unlock is never relocked, and importing
  the same data twice changes nothing.
- **Never write into games**, Wine prefixes, or emulator saves.
- **Tracking and storage changes get tests**, next to the code in
  `crates/core` and `crates/daemon`.
- **Small, focused pull requests**, with screenshots for anything visible.

By contributing you agree that your work is released under the
[MIT license](LICENSE), and to follow the [code of conduct](CODE_OF_CONDUCT.md).
