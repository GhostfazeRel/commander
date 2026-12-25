# Commander

A small control panel for Arma Reforger dedicated servers, and for LAN games you host from the game, for Windows and Linux. It runs on the same machine as the
server, in its own window. Closing the window leaves it running in the tray.

- **Server:** start, stop, restart, force stop; players, uptime, memory. Servers keep running if Commander closes.
- **Speed graphs:** server FPS, players and memory over time.
- **Settings:** server name, scenario, player limit, passwords, view distance and more, without editing the config file.
- **Presets:** save a mod list with its scenario, and switch between them in one click.
- **Mods:** search the Arma Workshop and add mods together with the mods they need, turn them on or off, change versions, update or delete them. Warns when another mod still needs one.
- **Start progress:** see which mod the server is downloading or updating, how far it is, and when players can join.
- **Problems:** errors that the 5 runs before did not have come first, and the crash reason is shown at the top.
- **Undo:** every save first copies the config. Restore any copy with one click.
- **Save games:** back them up, put a backup back, or start the server from an older one.
- **Automation:** start the server again after a crash, restart it at set times (also only once nobody is playing), and post to Discord when it starts, stops or crashes.
- **Share mod lists:** copy yours as text, or paste a friend's and see what changes first.
- **Full log:** follow it live, search it, or show only the errors.
- **Admin:** list, kick, ban and unban players, also ones who already left. The player history shows who played, when and for how long.
- **Install and update:** get the Arma server from Steam, and update it with one button.
- **Several servers:** switch between them, also when they share one folder and only the config differs.
- **LAN games (beta):** host from the game's own menu and the game shows up in Commander by itself, see [below](#lan-games-beta).
- **Updates itself:** asks when a new version is out, checks its SHA-256, installs it and restarts. Servers keep running.

## Install

You need a Reforger server that already has a config file, or the game itself for LAN games. No server yet? Commander can install one, see [below](#install-an-arma-server).

### Windows 10 or 11

Open PowerShell and paste:

```powershell
irm https://raw.githubusercontent.com/GhostfazeRel/commander/main/install.ps1 | iex
```

Commander opens, and is in your Start menu from then on.

Or download `commander-windows-x86_64.exe` from [Releases](https://github.com/GhostfazeRel/commander/releases/latest), put it
in a folder of its own and double-click it. Windows may warn about it, because it isn't signed: choose **More info**, then **Run anyway**.

### Linux

64-bit, Ubuntu 22.04, Debian 12 or newer, with `curl`:

```sh
curl -fsSL https://raw.githubusercontent.com/GhostfazeRel/commander/main/install.sh | sh
```

Then open **Commander** from your app launcher, or run `~/.local/bin/commander`.

### From source

Install [Rust](https://rustup.rs), then run `cargo build --release`. On Linux, `./install.sh` in this folder builds and installs it.

## First start

Commander looks for a server in `reforger-server` and `arma-reforger-server` in your home folder, and in the Steam library.
If yours is elsewhere, type its folder in. Closing the window keeps Commander running, so automation goes on. To end it, pick **Quit** in its tray menu; starting it
again brings the window back. It can also tell you on the desktop when a server crashes, starts or stops, or someone joins.

## Install an Arma server

Open **Servers > Install a new server** in Commander and pick an empty folder. It downloads the server from Steam (about 12 GB) with
Valve's own tool, SteamCMD, which Commander keeps in its settings folder. You don't need a Steam account. You can cancel, and go on later.

To update a server, stop it and press **Update** next to it in **Servers**. Servers in your Steam library are updated by Steam itself.
For players outside your network you still have to open the server's port (2001 UDP by default) in your router.

On Linux, SteamCMD needs 32-bit libraries: `lib32gcc-s1` on Debian and Ubuntu, `lib32-gcc-libs` on Arch.

## LAN games (beta)

Start hosting from the game's menu on the same computer, and a **LAN game** button appears in Commander. It goes away when you
stop hosting. You see players, uptime, memory, errors and the crash reason. Commander never starts or closes the game, and
starting, stopping, mods and config backups stay features of dedicated servers.

To list, kick and ban players, open **Servers > LAN games** in Commander, copy the line there and add it to the game's launch
options in Steam once. It turns on the game's remote admin with a random password, reachable from that computer only.

This was built from the game's logs and program, and not yet tried with a real hosted game. If something doesn't work, please open an issue.

## Automation

Open **Automation** in Commander. It works while Commander is running, also with the window closed, so there is a switch to start Commander with the computer.

- **After a crash** the server starts again, but stays off after 3 crashes in 10 minutes. Stop the server with Commander's own button: a server that is killed in another way counts as crashed.
- **Planned restarts** use the computer's own time, and don't warn the players first.
- **Discord** needs a webhook link of your channel. Crash messages contain the last entry of the crash log. Player names are only posted if you turn that on.

## Save games

Open **Saves** in Commander. The game makes the saves itself, and deletes old ones after a while; a backup stays until you delete it.
**Start from here** counts for that one start: later starts and restarts, also after a crash, load what the game would load on its own.
Backups are in `commander-saves` in the server's profile folder.

## Server on another machine

Run `commander --web` there, which serves Commander as a page instead of a window. Then connect from your own computer and
open http://127.0.0.1:8791:

```sh
ssh -L 8791:127.0.0.1:8791 you@your-server
```

Commander has no login of its own and only accepts connections from its own machine, so don't expose the port.
Rented servers that only give you a web page are not supported.

## Good to know

- Changes apply after a server restart.
- "Turn on admin controls" adds an `rcon` block to the config with a random password, reachable from that machine only.
- Server passwords are never sent to the page (only the LAN game line shows its own password), but config backups (`<config>.bak-panel-<date>`) contain them, like the config itself.
- Your server list, with the Discord links, is in `~/.config/commander/servers.json`, on Windows in `%APPDATA%\commander\servers.json`. The LAN game password is in `lan-password.txt` next to it. Turned-off mods and presets are kept in `panel-mods-off*.json` and `panel-presets*.json` next to the config.
- Another port: `commander --port 9000`.

Tests: `cargo test` and `python3 tests/e2e.py`. Neither starts an Arma server.

Not affiliated with Bohemia Interactive.
