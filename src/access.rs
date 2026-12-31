//! Who may use this Commander from another PC, and for what. Every request from outside goes through `remote_call`.

use crate::link::{self, Code};
use crate::server::*;
use base64::Engine;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::net::{IpAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// What a helper can be allowed to do, and in which words. "see" is always on.
pub const RIGHTS: [(&str, &str, &str); 7] = [
    ("see", "See", "Status, players and graphs"),
    ("power", "Start and stop", "Start, stop, restart, force stop"),
    ("players", "Players", "Kick, ban, unban, player history"),
    ("mods", "Mods", "Add, delete, update, turn on and off, presets, undo"),
    ("settings", "Settings", "Name, scenario, limits, and setting new passwords, also the one for admins in the game"),
    ("saves", "Save games", "Back up, put back, start from a save"),
    ("logs", "Logs", "Full log and problems. Logs can show players' IP addresses"),
];
/// Only for the owner. Never a right that a helper can get.
const OWNER: &str = "owner";
const INVITE_FOR: u64 = 24 * 3600;
const OWNER_CODE_FOR: u64 = 600;
/// Helpers and open invitations together.
const MOST_HELPERS: usize = 50;
const ACTIVITY_SHOWN: usize = 100;

/// The right that a request needs. None means that it can't be asked from outside at all.
fn needs(path: &str, change: bool) -> Option<&'static str> {
    Some(match (path, change) {
        ("servers" | "state" | "stats" | "log", false) => "see",
        ("start" | "stop" | "restart" | "kill", true) => "power",
        ("history", false) | ("admin", true) => "players",
        ("mods" | "backups" | "presets", false) | ("mods" | "mods/add" | "mods/import" | "presets" | "updates" | "restore", true) => "mods",
        ("settings" | "scenarios" | "join", false) | ("settings", true) => "settings",
        ("saves", _) => "saves",
        ("lines", false) => "logs",
        ("servers" | "servers/forget" | "admin/enable" | "job/install" | "job/update" | "job/cancel" | "move/file", true) => OWNER,
        ("auto" | "update" | "helpers", _) | ("job", false) => OWNER,
        _ => return None,
    })
}

/// Requests about the whole computer, not about one server.
const NO_SERVER: [&str; 12] = ["servers", "servers/forget", "job", "job/install", "job/cancel", "move/file", "update", "helpers", "machines", "search", "lan", "quit"];

pub fn about_a_server(path: &str) -> bool {
    !NO_SERVER.contains(&path)
}

pub struct Access {
    dir: PathBuf,
    /// {"share", "port", "address", "keys": [...], "invites": [...]}. Only hashes of keys and codes, never themselves.
    data: Mutex<Value>,
    /// Set when the file can't be read. Then nobody gets in, and it isn't overwritten.
    broken: Option<String>,
    /// When each key was used last, since Commander started.
    seen: Mutex<HashMap<String, Instant>>,
    writing: Mutex<()>,
    /// Ends the listening for other PCs, while there is one.
    pub open: Mutex<Option<link::Listening>>,
}

fn now() -> u64 {
    epoch(SystemTime::now()) as u64
}

fn hash_of(secret: &str) -> String {
    Sha256::digest(secret.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn random<const N: usize>() -> Res<[u8; N]> {
    let mut raw = [0u8; N];
    getrandom::fill(&mut raw).map_err(|e| (500, format!("Can't make a random key: {e}")))?;
    Ok(raw)
}

/// A name for people, from outside or typed.
fn clean(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(60).collect::<String>().trim().to_string()
}

fn entries<'a>(data: &'a mut Value, key: &str) -> &'a mut Vec<Value> {
    if !data[key].is_array() {
        data[key] = json!([]);
    }
    data[key].as_array_mut().expect("it was just made")
}

fn strings(v: &Value) -> Vec<&str> {
    v.as_array().map_or(vec![], |a| a.iter().filter_map(Value::as_str).collect())
}

fn is_owner(who: &Value) -> bool {
    who["owner"] == true
}

fn may(who: &Value, right: &str) -> bool {
    is_owner(who) || right == "see" || (right != OWNER && strings(&who["rights"]).contains(&right))
}

