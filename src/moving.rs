//! Moving a server to a cloud machine. Its config, mod lists, presets and save games are sent there in pieces.
//! The Arma server and the mods are downloaded there. Nothing on either computer is overwritten.

use crate::access::random;
use crate::link::Machine;
use crate::server::*;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Value, json};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

/// One piece of a file.
const PIECE: usize = 512 << 10;

/// Where the pieces wait until the Arma server is installed.
fn waiting(app: &App, token: &str) -> Res<PathBuf> {
    if token.len() < 8 || token.len() > 64 || !token.chars().all(|c| c.is_ascii_alphanumeric()) {
        return bad("Bad request.");
    }
    Ok(app.access.dir().join("incoming").join(token))
}

/// "config.json" or "saves/a/b": only plain names below the folder.
fn valid_file(file: &str) -> bool {
    let plain = |part: &str| !part.is_empty() && !part.starts_with('.') && !part.ends_with(['.', ' ']) && !part.contains(|c: char| c.is_control() || "\\:*?\"<>|".contains(c));
    file.len() <= 400 && file.split('/').count() <= 16 && file.split('/').all(plain) && (["config.json", "off.json", "presets.json"].contains(&file) || file.starts_with("saves/"))
}

impl App {
    /// On the cloud machine: keep a piece of a file.
    pub fn take_piece(&self, body: &Value) -> Res<Value> {
        let file = text(body, "file");
        let (Some(at), Ok(data)) = (body["at"].as_u64(), BASE64.decode(text(body, "data"))) else { return bad("Bad request.") };
        if !valid_file(file) {
            return bad(format!("Can't take a file with that name: {}", file.chars().take(100).collect::<String>()));
        }
        let path = waiting(self, text(body, "token"))?.join(file);
        let write = || {
            fs::create_dir_all(path.parent().expect("it is in a folder"))?;
            let mut f = fs::File::options().create(true).append(true).open(&path)?;
            if f.metadata()?.len() != at {
                return Err(std::io::Error::other("a piece is missing"));
            }
            f.write_all(&data)
        };
        write().map_err(fail("Can't save the copy"))?;
        Ok(json!({"ok": true}))
    }

    /// Clear away what is left of moves that never finished, except this one.
    pub fn clear_moves(&self, except: &str) {
        for f in fs::read_dir(self.access.dir().join("incoming")).into_iter().flatten().flatten() {
            if f.file_name().to_string_lossy() != except {
                let _ = fs::remove_dir_all(f.path());
            }
        }
    }

    /// The name that a waiting server has in its config.
    pub fn moved_name(&self, token: &str) -> Res<String> {
        let config: Option<Value> = fs::read_to_string(waiting(self, token)?.join("config.json")).ok().and_then(|t| serde_json::from_str(&t).ok());
        let Some(config) = config.filter(|c| c["game"].is_object()) else { return bad("The copy of the server didn't arrive.") };
        Ok(config["game"]["name"].as_str().unwrap_or("Arma server").to_string())
    }

    /// Put a waiting server into the new folder.
    pub fn unpack(&self, token: &str, folder: &Path, port: u64, admin_port: u64) -> Res<()> {
        let from = waiting(self, token)?;
        let read = |name: &str| fs::read_to_string(from.join(name)).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
        let Some(config) = read("config.json") else { return bad("The copy of the server didn't arrive.") };
        let write = |name: &str, v: &Value| write_atomic(&folder.join(name), &to_text(v)).map_err(fail("Can't write the server's files"));
        for (name, to) in [("off.json", "panel-mods-off.json"), ("presets.json", "panel-presets.json")] {
            if let Some(v) = read(name).filter(Value::is_array) {
                write(to, &v)?;
            }
        }
        let saves = from.join("saves");
        let target = folder.join("profile/profile/.save/game");
        if saves.is_dir() && !target.exists() {
            fs::create_dir_all(target.parent().expect("it is in a folder")).and_then(|_| copy_folder(&saves, &target)).map_err(fail("Can't put the save games in place"))?;
        }
        write("config.json", &for_here(config, port, admin_port))?;
        let _ = fs::remove_dir_all(from);
        Ok(())
    }

    /// At home: copy a server to one of our cloud machines, and let that machine install the rest.
    pub fn move_to(self: &Arc<Self>, panel: Arc<Panel>, machine: Arc<Machine>) -> Res<Value> {
        if panel.is_running() {
            return Err((409, "Stop the server first, so that its newest save comes along.".into()));
        }
        panel.read_config()?;
        let job = machine.ask(&json!({"path": "job"}))?;
        if job["running"] == true {
            return Err((409, format!("{} is still installing something. Wait for that first.", machine.name)));
        }
        let mut now = self.moving.lock().unwrap();
        if now["running"] == true {
            return Err((409, "Another server is being moved.".into()));
        }
        *now = json!({"running": true, "text": "Copying the settings", "machine": machine.id});
        drop(now);
        let app = self.clone();
        thread::spawn(move || {
            let result = app.send_all(&panel, &machine, text(&job, "folder"));
            let mut now = app.moving.lock().unwrap();
            now["running"] = json!(false);
            now["text"] = json!("");
            if let Err((_, e)) = result {
                now["error"] = json!(format!("The server was not moved: {e}"));
            }
        });
        Ok(json!({"ok": true}))
    }

