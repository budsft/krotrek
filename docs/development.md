# Developing Krotrek

Building, packaging, and releasing Krotrek, and the D-Bus interface between
its window and daemon. For what it does and how, see the [guide](guide.md).

- [Build from a checkout](#build-from-a-checkout)
- [D-Bus interface](#d-bus-interface)
- [KDE user service and Linux packages](#kde-user-service-and-linux-packages)

## Build from a checkout

The workspace requires a stable Rust toolchain, Qt 6 development headers,
`pkg-config`, the KDE Kirigami QML module, and the
[mold](https://github.com/rui314/mold) linker, which `.cargo/config.toml`
selects (with GCC 12 or newer, or Clang). The CXX-Qt build links only the GUI
binary against Qt; `krotrekd` has no Qt dependency.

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

It takes no arguments except `--version`, which prints the version and exits
without opening the history.

For a local Kronoir development server, explicitly enable loopback HTTP in the
Connection page. Remote servers must use HTTPS. Configure the Kronoir base URL
(for example https://kronoir.example) and use Authorization: Bearer <token>.
Krotrek derives the versioned /api/v1/sync/progress, catalog, and asset routes;
the abandoned /api/v1/game-sync endpoint is rejected.

## D-Bus interface

The settings window communicates with the daemon through the per-user D-Bus
service `io.github.budsft.Krotrek1` at
`/io/github/budsft/Krotrek1`. The interface is intentionally small:

| Method | Arguments | Result |
| --- | --- | --- |
| `GetStatus` | — | status JSON |
| `ListProfiles` | — | confirmed profile JSON array |
| `ListLibrary` / `GetLibraryGame` | — / profile UUID | Library summary/detail JSON |
| `SetGameInstallPath` | profile UUID, install folder | — |
| `GetDiscoverySettings` | — | locations, interval, scan and cleanup status JSON |
| `UpsertDiscoveryLocation` | location JSON | saved location JSON |
| `RemoveDiscoveryLocation` | location UUID | boolean |
| `SetAutoScanInterval` | seconds | — |
| `SetProcessScanning` | enabled, Steam detection booleans, interval seconds | — |
| `RestoreIgnoredLaunchedGame` | AppID | boolean |
| `AddAvailableGames` | location UUID, JSON array of AppIDs | number added |
| `ScanDiscoveryLocation` | location UUID | queued acknowledgement JSON |
| `ScanAllDiscoveryLocations` | — | number of queued locations |
| `RestoreIgnoredGame` | location UUID, AppID | boolean |
| `ListCandidates` | — | running-process candidate JSON array |
| `Discover` | selected absolute directory | discovery report JSON |
| `UpsertProfile` | profile JSON | — |
| `BindProfileProcess` | profile UUID, matcher JSON | — |
| `BindProfileExecutable` | profile UUID, selected .exe path | — |
| `RemoveProfile` | profile UUID | boolean |
| `RemoveAndIgnore` | profile UUID | boolean |
| `RemoveAchievementSource` | profile UUID, achievement file path | boolean |
| `RefreshGameMetadata` | AppID | — |
| `ListArtwork` | AppID, `poster`/`icon`/`hero` | SteamGridDB images and current choice JSON |
| `SetArtwork` | AppID, `poster`/`icon`/`hero`, image URL or empty for automatic | — |
| `GetCleanupStatus` | — | pending cleanup JSON |
| `Rescan` | Steam app ID, or empty for all profiles | queued acknowledgement JSON |
| `Pause` / `Resume` | — | — |
| `SyncNow` | — | — |
| `SetAutoSync` | enabled boolean | — |
| `SetEndpoint` | URL or empty to disconnect, allow-loopback-HTTP boolean | — |
| `SetNotifications` | enabled boolean | — |
| `SetNotificationOptions` | options JSON (`notify_game_stopped`, `sound_game_started`, `sound_game_stopped`, `sound_achievement`); absent options are kept | — |
| `PreviewSound` | sound key | — |
| `ListSessions` | — | completed-session JSON array |
| `ExportSessions` | export request JSON | session export document JSON |
| `MarkSessionsExported` | session UUID JSON array | — |
| `PreviewSessionImport` | session export document JSON | import report JSON |
| `ImportSessions` | session export document JSON | import report JSON |
| `ListSteamPlaytime` | — | Steam playtime per game JSON array |
| `ImportSteamPlaytime` | JSON array of AppIDs | import report JSON |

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

The helper creates a clean source archive from the checkout, runs the normal
`PKGBUILD`, and writes the resulting
`krotrek-<version>-1-x86_64.pkg.tar.zst` to `dist/`. The version comes from
`Cargo.toml`, and the helper stops if the `PKGBUILD` `pkgver` differs. Pass normal `makepkg` options
after the command; for example, `-s` installs missing repository dependencies
and `-i` installs the completed package.

### AUR

Krotrek is not on the AUR yet. Publishing needs an AUR account with an SSH key.
After the GitHub release for the version in `packaging/arch/PKGBUILD` exists,
generate the AUR files:

```sh
./packaging/arch/prepare-aur.sh
```

It downloads the tagged source archive, fills in its BLAKE2 checksum, and writes
`PKGBUILD` and `.SRCINFO` to `dist/aur/`. Check that the result builds, then
push it:

```sh
(cd dist/aur && makepkg -s --cleanbuild)
git clone ssh://aur@aur.archlinux.org/krotrek.git ../krotrek-aur
cp dist/aur/PKGBUILD dist/aur/.SRCINFO ../krotrek-aur/
cd ../krotrek-aur
git add PKGBUILD .SRCINFO
git commit -m "Update to <version>"
git push origin HEAD:master
```

The first push creates the package; cloning before that gives an empty
repository. Commit only these two files. For later releases, pull the existing
clone instead of cloning again.

### Checks

The **Checks** workflow runs on every pull request and every push to `main`:
`cargo fmt --check`, `cargo clippy -D warnings`, and `cargo test` for the whole
workspace on Debian trixie, plus `cargo audit`. The Cargo registry and build
output are cached; only `main` saves the cache, and pull requests reuse it.

### Releases

Bump the version in `Cargo.toml`, `Cargo.lock`, and `packaging/arch/PKGBUILD`,
add a `packaging/debian/changelog` entry, and merge to `main`. When the
**Checks** workflow passes there and the version has no GitHub release yet, the
**Release** workflow builds the Arch package on Arch Linux and the Debian package
on Debian trixie, then publishes both as release `v<version>`, which also creates
the tag. Other pushes to `main` release nothing. The workflow can also be started
from the Actions tab (or `gh workflow run release.yml`). It does not run tests
itself.
