# Krotrek guide

How Krotrek finds games, tracks them, and stores what it records. To install
it, see the [README](../README.md#install).

- [Discovery locations](#discovery-locations)
- [Steam games](#steam-games)
- [Playtime and achievements](#playtime-and-achievements)
- [Kronoir sync and pausing](#kronoir-sync-and-pausing)
- [Notifications](#notifications)
- [Transferring play history](#transferring-play-history)
- [Achievement metadata and artwork](#achievement-metadata-and-artwork)
- [Window layout and Library views](#window-layout-and-library-views)
- [Resource expectations](#resource-expectations)

## Discovery locations

The daemon scans only Wine prefixes or prefix containers explicitly added by
the user. Automatic locations are scanned at startup and at a configurable
global interval (60 seconds by default, valid range 15 seconds to 24 hours);
manual locations are scanned only on request. Scans are bounded, do not follow
directory symlinks, and stop descending after recognizing a prefix. Discovered
prefix AppIDs are merged into the durable Library even
before a runtime achievement file exists.

Changing a location's folder scans the new one at once, also for a manual
location. Achievement sources outside the new folder are then forgotten. A game
found in both places keeps its history, and its executable binding follows it
to the new prefix. A game that is no longer found stays in the Library without
a source if it has playtime, unlocks, or settings of its own, and is removed
otherwise. Nothing is forgotten while the new folder is unavailable. A missing
source, or a broken one left by a removed location, can also be removed on the
game's page.

## Steam games

Games played through the official Steam client are tracked by adding Steam's
`appcache/stats` folder as a discovery location:
`~/.local/share/Steam/appcache/stats`, or
`~/.var/app/com.valvesoftware.Steam/.local/share/Steam/appcache/stats` for
Flatpak Steam. Native and Proton games both write there. Each game's
`UserGameStats_<account>_<appid>.bin` is decoded with the
`UserGameStatsSchema_<appid>.bin` beside it, which Steam writes the first time
the game runs. When several Steam accounts have played a game, Krotrek reads
the account marked most recent in `config/loginusers.vdf`, otherwise the most
recently written file.

That folder holds a file for every game the account has played, so a location
added from this version on imports a Steam game only when there is a reason.
Its first scan records which achievements each game already has and imports
none. Afterwards a game joins the Library when it unlocks an achievement it
did not have then, or when it starts from Steam (see Steam game detection
below). The Discovery page lists the other games with their title,
achievement progress, and when they were last played, read from the local
files without a network request, and each can be added there; adding brings
in its full history. Unchanged files are not read again. Removed games stay
out of the list until restored. Locations added before this version keep
importing every game, and prefix sources always are.

## Playtime and achievements

For playtime, the daemon reads the same-user process table once per process
scan interval (10 seconds by default, valid range 3 to 300 seconds), matches it
against every enabled Library game, and joins matching process lifetimes into
one monotonic session. The Discovery page's **Process Scanning** switch turns
all of this off, including the executable watch below. With its **Steam game
detection** sub-switch on, a game launched by the Steam client is recognized by
its AppID, from the `SteamAppId` environment variable or from Steam's
`reaper SteamLaunch AppId=<appid>` wrapper, so it needs no executable binding;
non-Steam shortcuts are ignored. A Steam-launched game that is not in the
Library yet is added to it, so games without achievements get playtime too.
Removing such a game with **Remove and ignore** keeps detection from adding it
back until it is restored on the Discovery page. Newly discovered games get a
60-second executable watch, checked every 10 seconds. The watch can use a
unique game executable in a running launch command when the process's Wine
prefix is hidden. After the watch, an exact Faugus prefix-to-executable mapping
can bind the game without another process scan. If still unbound, saving a game
install folder triggers one bounded, read-only executable search. Ambiguous
cases remain available for manual selection. Achievement tracking does not
require an active process: the daemon reads the discovered runtime snapshots.
Emulator JSON, INI, and Steam binary stats snapshots are
normalized into the shared core model. Atomic file replacement, partial writes, inotify overflow, daemon
restarts, and offline sync are handled without relocking a previously observed
achievement.

## Kronoir sync and pausing

[Kronoir](https://github.com/budsft/kronoir) is a self-hosted timeline and
tracker, and shows this playtime and these achievements on its game pages. To
connect it, create an upload token in Kronoir under **Settings › Connections**,
then enter Kronoir's address and the token on Krotrek's Connection page.

Kronoir took over from Krollect and accepts the same uploads, so a Krollect
server that is already connected keeps working. To move its history, see
[Coming from an older Kronoir or Krollect](https://github.com/budsft/kronoir#coming-from-an-older-kronoir-or-krollect).
Kronoir's import can also take over the token, and at the same address nothing
in Krotrek has to change.

Kronoir is optional. Until a server is saved on the Connection page, the
window shows nothing about sync. Once one is, sessions and unlocks are sent as
they are recorded, starting with everything recorded before, while **Auto
Sync** is on (the default). With it off they stay local until **Sync now**, and
only the Connection and Status pages show how many there are. **Disconnect**
stops syncing and forgets the server and its token, but no history. Connecting
to another server sends it the full history. **Pause daemon** on the Status page stops all
automatic work until resumed: process, folder, and achievement scans, artwork
and catalog fetches, and automatic sync. Running sessions end, and explicit
requests such as Sync now, Scan now, and Rescan still run. Resuming runs any
overdue scan and reconciles every game's achievements, so unlocks written while
paused are recorded then. The pause persists across daemon restarts.

Tokens are never D-Bus arguments. Each token is stored for the server origin
(scheme, host, and port) it was entered for, so changing the endpoint never
sends an existing token to a different server; enter the token again for the
new server. The UI saves tokens in KDE Secret Service/KWallet and writes the
fallback file `$XDG_CONFIG_HOME/krotrek/api-token` (mode `0600`) only when no
Secret Service provider is available; a later successful keyring save removes
that file. Tokens saved by earlier releases are bound to the configured server
when the daemon starts. The daemon can start before the wallet is open, such as
at boot; the Connection page then shows "Token unavailable", and syncing begins
within seconds of the wallet being opened. Configuration and SQLite state follow
the normal XDG locations.

## Notifications

The daemon sends native Plasma notifications when a tracked game starts,
when it stops (with how long it was played), and when it unlocks an
achievement. Settings › **Notifications** turns them all off, or only the one
for stopped games; a game's own page can silence that game. Unlocks found on
a first scan or imported from another Krotrek are recorded silently.

Each of the three can also play a sound, chosen under **Sounds** from the 16
chimes made for [Vaemur](https://github.com/budsft/vaemur) (bells, futuristic
and cyberpunk styles), or none, the default. The sounds are built into
`krotrekd`, written to `$XDG_CACHE_HOME/krotrek/sounds` the first time they
play, and played with the system's `pw-play` or `paplay` (`aplay` plays only
the Classic chime), so the daemon loads no audio library. An achievement
snapshot with several new unlocks plays its sound once.

## Transferring play history

The Transfer page moves completed play sessions and achievement unlocks offline to
Krotrek on another system through a versioned `*.krotrek.json` file, without Kronoir.
By default it lists sessions recorded on this machine that have not been exported
yet. A date range, a game filter, and per-session checkboxes refine the
selection, and a game's detail page opens Transfer filtered to that game. The
window reads and writes the file itself; the daemon only builds and merges the
JSON content.

Importing shows a preview first and is idempotent. Sessions are keyed by
their UUID, so a re-imported session is reported as already present. A
session whose ID matches stored data that differs is skipped, never
overwritten, because Kronoir rejects a changed session. Unlocks keep the
earliest known time, never relock, and never notify. A game that is not
installed is added to the Library without achievement sources. Discovery
attaches to that entry later. Imported history is queued for Kronoir like
local history.

**Import from Steam…** on the same page adds playtime the Steam client
recorded before Krotrek tracked a game. Steam keeps each game's total minutes
and last launch in `userdata/<account>/config/localconfig.vdf`; Krotrek reads
the file of the account marked most recent in `config/loginusers.vdf`, from
every Steam client installed at a standard place, without a network request.
The dialog lists every game with Steam playtime beside what Krotrek already
has, and nothing about a game is stored until it is checked and imported. For
each checked game, Krotrek adds Steam's total less the playtime it already
has for that game as one session, ending when Steam last launched it and
listed as coming from Steam. Importing again adds only what Steam has counted
since. Games that are not in the Library yet are added without achievement
sources, like games from a transfer file. Playtime Krotrek recorded for the
same AppID outside Steam, such as from an emulator prefix, also counts as
already tracked.

## Achievement metadata and artwork

Public title/artwork and achievement metadata are fetched automatically after
discovery. Metadata is normalized by Steam AppID, language, source, and stable
achievement API name. Validated achievement icons are stored by SHA-256 below
`$XDG_DATA_HOME/krotrek/achievement-assets`; each game's cover, catalog export,
and emulator-compatible notification definition are retained below
`$XDG_DATA_HOME/krotrek/games/<AppID>`. SQLite retains definitions and asset
references for tracking and notifications.

With a SteamGridDB API key saved in Settings, games also get a community poster,
icon, and hero (the wide banner behind the game page's header). **Change
artwork**, under **Manage game** on a game's page or in its right-click menu in
the Library, picks a different image. The choice is kept in the game's
`artwork/choices.json`, so refreshing metadata does not replace it;
**Automatic** undoes it.

Discovering many games at once stays gentle on Steam. Games are fetched most
recently played first, judged by when their achievement files last changed.
A game played through the Steam client takes its achievement list from its
local `UserGameStatsSchema_<appid>.bin`, so the list appears at once and
offline; Steam's current list then adds newer achievements and rarity when it
is reachable. Each achievement list is saved before any icon is downloaded.
Icons come from one background queue shared by every game, at two images a
second: the game open in the window first, then the color icons of earned
achievements and the gray icons of locked ones. The queue resumes after a
restart and waits while the daemon is paused. Requests to the Steam Store and
Community pages are spaced further apart than image requests, and a host that
answers "too many requests" (HTTP 429 or 503) gets no request from Krotrek
until its Retry-After time, or a pause starting at one minute and doubling up
to an hour.

Krotrek detects emulator DLL and schema evidence in selected game folders.
Inspection is read-only: Krotrek never writes schemas or emulator DLLs into games.

Removing a Library game first records its AppID in every associated discovery
location's ignore list with its last known title, then deletes its local Krotrek profile, history,
metadata, catalog, and per-AppID data. Shared achievement images are retained
until their final game reference is gone. Cleanup is committed to a retryable
queue and is restricted to Krotrek's data directory; game installations, Wine
prefixes, emulator schemas/saves/backups, and remote Kronoir data are never
removed.

Achievement catalogs are uploaded to Kronoir through an independent queue, so
a catalog failure never blocks progress acknowledgements. Images are never
uploaded: a catalog names each icon's file on Steam, and Kronoir fetches it
from there. Machine-local paths remain client-only, and downloading an icon
does not queue its catalog again. The SQLite queue discovers pending catalogs on
daemon startup.

## Window layout and Library views

Settings › **Window layout** offers three layouts. Each can be resized from
any edge or corner and remembers its own size; **Default size** restores it.

- **Classic** (790 × 570) is the original window, with page tiles on the left
  and the daemon's state along the bottom. Its Library shows posters or
  square icons.
- **Modern** (1080 × 720) has a sidebar of named pages in two groups, the
  three most recently played games, and the daemon's state beside Settings
  at its foot. Its Library shows posters. Below 820 px wide the sidebar folds
  into an icon rail.
- **Minimal** (440 × 660) is a narrow window with the icon rail and one slim
  row per game: its icon, achievements, last played, and playtime.

Modern and Minimal have no title bar: a drag pill appears in the middle of
the top edge, and minimize and close buttons near the top-right corner, when
the pointer comes close. Posters are shown whole at 2:3 and come in five
sizes, from extra small to extra large. The Library
is sorted by name, last played, playtime, or achievement completion, chosen
in Settings. These choices are kept in `$XDG_CONFIG_HOME/budsft/Krotrek.conf`.
The Detail list of earlier versions opens as posters.

## Resource expectations

With no active game and no pending sync, the daemon performs no network
requests, checks processes at a low cadence, and reconciles watched paths once
per minute. The target is less than 0.5% of one CPU averaged over five minutes
and less than 35 MiB resident memory on a typical KDE Plasma desktop.