impl Access {
    pub fn load(dir: &Path) -> Access {
        let file = dir.join("access.json");
        let (data, broken) = match fs::read_to_string(&file) {
            Ok(text) => match serde_json::from_str::<Value>(&text) {
                Ok(v) if v.is_object() => (v, None),
                _ => (json!({}), Some(format!("Can't read the list of helpers, {}.", file.display()))),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (json!({}), None),
            Err(e) => (json!({}), Some(format!("Can't read the list of helpers, {}: {e}", file.display()))),
        };
        Access { dir: dir.into(), data: Mutex::new(data), broken, seen: Mutex::default(), writing: Mutex::default(), open: Mutex::default() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Change the saved data. Nothing changes if it can't be saved.
    fn change<T>(&self, how: impl FnOnce(&mut Value) -> Res<T>) -> Res<T> {
        if let Some(e) = &self.broken {
            return Err((500, e.clone()));
        }
        let mut data = self.data.lock().unwrap();
        let mut new = data.clone();
        let out = how(&mut new)?;
        fs::create_dir_all(&self.dir).and_then(|_| write_private(&self.dir.join("access.json"), &to_text(&new))).map_err(fail("Can't save the list of helpers"))?;
        *data = new;
        Ok(out)
    }

    pub fn shares(&self) -> bool {
        self.data.lock().unwrap()["share"] == true
    }

    pub fn port(&self) -> u16 {
        self.data.lock().unwrap()["port"].as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0).unwrap_or(link::PORT)
    }

    pub fn set_port(&self, port: u16) -> Res<()> {
        self.change(|data| Ok(data["port"] = json!(port)))
    }

    /// Who a key belongs to right now. Asked again for every request, so removing someone counts at once.
    pub fn who(&self, key: &str) -> Option<Value> {
        let hash = hash_of(key);
        let who = self.data.lock().unwrap()["keys"].as_array()?.iter().find(|k| k["hash"] == hash.as_str())?.clone();
        self.seen.lock().unwrap().insert(text(&who, "id").into(), Instant::now());
        Some(who)
    }

    /// Trade a code for a key. A code works once.
    pub fn use_code(&self, secret: &str, their_name: &str, owner_codes: bool) -> Res<(String, Value)> {
        let hash = hash_of(secret);
        let refused = || (403, "That code is wrong, was used already, or is too old. Ask for a new one.".to_string());
        let key = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random::<32>()?);
        let id: String = random::<6>()?.iter().map(|b| format!("{b:02x}")).collect();
        let mut entry = json!({"id": id, "hash": hash_of(&key), "since": now()});
        let file = self.dir.join(OWNER_CODE_FILE);
        let owner = owner_codes.then(|| fs::read_to_string(&file).ok()).flatten().and_then(|t| serde_json::from_str::<Value>(&t).ok());
        if owner.as_ref().is_some_and(|c| c["hash"] == hash.as_str()) {
            // Only the one who manages to delete the file gets in, so two at once can't both use it.
            if fs::remove_file(&file).is_err() || owner.is_none_or(|c| c["until"].as_u64().is_none_or(|t| t < now())) {
                return Err(refused());
            }
            let name = clean(their_name);
            (entry["name"], entry["owner"]) = (json!(if name.is_empty() { "Owner's PC" } else { &name }), json!(true));
            self.change(|data| Ok(entries(data, "keys").push(entry.clone())))?;
        } else {
            let found = self.change(|data| {
                let invites = entries(data, "invites");
                let Some(i) = invites.iter().position(|c| c["hash"] == hash.as_str()) else { return Err(refused()) };
                let invite = invites.remove(i);
                if invite["until"].as_u64().is_none_or(|t| t < now()) {
                    return Err(refused());
                }
                for part in ["name", "servers", "rights"] {
                    entry[part] = invite[part].clone();
                }
                entries(data, "keys").push(entry.clone());
                Ok(())
            });
            found?;
        }
        self.note(text(&entry, "name"), "connected this PC for the first time");
        Ok((key, entry))
    }

    /// Remember that someone from outside did something.
    pub fn note(&self, who: &str, what: &str) {
        let _one = self.writing.lock().unwrap();
        let file = self.dir.join("activity.log");
        // Two files of at most 1 MB each.
        if fs::metadata(&file).is_ok_and(|m| m.len() > 1 << 20) {
            let _ = fs::rename(&file, file.with_extension("old.log"));
        }
        let line = json!({"time": now(), "who": who, "what": what}).to_string() + "\n";
        let _ = fs::File::options().create(true).append(true).open(&file).and_then(|mut f| f.write_all(line.as_bytes()));
    }

    fn activity(&self) -> Vec<Value> {
        let file = self.dir.join("activity.log");
        let old = fs::read_to_string(file.with_extension("old.log")).unwrap_or_default();
        let all = old + &fs::read_to_string(&file).unwrap_or_default();
        all.lines().rev().filter_map(|l| serde_json::from_str(l).ok()).take(ACTIVITY_SHOWN).collect()
    }

    /// A server left the list, or got a new id because its config is another file now.
    pub fn server_changed(&self, old: &str, new: Option<&str>) {
        let touched = |v: &Value| ["keys", "invites"].iter().any(|k| v[k].as_array().is_some_and(|a| a.iter().any(|e| strings(&e["servers"]).contains(&old))));
        if !touched(&self.data.lock().unwrap()) {
            return;
        }
        let _ = self.change(|data| {
            for part in ["keys", "invites"] {
                for e in entries(data, part) {
                    let left: Vec<_> = strings(&e["servers"]).into_iter().filter_map(|s| if s == old { new } else { Some(s) }).map(String::from).collect();
                    if !is_owner(e) {
                        e["servers"] = json!(left);
                    }
                }
            }
            Ok(())
        });
    }
}

/// The code that `commander-server code` made for the owner. In its own file, because the running program holds access.json.
const OWNER_CODE_FILE: &str = "owner-code.json";

/// Make a code that gives full control. Whoever can run this on the machine already has that.
pub fn owner_code(dir: &Path, address: &str) -> Res<String> {
    let access = Access::load(dir);
    if let Some(e) = access.broken {
        return Err((500, e));
    }
    let code = Code { secret: random()?, print: link::Identity::load(dir)?.print, host: address.into(), port: access.port() };
    let saved = json!({"hash": hash_of(&code.secret()), "until": now() + OWNER_CODE_FOR});
    write_private(&dir.join(OWNER_CODE_FILE), &saved.to_string()).map_err(fail("Can't save the code"))?;
    Ok(code.to_string())
}

/// This computer's address on its own network. On most rented machines that is the public one.
pub(crate) fn own_address() -> Option<IpAddr> {
    // Asking for a route sends nothing.
    UdpSocket::bind("0.0.0.0:0").and_then(|s| s.connect("1.1.1.1:53").and_then(|_| s.local_addr())).map(|a| a.ip()).ok()
}

pub(crate) fn is_public(ip: IpAddr) -> bool {
    let IpAddr::V4(ip) = ip else { return false };
    !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || (ip.octets()[0] == 100 && ip.octets()[1] & 0xC0 == 64))
}