    fn send_all(&self, panel: &Panel, machine: &Machine, folder: &str) -> Res<()> {
        let token: String = random::<16>()?.iter().map(|b| format!("{b:02x}")).collect();
        let piece = |file: &str, at: u64, data: &[u8]| {
            machine.ask(&json!({"path": "move/file", "body": {"token": token, "file": file, "at": at, "data": BASE64.encode(data)}}))
        };
        let small = |file: &str, v: &Value| to_text(v).as_bytes().chunks(PIECE).enumerate().try_for_each(|(i, c)| piece(file, (i * PIECE) as u64, c).map(drop));
        let config = panel.read_config()?.0;
        small("config.json", &config)?;
        for (name, path) in [("off.json", panel.off_path()), ("presets.json", panel.presets_path())] {
            let list = Panel::read_list(&path)?;
            if !list.is_empty() {
                small(name, &json!(list))?;
            }
        }
        let mut files = vec![];
        for save in panel.saves() {
            files_in(&save.path, &format!("saves/{}", save.id), &mut files).map_err(fail("Can't read a save game"))?;
        }
        let (mut done, all) = (0, files.iter().map(|f| f.2).sum::<u64>());
        for (path, name, _) in files {
            let mut f = fs::File::open(&path).map_err(fail("Can't read a save game"))?;
            let mut at = 0;
            loop {
                let mut data = vec![];
                (&mut f).take(PIECE as u64).read_to_end(&mut data).map_err(fail("Can't read a save game"))?;
                // An empty file is a piece too.
                if data.is_empty() && at > 0 {
                    break;
                }
                piece(&name, at, &data)?;
                at += data.len() as u64;
                done += data.len() as u64;
                self.moving.lock().unwrap()["text"] = json!(format!("Copying save games, {:.1} of {:.1} MB", done as f64 / 1e6, all as f64 / 1e6));
                if data.len() < PIECE {
                    break;
                }
            }
        }
        let name = config["game"]["name"].as_str().unwrap_or("Arma server");
        machine.ask(&json!({"path": "job/install", "body": {"dir": folder, "name": name, "from": token}}))?;
        Ok(())
    }
}

/// Every file below a folder: where it is, what to call it, and its size. Links are left out.
fn files_in(dir: &Path, name: &str, out: &mut Vec<(PathBuf, String, u64)>) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let (kind, name) = (entry.file_type()?, format!("{name}/{}", entry.file_name().to_string_lossy()));
        if kind.is_dir() {
            files_in(&entry.path(), &name, out)?;
        } else if kind.is_file() {
            out.push((entry.path(), name, entry.metadata()?.len()));
        }
    }
    Ok(())
}

/// A config from another computer, without that computer's addresses and with ports that are free here.
fn for_here(mut config: Value, port: u64, admin_port: u64) -> Value {
    (config["bindAddress"], config["publicAddress"]) = (json!(""), json!(""));
    (config["bindPort"], config["publicPort"]) = (json!(port), json!(port));
    if config["rcon"].is_object() {
        (config["rcon"]["address"], config["rcon"]["port"]) = (json!("127.0.0.1"), json!(admin_port));
    }
    if config["a2s"].is_object() {
        config["a2s"]["address"] = json!("0.0.0.0");
    }
    config
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_stay_in_their_folder() {
        for good in ["config.json", "saves/59AD-21-GM-Eden/playthrough000/savepoint001/meta-info.json", "saves/a/b c.bin"] {
            assert!(valid_file(good), "{good}");
        }
        for wrong in ["", "x.json", "saves", "saves/", "saves/../x", "../config.json", "/config.json", "saves//x", "saves/a\\b", "saves/C:x", "saves/.x", "saves/x\n", "saves/x."] {
            assert!(!valid_file(wrong), "{wrong}");
        }
    }

    #[test]
    fn a_config_fits_its_new_computer() {
        let old = json!({"bindAddress": "192.168.1.5", "bindPort": 2001, "publicAddress": "198.51.100.1", "game": {"name": "x", "password": "pw"},
            "rcon": {"address": "192.168.1.5", "port": 19999, "password": "secret"}, "a2s": {"address": "192.168.1.5", "port": 17777}});
        let new = for_here(old, 2004, 20001);
        assert_eq!((&new["bindAddress"], &new["publicAddress"], &new["bindPort"], &new["publicPort"]), (&json!(""), &json!(""), &json!(2004), &json!(2004)));
        assert_eq!((&new["rcon"], &new["a2s"]["address"]), (&json!({"address": "127.0.0.1", "port": 20001, "password": "secret"}), &json!("0.0.0.0")));
        assert_eq!(new["game"], json!({"name": "x", "password": "pw"}));
        assert!(for_here(json!({"game": {}}), 1, 2).get("rcon").is_none());
    }
}
