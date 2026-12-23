# Commander

A small control panel for Arma Reforger dedicated servers, for Windows and Linux. It runs on the same machine as the
server and opens in your browser.

- **Server:** start, stop, restart, force stop; players, uptime, memory. Servers keep running if Commander closes.
- **Mods:** search the Arma Workshop and add mods together with the mods they need, turn them on or off, change versions, update them. Warns when another mod still needs one.
- **Problems:** errors that the 5 runs before did not have come first, and the crash reason is shown at the top.
- **Undo:** every save first copies the config. Restore any copy with one click.
- **Admin:** list, kick, ban and unban players.
- **Several servers:** switch between them, also when they share one folder and only the config differs.
- **Updates itself:** asks when a new version is out, checks its SHA-256, installs it and restarts. Servers keep running.

## Install

You need a Reforger server that already has a config file.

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

Then open **Commander** from your app launcher, or run `~/.local/bin/commander --open`.

### From source

Install [Rust](https://rustup.rs), then run `cargo build --release`. On Linux, `./install.sh` in this folder builds and installs it.

## First start

Commander looks for a server in `reforger-server` and `arma-reforger-server` in your home folder, and in the Steam library.
If yours is elsewhere, type its folder in. To close Commander, press **Quit** at the bottom of the page.

## Server on another machine

Run Commander there, then connect from your own computer and open http://127.0.0.1:8791:

```sh
ssh -L 8791:127.0.0.1:8791 you@your-server
```

Commander has no login of its own and only accepts connections from its own machine, so don't expose the port.
Rented servers that only give you a web page are not supported.

## Good to know

- Changes apply after a server restart.
- "Turn on admin controls" adds an `rcon` block to the config with a random password, reachable from that machine only.
- Passwords are never sent to the page, but config backups (`<config>.bak-panel-<date>`) contain them, like the config itself.
- Your server list is in `~/.config/commander/servers.json`, on Windows in `%APPDATA%\commander\servers.json`. Turned-off mods are kept in `panel-mods-off*.json` next to the config.
- Another port: `commander --port 9000`.

Tests: `cargo test` and `python3 tests/e2e.py`. Neither starts an Arma server.

Not affiliated with Bohemia Interactive.