/// The address of this internet connection. Behind a router only a website can tell.
pub(crate) fn public_address(own: Option<IpAddr>) -> Option<String> {
    if let Some(own) = own.filter(|a| is_public(*a)) {
        return Some(own.to_string());
    }
    let seen = curl(&["-f", "--max-time", "6"], &[PUBLIC_ADDRESS.to_string()]).and_then(|b| String::from_utf8(b).ok()).map(|t| t.trim().to_string());
    seen.filter(|a| a.parse::<IpAddr>().is_ok())
}

/// The address that other computers can reach this one at, as far as it can be found out.
pub fn find_address() -> String {
    let own = own_address();
    public_address(own).or(own.map(|a| a.to_string())).unwrap_or_default()
}

impl App {
    fn is_server(&self) -> bool {
        self.program != "commander"
    }

    /// Everything the owner sees about helpers.
    fn helpers(&self) -> Res<Value> {
        if let Some(e) = &self.access.broken {
            return Err((500, e.clone()));
        }
        let data = self.access.data.lock().unwrap().clone();
        let seen = self.access.seen.lock().unwrap().clone();
        let public = |e: &Value| {
            let mut e = e.clone();
            e.as_object_mut().map(|o| o.shift_remove("hash"));
            let last = seen.get(text(&e, "id")).map(|t| t.elapsed().as_secs());
            (e["connected"], e["ago"]) = (json!(last.is_some_and(|s| s < 20)), json!(last));
            e
        };
        let list = |key: &str| data[key].as_array().map_or(vec![], |a| a.iter().map(public).collect());
        let mut invites: Vec<Value> = list("invites");
        invites.retain(|i| i["until"].as_u64().is_some_and(|t| t >= now()));
        let servers: Vec<_> = self.panels().iter().map(|p| json!({"id": p.id(), "name": p.name()})).collect();
        let open = self.access.open.lock().unwrap().as_ref().map(|l| l.port);
        Ok(json!({"always": self.is_server(), "share": self.is_server() || data["share"] == true, "open": open.is_some(), "port": open.unwrap_or(self.access.port()),
            "address": data["address"], "helpers": list("keys"), "invites": invites, "activity": self.access.activity(), "servers": servers}))
    }

