# Changelog

`+` added, `=` changed, `-` removed

## 1.2.0

```diff
+ Safe mod updates: if new mod versions crash the server while it starts, Commander puts the old ones back and starts it again
+ Scenario rotation: pick scenarios, and each planned restart loads the next one
+ Automatic Arma updates: at a planned restart, once nobody is playing
+ Automatic save backups: the newest save every 6 hours, the last 10 are kept
+ "Can't join?" in the Server box: checks what keeps your friends out, says how to fix it, and gives you the address for Direct Join
+ Warning when the server's disk is almost full, also on the desktop and in Discord
= Updates of Commander are signed. A fake one is refused, even if someone gets into the GitHub account
= Only the newest 50 config backups that Commander made are kept. Backups you made by hand are never deleted
= Programs of other users on the same computer can't pretend to be your server any more
```

## 1.1.0

```diff
+ Cloud servers: the new program commander-server runs on a rented machine, and you control its Arma servers from Commander on your PC with the same buttons
+ Helpers: invite friends with a code, pick their servers and rights, see who did what, remove them at once. Also for servers on your own PC
+ Move to the cloud: copies a server with its settings, passwords, mods, presets and save games to your cloud machine. The one on your PC stays
+ commander-server is updated from Commander, and Arma servers keep running
= The Servers screen shows each computer with its servers
- The browser page (commander --web). commander-server replaces it and takes over its server list and automation
```

## 1.0.1

```diff
= The graphs are empty while the server is off; before, they showed its last run as if it was still on
```

## 1.0.0

```diff
+ Commander is now a real desktop app with its own window, on Windows and Linux
+ Speed graphs: server FPS, players and memory over time
+ Progress bar while the server starts: which mod it downloads, how far it is, and when it loads the scenario
+ Save games: see them, back them up, put a backup back, or start the server from an older one
+ Delete button for mods
+ Tray icon: closing the window keeps Commander running, so automation goes on
+ Desktop alerts when a server crashes, and if you want, when it starts or stops or someone joins
= Over SSH, start it with "commander --web" to get the page in the browser; without it there is only the window
= For graphs of LAN games, copy the launch options line from Servers > LAN games again
= "Update" next to a server that isn't the open one now updates that server, not the open one
- The page that opened in the browser
```

## 0.5.0

```diff
+ Install a new Arma server from Commander, no Steam account needed
+ Update the Arma server with one button, with progress and cancel
+ Player history: who played, when and for how long, taken from the server's logs
+ Ban someone who already left
= Commander doesn't quit or update itself in the middle of an installation
```

## 0.4.0

```diff
+ Settings page: server name, player limit, join and admin password, view distance, third person view and more
+ Scenario picker with the scenarios of the server and of every mod that is on
+ Presets: save a mod list with its scenario and switch in one click, "No mods" is always there
= Scenarios have readable names
= The header has room for its buttons on smaller screens
```

## 0.3.0

```diff
+ Start the server again after a crash, up to 3 times in 10 minutes
+ Restart the server every day at the times you pick, also only once nobody is playing
+ Discord alerts when the server starts, stops or crashes, and if you want, who joins and leaves
+ Share your mod list as text, or paste someone else's and see what changes before you use it
+ Full log that follows the server live, with search and an errors-only switch
+ Start Commander together with the computer
= Script errors from a run that closed normally are no longer called a crash
- The "last 200 lines" box, replaced by the full log
```

## 0.2.0

```diff
+ LAN games (beta): host from the game's own menu and the game shows up in Commander by itself
+ See the players, uptime, memory, errors and crash reason of a LAN game
+ List, kick and ban players in a LAN game after adding one line to Steam (Servers > LAN games)
= Start, stop, mods and config backups are hidden for LAN games, because only dedicated servers have them
= The update prompt shows this list without stray formatting lines
```

## 0.1.0

```diff
+ Start, stop, restart and force stop your server, with players, uptime and memory
+ Several servers in one place
+ Turn mods on or off, change their versions and check them for updates
+ Search the Arma Workshop and add mods together with the mods they need
+ New errors and the crash reason come first
+ A backup before every config change, with one-click undo
+ List, kick, ban and unban players
+ Commander updates itself
+ Works on Windows and Linux
```
