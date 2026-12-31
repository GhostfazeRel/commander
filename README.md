# Commander

A desktop app to control Arma Reforger dedicated servers, on your own PC or in the cloud, and LAN games you host from the game. For Windows and Linux.
Closing the window leaves it running in the tray.

- **Server:** start, stop, restart, force stop; players, uptime, memory. Servers keep running if Commander closes.
- **Speed graphs:** server FPS, players and memory over time.
- **Settings:** server name, scenario, player limit, passwords, view distance and more, without editing the config file.
- **Presets:** save a mod list with its scenario, and switch between them in one click.
- **Mods:** search the Arma Workshop and add mods together with the mods they need, turn them on or off, change versions, update or delete them. Warns when another mod still needs one.
- **Start progress:** see which mod the server is downloading or updating, how far it is, and when players can join.
- **Problems:** errors that the 5 runs before did not have come first, and the crash reason is shown at the top.
- **Can't join?** Finds what keeps your friends out, says how to fix it, and shows the address for Direct Join.
- **Undo:** every save first copies the config. Restore any of the newest 50 copies with one click.
- **Save games:** back them up, also automatically, put a backup back, or start the server from an older one.
- **Automation:** start the server again after a crash, go back to the old mods if new ones crash it, restart it at set times (also only once nobody is playing), take turns with scenarios, update the Arma server, and post to Discord when it starts, stops or crashes.
- **Share mod lists:** copy yours as text, or paste a friend's and see what changes first.
- **Full log:** follow it live, search it, or show only the errors.
- **Admin:** list, kick, ban and unban players, also ones who already left. The player history shows who played, when and for how long.
- **Install and update:** get the Arma server from Steam, and update it with one button.
- **Several servers:** switch between them, also when they share one folder and only the config differs.
- **Cloud servers:** control servers on a rented machine from your PC, and copy one from your PC to there, see [below](#cloud-servers).
- **Helpers:** friends control your servers from their own Commander, with only the rights you give them, see [below](#helpers).
- **LAN games (beta):** host from the game's own menu and the game shows up in Commander by itself, see [below](#lan-games-beta).
- **Updates itself:** asks when a new version is out, checks its SHA-256 and signature, installs it and restarts. Servers keep running.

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
- **Arma updates** happen at a planned restart, and always wait until nobody is playing. An Arma update can't be undone, and mods may need an update after it. Servers in your Steam library are updated by Steam.
- **Scenario rotation** loads the next scenario of your list at each planned restart. The mods stay the same.
- **Going back to old mods:** once the server ran for two minutes with players able to join, Commander remembers the versions of its mods. If a later start crashes before that point and mods changed, those get their old versions back, once. They keep them until you update them. It needs the old version to still be on the Workshop, and leaves out mods that aren't in your list and only came along because another mod needs them.
- **Low disk space** (less than 5 GB) is shown in Commander, and told on the desktop and in Discord if you use those.
- **Discord** needs a webhook link of your channel. Crash messages contain the last entry of the crash log. Player names are only posted if you turn that on.

## Save games

Open **Saves** in Commander. The game makes the saves itself, and deletes old ones after a while; a backup stays until you delete it.
**Start from here** counts for that one start: later starts and restarts, also after a crash, load what the game would load on its own.
Backups are in `commander-saves` in the server's profile folder. With **Back up the newest save game every 6 hours** in Automation, Commander makes them by itself.
It keeps the newest 10 of those; the ones you make yourself stay until you delete them.

## Friends can't join

Press **Can't join?** in the Server box. Commander checks if the server is ready and listens on its port, and its address, limits, password and visibility. Two things it can't check
from your computer: the port in your router and the firewall. It tells you which port that is.

## Cloud servers

Commander can control Arma servers on a machine that you rent, with the same buttons as at home. A small program called
**commander-server** runs there. It has no window, starts with the machine, and never runs as root or administrator:
on Linux it has its own user, on Windows it uses the limited account "Local Service".
You need a machine you can log in to (a VPS or a dedicated server). Rented game servers that only give you a web page don't work.

**1. On the cloud machine**, paste one line. Linux (64-bit Intel or AMD, Ubuntu 22.04, Debian 12 or newer), over SSH:

```sh
curl -fsSL https://raw.githubusercontent.com/GhostfazeRel/commander/main/install-server.sh | sh
```

Windows, in PowerShell as administrator:

```powershell
irm https://raw.githubusercontent.com/GhostfazeRel/commander/main/install-server.ps1 | iex
```

**2. On your PC**, open **Servers > Add a cloud server** and paste the code that it shows. The code works once, for 10 minutes. For a new one, run `commander-server code`,
on Windows `& "C:\Program Files\commander-server\commander-server.cmd" code`.

**3. Ports.** Commander needs TCP 8792, players need UDP 2001. The installer opens 8792 in the machine's own firewall (ufw, firewalld or Windows); many
providers have another firewall on their website, where you have to open both.

Then press **Install a new server** there, **Add a server** if it already has one, or **Move** next to a server on your PC. Moving copies its settings, passwords, mod
list, turned-off mods, presets and save games. The Arma server and the mods are downloaded on the cloud machine. The server on your PC stays as it is.

On Linux commander-server gets its own user called `commander`. To use an Arma server that another user already has there, name that user:
`curl -fsSL https://raw.githubusercontent.com/GhostfazeRel/commander/main/install-server.sh | sh -s -- NAME`.

When a new version is out, press **Update commander-server** in **Servers**. Arma servers keep running.

To remove it from Linux: `systemctl disable --now commander-server`, then delete `/etc/systemd/system/commander-server.service`, `/usr/local/bin/commander-server` and
`~/.local/share/commander-server` of its user. On Windows: delete the task `commander-server` in the Task Scheduler,
`C:\Program Files\commander-server` and `C:\ProgramData\commander-server`. Arma servers that you installed through it are in the same places, so save them first if you want to keep them.

**Used `commander --web` before?** That page is gone since 1.1.0. Install commander-server as above, but name the user who ran it, as in the last line; it takes over your server list and automation.

## Helpers

Let friends help with your servers without giving them your passwords. Open **Servers > Helpers > Invite a helper**, pick the servers and what they may do
(start and stop, players, mods, settings, save games, logs), and send them the code. They install Commander and paste it under **Servers > Add a cloud server**.
You see who is connected and who did what, and **Remove** locks someone out at once.

It works for cloud servers, and for servers on your own PC: turn on **Share servers on this computer** there. It is off by default. Your PC has to be on, and TCP port 8792
has to be forwarded to it in your router. Helpers can't be invited to LAN games.

Folders, start options, installing, updating, automation, the Discord link and other helpers always stay yours. A helper with the right to change mods can add any mod from the
Workshop, and mods are programs that run on your server, so give that right only to people you trust.

## How the connection is protected

- Everything is encrypted with TLS 1.3. The code contains the fingerprint of the other computer, so your Commander only ever talks to that one, whoever controls the network between.
- Every PC gets its own key. The other side keeps only a hash of it, and checks the rights for every single request.
- Codes work once and run out. Wrong keys, floods and half-open connections are cut off.
- Someone who gets into your PC's user account can use its keys, like they could use your SSH keys. Then log in to the cloud machine, run `commander-server code`, connect again and remove the old PC under **Helpers**.
- To find out its own address for a code, Commander asks `https://api.ipify.org` when the computer is behind a router. **Can't join?** does the same.

## Good to know

- Updates since 1.2.0 are signed with a key that is not on GitHub. Commander refuses an update without that signature.
- A program only counts as your server if you, the system, or the owner of its files started it.
- Changes apply after a server restart.
- "Turn on admin controls" adds an `rcon` block to the config with a random password, reachable from that machine only.
- Server passwords are never shown or sent to helpers (only the LAN game line shows its own password), but config backups (`<config>.bak-panel-<date>`) contain them, like the config itself.
- Your server list, with the Discord links, is in `~/.config/commander/servers.json`, on Windows in `%APPDATA%\commander\servers.json`. The LAN game password is in `lan-password.txt` next to it, and the keys for cloud servers and helpers are in `machines.json`, `access.json` and `identity.json`: don't share those. commander-server uses a `commander-server` folder in the same place. Turned-off mods and presets are kept in `panel-mods-off*.json` and `panel-presets*.json` next to the config.
- Another port: `commander --port 9000`.

Tests: `cargo test` and `python3 tests/e2e.py`. Neither starts an Arma server.

Not affiliated with Bohemia Interactive.