    /// The name, servers and rights that the owner picked.
    fn picked(&self, body: &Value) -> Res<(Vec<String>, Vec<String>)> {
        let known: Vec<_> = self.panels().iter().map(|p| p.id()).collect();
        let servers: Vec<_> = strings(&body["servers"]).into_iter().map(String::from).collect();
        if servers.is_empty() {
            return bad("Pick at least one server.");
        }
        if !servers.iter().all(|s| known.contains(s)) {
            return bad("One of those servers is not in the list any more.");
        }
        let mut rights = vec!["see".to_string()];
        for r in strings(&body["rights"]) {
            if !RIGHTS.iter().any(|known| known.0 == r) {
                return bad("Unknown right.");
            }
            if !rights.iter().any(|known| known == r) {
                rights.push(r.into());
            }
        }
        Ok((servers, rights))
    }

    fn change_helpers(self: &Arc<Self>, body: &Value) -> Res<Value> {
        let id = text(body, "id");
        match text(body, "action") {
            "invite" => {
                let name = clean(text(body, "name"));
                if name.is_empty() {
                    return bad("Type a name, so you know who it is.");
                }
                let address = text(body, "address").trim();
                if !link::valid_host(address) {
                    return bad("Type the address that your helper connects to, like 203.0.113.7 or a name.");
                }
                let Some(port) = self.access.open.lock().unwrap().as_ref().map(|l| l.port) else { return bad("Turn on sharing first.") };
                let (servers, rights) = self.picked(body)?;
                let code = Code { secret: random()?, print: link::Identity::load(self.access.dir())?.print, host: address.into(), port };
                let id: String = random::<6>()?.iter().map(|b| format!("{b:02x}")).collect();
                let until = now() + INVITE_FOR;
                self.access.change(|data| {
                    entries(data, "invites").retain(|i| i["until"].as_u64().is_some_and(|t| t >= now()));
                    if entries(data, "invites").len() + entries(data, "keys").len() >= MOST_HELPERS {
                        return bad(format!("{MOST_HELPERS} helpers are the most. Remove one first."));
                    }
                    data["address"] = json!(address);
                    entries(data, "invites").push(json!({"id": id, "name": name, "hash": hash_of(&code.secret()), "servers": servers, "rights": rights, "until": until}));
                    Ok(())
                })?;
                Ok(json!({"code": code.to_string(), "until": until}))
            }
            "change" => {
                let (servers, rights) = self.picked(body)?;
                self.access.change(|data| match entries(data, "keys").iter_mut().find(|k| k["id"] == id && !is_owner(k)) {
                    Some(k) => {
                        (k["servers"], k["rights"]) = (json!(servers), json!(rights));
                        Ok(json!({"ok": true}))
                    }
                    None => bad("That helper is not in the list any more."),
                })
            }
            // Also takes back an invitation that nobody used yet.
            "remove" => {
                let without = |data: &mut Value| {
                    entries(data, "keys").retain(|k| k["id"] != id);
                    entries(data, "invites").retain(|k| k["id"] != id);
                };
                without(&mut self.access.data.lock().unwrap()); // at once, even if the disk is full
                self.access.change(|data| {
                    without(data);
                    Ok(json!({"ok": true}))
                }).map_err(|(code, e)| (code, format!("Locked out for now, but this could not be saved, so it ends when the program restarts. {e}")))
            }
            "address" => Ok(json!({"address": find_address()})),
            "share" if self.is_server() => bad("commander-server always listens."),
            "share" => self.share(body["on"] == true, body["port"].as_u64()),
            _ => bad("Unknown action."),
        }
    }

