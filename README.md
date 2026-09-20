# Krotrek

Krotrek is a small Linux client for [Krollect](https://github.com/budsft/krollect).
It tracks playtime and offline achievement unlocks; it is not a launcher or a
game library. `krotrekd` is the only resident process. The `krotrek` Qt 6 /
Kirigami window starts on demand for setup and diagnostics.

## Design

The daemon watches only profiles the user has confirmed. It observes the
same-user process table, joins matching process lifetimes into one monotonic
session, and reads achievement snapshots from the game’s containing directory.
Goldberg/GBE JSON and CODEX/RUNE INI snapshots are normalized into the shared
core model. Atomic file replacement, partial writes, inotify overflow, daemon
restarts, and offline sync are handled without relocking a previously observed
achievement.

The settings window communicates with the daemon through the per-user D-Bus
service `io.github.budsft.Krotrek1` at
`/io/github.budsft/Krotrek1`. The interface is intentionally small:

| Method | Arguments | Result |
| --- | --- | --- |
| `GetStatus` | — | status JSON |
| `ListProfiles` | — | confirmed profile JSON array |
| `ListCandidates` | — | running-process candidate JSON array |
| `Discover` | selected absolute directory | discovery report JSON |
| `UpsertProfile` | profile JSON | — |
| `RemoveProfile` | profile UUID | boolean |
| `Rescan` | Steam app ID, or empty for all profiles | queued acknowledgement JSON |
| `Pause` / `Resume` | — | — |
| `SyncNow` | — | — |
| `SetEndpoint` | URL, allow-loopback-HTTP boolean | — |
| `SetNotifications` | enabled boolean | — |

Tokens are never D-Bus arguments. The UI stores the explicit fallback token at
`$XDG_CONFIG_HOME/krotrek/api-token` with mode `0600`; the daemon prefers KDE
Secret Service/KWallet and reads that file only when the secret backend is not
available. Configuration and SQLite state follow the normal XDG locations.

## Credential-free achievement setup

The settings window's **Achievement Setup** page can fetch an achievement
catalog from Steam's public keyless `GetGameAchievements` endpoint, with
SteamHunters and SteamCommunity fallbacks. It never accepts a Steam API key,
account cookie, username, or password. An existing local Goldberg-compatible
`achievements.json` can be imported when public sources and the cache are
unavailable.

Metadata is normalized by Steam AppID, language, source, and stable achievement
API name. Validated icons are stored by SHA-256 below
`$XDG_DATA_HOME/krotrek/achievement-assets`; catalog revisions and the
Goldberg-compatible definition used by notifications are retained below
`$XDG_DATA_HOME/krotrek/achievement-catalogs`. SQLite keeps the same normalized
definitions, asset hashes, and generation history, so a saved catalog can be
regenerated while offline.

Krotrek detects Goldberg/GBE Fork, CODEX, RUNE, SmartSteamEmu, ALI213, CPY,
TENOKE, EMPRESS, and Online-Fix layouts. Native, merge-preserving writers are
currently enabled only for Goldberg/GBE Fork and CODEX/RUNE. Every write is
shown in a dry-run preview, bound to that exact selection, checked for
concurrent edits, and backed up before replacement. Other detected families
remain catalog-only until their formats have verified fixtures.

Achievement catalogs and content-addressed images are uploaded to Krollect
through an independent queue. Progress acknowledgements are never blocked by
catalog or image failures. The normalized AppID/language/API-name identity,
provenance, source URLs, and content hashes are server-facing fields; machine-
local paths remain client-only. The SQLite queue discovers pending catalogs on
daemon startup and the Achievement Setup page wakes a running daemon through
SyncNow.

## Build from a checkout

The workspace requires a stable Rust toolchain, Qt 6 development headers,
`pkg-config`, and the KDE Kirigami QML module. The CXX-Qt build links only the
GUI binary against Qt; `krotrekd` has no Qt dependency.

```sh
cargo build --workspace --release
cargo test --workspace
```

Run the settings window inside a graphical user session:

```sh
cargo run --release -p krotrek-ui --bin krotrek
```

The daemon can be launched directly while developing:

```sh
cargo run --release -p krotrekd --bin krotrekd
```

For a local Krollect development server, explicitly enable loopback HTTP in the
Connection page. Remote servers must use HTTPS. Configure the Krollect base URL
(for example https://krollect.example) and use Authorization: Bearer <token>.
Krotrek derives the versioned /api/v1/sync/progress, catalog, and asset routes;
the abandoned /api/v1/game-sync endpoint is rejected.

## KDE user service and Linux packages

The package installs `krotrekd.service` as a user unit and the desktop entry
`io.github.budsft.krotrek.desktop`. Enable it after installation (or let the
first-run setup do so):

```sh
systemctl --user daemon-reload
systemctl --user enable --now krotrekd.service
```

The unit runs in `background.slice`, has a low scheduling priority, and uses
systemd filesystem protections while retaining access to the XDG Krotrek
directories. It is intentionally not a Flatpak: host `/proc` and user-selected
Wine/Proton prefixes must remain observable.

Build a Debian package directly (without requiring debhelper) with:

```sh
./packaging/build-deb.sh
```

The resulting package is written to `dist/`. Debian source-package scaffolding
is also provided under `packaging/debian` for distribution maintainers.

The Debian scaffolding is under `packaging/debian`; it does not vendor Cargo
dependencies. Distribution maintainers should provide a normal Cargo source
tarball or use the project’s lockfile and an offline registry mirror.

### Arch Linux

An Arch `PKGBUILD` is provided under `packaging/arch`. To package the current
checkout on an Arch machine with the build dependencies installed, run:

```sh
./packaging/arch/build-local.sh
```

The helper creates a clean source archive from the checkout, verifies it with a
BLAKE2 checksum, runs the normal `PKGBUILD`, and writes the resulting
`krotrek-0.1.0-1-x86_64.pkg.tar.zst` to `dist/`. Pass normal `makepkg` options
after the command; for example, `-s` installs missing repository dependencies
and `-i` installs the completed package.

For release or clean-chroot builds, copy `packaging/arch/PKGBUILD` to an empty
packaging directory and run `makepkg`. Its default source is the matching
GitHub `v0.1.0` tag. Replace the temporary `SKIP` release checksum with the
tagged archive’s BLAKE2 checksum before publishing the recipe to the AUR or an
Arch repository.

## Resource expectations

With no active game and no pending sync, the daemon performs no network
requests, checks processes at a low cadence, and reconciles watched paths once
per minute. The target is less than 0.5% of one CPU averaged over five minutes
and less than 35 MiB resident memory on a typical KDE Plasma desktop.
