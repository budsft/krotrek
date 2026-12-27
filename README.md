<img src="packaging/krotrek.svg" alt="" width="96" height="96">

# Krotrek

[![Checks](https://github.com/budsft/krotrek/actions/workflows/checks.yml/badge.svg?branch=main)](https://github.com/budsft/krotrek/actions/workflows/checks.yml)
[![Release](https://img.shields.io/github/v/release/budsft/krotrek)](https://github.com/budsft/krotrek/releases/latest)
[![License: MIT](https://img.shields.io/github/license/budsft/krotrek)](LICENSE)

Krotrek is a small Linux tracker for offline games. It maintains a local game
Library, tracks playtime and achievement unlocks, and is not a launcher.
Everything works on one computer without a server; to keep a copy elsewhere, it
can sync to a self-hosted [Krollect](https://github.com/budsft/krollect).
`krotrekd` is the only resident process. The `krotrek` Qt 6 / Kirigami window
opens the Library, settings, and diagnostics.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/library-dark.webp">
  <img alt="The Library in the Modern layout: fourteen game posters, each with its playtime and when it was last played, beside a sidebar of pages and recent games" src="docs/screenshots/library-light.webp" width="860">
</picture>

- **Playtime without a launcher.** Start games however you like. Krotrek
  recognizes the running game and records the session.
- **Achievements from local files.** Unlocks are read from the Steam client's
  own stats and from emulator saves in your Wine and Proton prefixes, with
  names, icons, and global rates.
- **Native Plasma notifications** when a game starts, stops, or unlocks an
  achievement, each with an optional chime.
- **Your history stays yours.** It lives in a local database. Move it to another
  computer with a file, or import the playtime Steam already recorded.
- **Three window layouts**, light or dark with your color scheme.
- **Light.** A Rust daemon with no Qt in it; the window runs only while open.

## Screenshots

| | |
|:-:|:-:|
| <img alt="A game's page: playtime, last played, 46 of 98 achievements with the latest unlock and recent icons, and a list of sessions" src="docs/screenshots/game.webp" width="420"> | <img alt="The achievement list: each unlock with its icon, description, date, and the share of players who have it" src="docs/screenshots/achievements.webp" width="420"> |
| **A game's page**, with its latest unlocks and sessions | **Achievements** with global rates; rare ones shine |
| <img alt="The Discovery page: a Games folder scanned automatically, and process scanning turned on" src="docs/screenshots/discovery.webp" width="420"> | <img alt="The Transfer page: play sessions with checkboxes, filters, and an export button" src="docs/screenshots/transfer.webp" width="420"> |
| **Discovery** scans only the folders you add | **Transfer** moves history between computers |
| <img alt="The Classic layout: page tiles on the left and posters on the right" src="docs/screenshots/classic.webp" width="420"> | <img alt="The Minimal layout: a narrow window with one row per game" src="docs/screenshots/minimal.webp" width="260"> |
| **Classic** layout | **Minimal** layout |

<p align="center">
  <img alt="A Plasma notification from Krotrek: Victory! Obtain the Amulet of Yendor, with the achievement's icon, above the panel with Krotrek's tray icon" src="docs/screenshots/notification.webp" width="430"><br>
  <b>Notifications</b> are native Plasma ones, with the achievement's own icon
</p>

The games shown are open source, their artwork belongs to their projects, and
the play history is made up.

## Install

Download the x86-64 package for your distribution from the
[latest release](https://github.com/budsft/krotrek/releases/latest), then install
it from the download folder:

```sh
# Arch Linux
sudo pacman -U ./krotrek-<version>-1-x86_64.pkg.tar.zst

# Debian 13 (trixie)
sudo apt install ./krotrek_<version>_amd64.deb
```

Start the daemon for your user, then open **Krotrek** from the application menu:

```sh
systemctl --user daemon-reload
systemctl --user enable --now krotrekd.service
```

To build it yourself, see [Build from a checkout](docs/development.md#build-from-a-checkout).
Report problems in the [issue tracker](https://github.com/budsft/krotrek/issues).

## First steps

1. On the **Discovery** page, choose **Add location** and pick a folder:
   - for games played through Steam, `~/.local/share/Steam/appcache/stats`
     (Flatpak Steam:
     `~/.var/app/com.valvesoftware.Steam/.local/share/Steam/appcache/stats`);
   - for other Windows games, a Wine prefix or the folder that holds your
     prefixes.
2. Turn on **Auto** for a location to have it checked regularly, or use
   **Scan Now**.
3. Play. Games started by Steam are recognized on their own. For others,
   Krotrek looks for the executable itself; if it cannot tell which one it is,
   choose it on the game's page.

The [guide](docs/guide.md) explains each part in detail.

## Privacy

Krotrek has no account and no telemetry. It scans only the folders you add and
never writes into games or prefixes. It uses the network to fetch public titles,
artwork, and achievement lists for the games in your Library from Steam, Steam
Hunters, and, with your own API key, SteamGridDB, and to sync with a Krollect
server if you connect one.

## Documentation

- [Guide](docs/guide.md): discovery, tracking, sync, notifications, transfer,
  artwork, and layouts
- [Developing Krotrek](docs/development.md): building, the D-Bus interface,
  packages, and releases
- [Contributing](CONTRIBUTING.md) and [security policy](SECURITY.md)

## License

[MIT](LICENSE)