    /// Let other PCs connect to this one, or stop that.
    fn share(self: &Arc<Self>, on: bool, port: Option<u64>) -> Res<Value> {
        let mut open = self.access.open.lock().unwrap();
        let old = open.take(); // dropping it stops the listening
        if !on {
            drop(old);
            self.access.change(|data| Ok(data["share"] = json!(false)))?;
            return Ok(json!({"ok": true}));
        }
        let port = match port {
            None => self.access.port(),
            Some(p) => match u16::try_from(p) {
                Ok(p) if p >= 1024 && p != self.port => p,
                _ => return bad("The port must be a number from 1024 to 65535."),
            },
        };
        drop(old);
        *open = Some(link::listen(self, port)?);
        self.access.change(|data| {
            (data["share"], data["port"]) = (json!(true), json!(port));
            Ok(())
        })?;
        Ok(json!({"ok": true}))
    }

    /// Go on sharing after a restart.
    pub fn share_again(self: &Arc<Self>) -> Res<()> {
        if self.is_server() || self.access.shares() {
            *self.access.open.lock().unwrap() = Some(link::listen(self, self.access.port())?);
        }
        Ok(())
    }

    pub fn call_helpers(self: &Arc<Self>, body: Option<&Value>) -> Res<Value> {
        match body {
            None => self.helpers(),
            Some(body) => self.change_helpers(body),
        }
    }
}

/// Answer a request from another PC, if `who` may ask it. `request` has "path", "server", "run", "from" and "body".
pub fn remote_call(app: &Arc<App>, who: &Value, request: &Value) -> Res<Value> {
    let path = text(request, "path");
    let body = Some(&request["body"]).filter(|b| !b.is_null());
    let no = || Err((403, "You are not allowed to do that on this server.".to_string()));
    let Some(right) = needs(path, body.is_some()) else { return Err((404, "Not found".into())) };
    if !may(who, right) && !(path == "log" && may(who, "see")) {
        return no();
    }
    let (server, run, from) = (text(request, "server"), text(request, "run"), text(request, "from"));
    // These become part of a "path?server=…" again. Plain names only, so nobody can add a parameter or reach another computer through us.
    if ![server, run, from].iter().all(|p| p.len() <= 100 && p.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))) {
        return bad("Bad request.");
    }
    if path == "servers" && body.is_none() {
        return servers_for(app, who);
    }
    if !about_a_server(path) {
        // All of these are the owner's, see `needs`.
        return if is_owner(who) { call(app, path, body).inspect(|_| note(app, who, path, body, None, "")) } else { no() };
    }
    // Says the same for a server that doesn't exist and one that they may not see.
    let panel = app.panels().into_iter().find(|p| p.id() == server).filter(|_| is_owner(who) || strings(&who["servers"]).contains(&server));
    let Some(panel) = panel else { return Err((404, "That server is not in the list.".into())) };
    if let (Some(body), false) = (body, is_owner(who)) {
        match (path, text(body, "action")) {
            // A backup holds the whole config, so it can change more than mods.
            ("restore", _) => panel.helper_may_restore(text(body, "name"), may(who, "settings"))?,
            ("saves", "delete") => return no(),
            ("saves", "backup" | "restore") => panel.helper_may_back_up()?, // restoring makes one too
            _ => {}
        }
    }
    let whom = match (path, body) {
        ("admin", Some(body)) => panel.player_name(text(body, "uid")),
        _ => String::new(),
    };
    let answer = call(app, &format!("{path}?server={server}&run={run}&from={from}"), body)?;
    note(app, who, path, body, Some(&panel), &whom);
    if path == "log" && !may(who, "logs") {
        return Ok(json!({"starting": answer["starting"]}));
    }
    Ok(answer)
}

/// The servers that someone may see, and what they may do. Paths on this computer are only for the owner.
fn servers_for(app: &Arc<App>, who: &Value) -> Res<Value> {
    app.readable()?;
    let row = |p: &Arc<Panel>| {
        let mut row = if is_owner(who) { p.entry() } else { json!({}) };
        (row["id"], row["name"], row["running"]) = (json!(p.id()), json!(p.name()), json!(p.is_running()));
        row
    };
    let mine = strings(&who["servers"]);
    let rows: Vec<_> = app.panels().iter().filter(|p| is_owner(who) || mine.contains(&p.id().as_str())).map(row).collect();
    let rights: Vec<_> = RIGHTS.iter().map(|r| r.0).filter(|r| may(who, r)).collect();
    Ok(json!({"servers": rows, "owner": is_owner(who), "rights": rights, "version": VERSION, "program": app.program}))
}

/// Write down what someone did, in words. Looking at things is not worth a line.
fn note(app: &App, who: &Value, path: &str, body: Option<&Value>, panel: Option<&Panel>, whom: &str) {
    let Some(body) = body else { return };
    let action = text(body, "action");
    let short = |key: &str| clean(text(body, key));
    let what = match (path, action) {
        ("start", _) => "started it".into(),
        ("stop", _) => "stopped it".into(),
        ("restart", _) => "restarted it".into(),
        ("kill", _) => "force stopped it".into(),
        ("admin", "kick") => format!("kicked {whom}"),
        ("admin", "ban") => format!("banned {whom}"),
        ("admin", "unban") => format!("unbanned {whom}"),
        ("mods", _) => format!("changed {} of its mods", body["changes"].as_array().map_or(0, Vec::len)),
        ("mods/add", _) => format!("added the mod {}", short("id")),
        ("mods/import", _) if body["apply"] == true => "replaced its mod list".into(),
        ("presets", _) => format!("{} the preset {}", if action == "use" { "used" } else if action == "delete" { "deleted" } else { "saved" }, short("name")),
        ("restore", _) => "put an older config back".into(),
        ("settings", _) => format!("changed settings: {}", body["set"].as_object().map_or(String::new(), |s| s.keys().map(|k| clean(k)).collect::<Vec<_>>().join(", "))),
        ("saves", "backup") => "backed up a save".into(),
        ("saves", "restore") => "put a save back".into(),
        ("saves", "delete") => "deleted a backup of a save".into(),
        ("saves", "start") => "started it from a save".into(),
        ("admin/enable", _) => "turned on admin controls".into(),
        ("auto", _) => "changed its automation".into(),
        ("job/install", _) => "began to install a server".into(),
        ("job/update", _) => "began to update it from Steam".into(),
        ("job/cancel", _) => "cancelled the installation".into(),
        ("servers", _) => "added or edited a server".into(),
        ("servers/forget", _) => "removed a server from the list".into(),
        ("update", _) => "updated commander-server".into(),
        ("helpers", "invite") => format!("invited {}", short("name")),
        ("helpers", "change") => "changed a helper's rights".into(),
        ("helpers", "remove") => "removed a helper".into(),
        _ => return,
    };
    let at = panel.map_or(String::new(), |p| format!("{}: ", clean(&p.name())));
    app.access.note(text(who, "name"), &format!("{at}{what}"));
}

/// Wait this long after a wrong key or code before answering.
pub const WRONG_WAIT: Duration = Duration::from_secs(1);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_listed_requests_get_through() {
        for path in ["quit", "lan", "search", "machines", "move", "helpers/", "../servers", "", "servers?x"] {
            assert!(needs(path, true).is_none() && needs(path, false).is_none(), "{path}");
        }
        for (path, change) in [("lines", true), ("start", false), ("history", true), ("job", true), ("move/file", false)] {
            assert!(needs(path, change).is_none(), "{path}");
        }
        // A helper with every right still can't do what is the owner's.
        let all: Vec<_> = RIGHTS.iter().map(|r| r.0).chain([OWNER]).collect();
        let helper = json!({"rights": all});
        for path in ["servers", "servers/forget", "admin/enable", "auto", "update", "helpers", "job/install", "job/update", "job/cancel", "move/file"] {
            assert_eq!(needs(path, true), Some(OWNER));
            assert!(!may(&helper, needs(path, true).unwrap()) && may(&json!({"owner": true}), OWNER), "{path}");
        }
        assert!(may(&json!({}), "see") && !may(&json!({}), "logs") && !may(&json!({"rights": "power"}), "power"));
    }

    #[test]
    fn a_broken_list_lets_nobody_in() {
        let dir = std::env::temp_dir().join(format!("commander-access-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("access.json"), "oops").unwrap();
        let a = Access::load(&dir);
        assert!(a.who("").is_none() && a.use_code("x", "x", true).is_err() && !a.shares());
        assert_eq!(fs::read_to_string(dir.join("access.json")).unwrap(), "oops");
        fs::remove_dir_all(&dir).unwrap();
    }
}
