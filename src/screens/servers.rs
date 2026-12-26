//! The server list: servers on this computer and on others. Open, add, edit, install, update, move and remove them,
//! add other computers, and LAN games.

use super::helpers;
use crate::theme::*;
use crate::window::{Window, list, newer, text};
use commander::server::VERSION;
use eframe::egui::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct State {
    open: bool,
    /// Opened by itself because there was no server yet.
    first: bool,
    introduced: bool,
    form: Option<Form>,
    install: Option<Install>,
    /// Put the cursor in the form that was just opened.
    focus: bool,
    /// The installation or update that runs, or ran last, on each computer. This one has an empty name.
    jobs: BTreeMap<String, Value>,
    polled: Option<Instant>,
    /// We started an installation on this computer, so open that server when it is done.
    mine: Option<String>,
    /// The other computers, and whether we know yet which there are.
    pub machines: Vec<Value>,
    heard: bool,
    /// A server that is being copied to one of them.
    moving: Value,
    /// The code of another computer that is being typed in.
    pair: Option<String>,
    pairing: bool,
    /// The computer whose address is being changed, and the new address.
    address: Option<(String, String)>,
    /// The server that should move, its name, and to which computer.
    send: Option<(String, String, String)>,
    /// The launch options for LAN games. They hold a password.
    lan: String,
    lan_asked: bool,
}

#[derive(Default)]
struct Form {
    /// The computer it is on; empty for this one.
    machine: String,
    id: String,
    name: String,
    dir: String,
    config: String,
    profile: String,
    args: String,
}

struct Install {
    machine: String,
    name: String,
    dir: String,
}

impl State {
    fn no_forms(&mut self) {
        (self.form, self.install, self.pair, self.address, self.send) = (None, None, None, None, None);
    }

    fn job(&self, machine: &str) -> &Value {
        self.jobs.get(machine).unwrap_or(&Value::Null)
    }
}

pub fn open(w: &mut Window) {
    let s = &mut w.screens.servers;
    s.no_forms();
    (s.open, s.first, s.lan_asked, s.polled) = (true, false, false, None);
}

/// Where a request about a whole computer goes.
fn at(path: &str, machine: &str) -> String {
    if machine.is_empty() { path.into() } else { format!("{path}?machine={machine}") }
}

fn add_form(s: &mut State, machine: &str, server: Option<&Value>) {
    let of = |key: &str| server.map_or(String::new(), |v| text(v, key).to_string());
    let args = server.map_or("-maxFPS 60".into(), |v| text(v, "args").to_string());
    let name = server.map_or(String::new(), |v| if text(v, "name").is_empty() { of("dir") } else { of("name") });
    s.no_forms();
    s.form = Some(Form { machine: machine.into(), id: of("id"), name, dir: of("dir"), config: of("config"), profile: of("profile"), args });
    s.focus = true;
}

/// Ask about the other computers and how installations go, every second while there is something to see.
fn watch(w: &mut Window) {
    let s = &mut w.screens.servers;
    let runs = |v: &Value| v["running"] == true;
    let wanted = s.jobs.is_empty() || s.open || runs(&s.moving) || s.jobs.values().any(runs);
    if !wanted || s.polled.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
        return;
    }
    s.polled = Some(Instant::now());
    let owned = s.machines.iter().filter(|m| m["owner"] == true && m["trouble"].is_null()).map(|m| text(m, "id").to_string());
    for machine in std::iter::once(String::new()).chain(owned).collect::<Vec<_>>() {
        w.ask_any(&at("job", &machine), None, move |w, r| {
            if let Ok(job) = r {
                took(w, machine, job);
            }
        });
    }
    w.ask_any("machines", None, |w, r| match r {
        Ok(v) => {
            let s = &mut w.screens.servers;
            (s.machines, s.heard) = (list(&v["machines"]).to_vec(), true);
            let before = std::mem::replace(&mut s.moving, v["moving"].clone());
            if before["running"] == true && s.moving["running"] != true {
                let error = text(&s.moving, "error").to_string();
                let machine = text(&s.moving, "machine").to_string();
                if error.is_empty() {
                    // It is there; now that computer installs the rest.
                    s.jobs.insert(machine.clone(), json!({"running": true}));
                    s.mine = Some(machine);
                } else {
                    w.say(error);
                }
            }
        }
        Err((_, e)) if w.screens.servers.open => w.say(e),
        Err(_) => {}
    });
}

fn took(w: &mut Window, machine: String, job: Value) {
    let s = &mut w.screens.servers;
    let ended = s.job(&machine)["running"] == true && job["running"] != true;
    s.jobs.insert(machine.clone(), job.clone());
    if !ended {
        return;
    }
    let mine = s.mine.take_if(|m| *m == machine).is_some();
    let (said, error, server) = (text(&job, "text"), text(&job, "error"), text(&job, "server"));
    w.say(if error.is_empty() { said } else { error });
    w.look_again();
    if mine && error.is_empty() && !server.is_empty() {
        w.screens.servers.open = false;
        w.open_server(&if machine.is_empty() { server.to_string() } else { format!("{machine}@{server}") });
    }
}

/// `machine` is where the job runs, and `install` says that its server should open afterwards.
fn start_job(w: &mut Window, url: &str, body: Value, machine: String, install: bool) {
    w.ask_any(url, Some(body), move |w, r| match r {
        Ok(_) => {
            let s = &mut w.screens.servers;
            s.jobs.insert(machine.clone(), json!({"running": true}));
            (s.polled, s.mine, s.install) = (None, install.then_some(machine), None);
        }
        Err((_, e)) => w.say(e),
    });
}

fn save(w: &mut Window, f: &Form) {
    let id = f.id.rsplit('@').next().unwrap_or(""); // its own computer doesn't know the part before it
    let body = json!({"id": id, "dir": f.dir, "config": f.config, "profile": f.profile, "args": f.args});
    let machine = f.machine.clone();
    w.ask_any(&at("servers", &machine), Some(body), move |w, r| match r {
        Ok(v) => {
            (w.screens.servers.open, w.screens.servers.form) = (false, None);
            w.open_server(&if machine.is_empty() { text(&v, "id").to_string() } else { format!("{machine}@{}", text(&v, "id")) });
            w.look_again();
        }
        Err((_, e)) => w.say(e),
    });
}

fn remove(w: &mut Window, machine: String, id: String, name: &str) {
    let lost = if id == w.server && !w.edits.is_empty() { " Your unsaved mod changes will be lost." } else { "" };
    w.confirm(format!("Remove {name} from this list? Its files stay, and it keeps running if it is on.{lost}"), "Remove", move |w| {
        let id = id.rsplit('@').next().unwrap_or("").to_string();
        w.ask_any(&at("servers/forget", &machine), Some(json!({"id": id})), |w, r| {
            if let Err((_, e)) = r {
                w.say(e);
            }
            w.look_again();
        });
    });
}

/// Change something about the list of other computers.
fn change_machine(w: &mut Window, body: Value, done: impl FnOnce(&mut Window, Value) + Send + 'static) {
    w.ask_any("machines", Some(body), move |w, r| {
        let s = &mut w.screens.servers;
        (s.pairing, s.polled) = (false, None);
        match r {
            Ok(v) => done(w, v),
            Err((_, e)) => w.say(e),
        }
        w.look_again();
    });
}

pub fn draw(w: &mut Window) {
    watch(w);
    let mut s = std::mem::take(&mut w.screens.servers);
    let none = w.servers.is_empty() && s.machines.is_empty();
    // Removing the last server is no first start; the welcome would move the buttons under the mouse.
    s.introduced |= !none;
    if !s.introduced && s.heard && none && !w.looking && w.looked.is_some() && w.trouble.is_empty() {
        (s.introduced, s.open, s.first) = (true, true, true);
    }
    // A LAN game or a server showed up by itself; the window shows it, so get out of the way.
    let busy = s.jobs.values().any(|j| j["running"] == true) || s.install.is_some() || s.pair.is_some() || s.pairing;
    if s.first && !w.servers.is_empty() && !busy && s.form.as_ref().is_none_or(|f| f.dir.is_empty()) {
        (s.first, s.open) = (false, false);
    }
    if s.open {
        let ctx = w.ctx.clone();
        let title = if s.first { "Welcome to Commander" } else { "Servers" };
        if screen(&ctx, title, 780.0, |ui| body(ui, w, &mut s)) {
            (s.open, s.first) = (false, false);
        }
    }
    w.screens.servers = s;
}

fn body(ui: &mut Ui, w: &mut Window, s: &mut State) {
    if w.servers.is_empty() && s.machines.is_empty() {
        ui.label("Commander runs your Arma Reforger servers from this window. There is no server here yet. Pick one of these ways:");
        ui.label(dim("Add a server that is already installed on this computer. Install a new one. Control one in the cloud, or one that a friend shares with you. Or just host a LAN game from the game's own menu, and it opens here by itself."));
    }
    if !s.machines.is_empty() {
        ui.label(label("This computer"));
    }
    for server in w.servers.clone().iter().filter(|r| r["machine"].is_null()) {
        row(ui, w, s, server, "");
    }
    computer(ui, w, s, "");
    for m in s.machines.clone() {
        ui.add_space(16.0);
        let id = text(&m, "id");
        machine(ui, w, s, &m);
        for server in w.servers.clone().iter().filter(|r| r["machine"] == id) {
            row(ui, w, s, server, id);
        }
        if m["owner"] == true && m["trouble"].is_null() {
            computer(ui, w, s, id);
        }
    }
    ui.add_space(16.0);
    pair(ui, w, s);
    ui.add_space(8.0);
    lan_games(ui, w, s);
}

/// What can be done on one computer that we own, below its servers.
fn computer(ui: &mut Ui, w: &mut Window, s: &mut State, machine: &str) {
    job_box(ui, w, s, machine);
    ui.add_space(8.0);
    let running = s.job(machine)["running"] == true;
    ui.push_id(("computer", machine), |ui| {
        ui.horizontal(|ui| {
            if ui.add(button("Add a server")).clicked() {
                add_form(s, machine, None);
            }
            if ui.add_enabled(!running, button("Install a new server")).clicked() {
                let dir = text(s.job(machine), "folder").to_string();
                s.no_forms();
                (s.install, s.focus) = (Some(Install { machine: machine.into(), name: "My Arma server".into(), dir }), true);
            }
            if ui.add(button("Helpers")).on_hover_text("Let friends control servers from their own Commander, with only the rights you give them").clicked() {
                s.open = false;
                helpers::open(w, machine);
            }
        });
        install_form(ui, w, s, machine, running);
        server_form(ui, w, s, machine);
    });
}

fn row(ui: &mut Ui, w: &mut Window, s: &mut State, server: &Value, machine: &str) {
    let (id, lan) = (text(server, "id").to_string(), text(server, "id") == "lan");
    let name = if text(server, "name").is_empty() { "Config can't be read" } else { text(server, "name") };
    let running = server["running"] == true;
    let mine = machine.is_empty() || server["owner"] == true && s.machines.iter().any(|m| m["id"] == machine && m["trouble"].is_null());
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, LINE));
    ui.scope_builder(UiBuilder::new().id_salt(&id).max_rect(rect).layout(Layout::right_to_left(Align::Center)), |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 2.0);
        if !lan && mine {
            if ui.add(danger_button("Remove")).clicked() {
                let called = if text(server, "name").is_empty() { text(server, "dir") } else { name };
                remove(w, machine.into(), id.clone(), called);
            }
            let can = !running && s.job(machine)["running"] != true;
            let why = if running { "Stop the server first" } else { "Get the newest version from Steam" };
            if ui.add_enabled(can, button("Update")).on_hover_text(why).on_disabled_hover_text(why).clicked() {
                start_job(w, &format!("job/update?server={id}"), json!({}), machine.into(), false);
            }
            if ui.add(button("Edit")).clicked() {
                add_form(s, machine, Some(server));
            }
            let to = s.machines.iter().find(|m| m["owner"] == true).map(|m| text(m, "id").to_string());
            if let (true, Some(to)) = (machine.is_empty(), to)
                && ui.add_enabled(s.moving["running"] != true, button("Move")).on_hover_text("Copy it to a cloud machine").clicked()
            {
                s.no_forms();
                s.send = Some((id.clone(), name.into(), to));
            }
        }
        let current = id == w.server;
        if ui.add_enabled(!current, button(if current { "Open now" } else { "Open" })).clicked() {
            (s.open, s.first) = (false, false);
            w.open_server(&id);
        }
        ui.with_layout(Layout::top_down(Align::Min), |ui| {
            ui.add_space(8.0);
            let title = if running { format!("{name} · running") } else { name.to_string() };
            ui.add(Label::new(title).truncate());
            let path = match text(server, "config") {
                _ if lan => "Hosted from the game on this computer",
                "" => "Shared with you",
                path => path,
            };
            ui.add(Label::new(RichText::new(path).font(mono(11.0)).color(DIM)).truncate());
        });
    });
    if s.send.as_ref().is_some_and(|m| m.0 == id) {
        move_form(ui, w, s);
    }
}

fn move_form(ui: &mut Ui, w: &mut Window, s: &mut State) {
    let Some((id, name, to)) = &mut s.send else { return };
    ui.add_space(4.0);
    ui.label(dim(format!("Copies {name} with its settings, passwords, mod list, turned-off mods, presets and save games. The Arma server (about 12 GB) and the mods are downloaded there. Automation and start options are not copied. The server on this computer stays as it is.")));
    let machines: Vec<_> = s.machines.iter().filter(|m| m["owner"] == true).collect();
    let (mut go, mut close) = (false, false);
    ui.horizontal(|ui| {
        go = ui.add(main_button("Copy it there")).clicked();
        close = ui.add(button("Never mind")).clicked();
        if machines.len() > 1 {
            let title = ui.label(dim("To")).id;
            let now = machines.iter().find(|m| text(m, "id") == to).map_or("", |m| text(m, "name"));
            ComboBox::from_id_salt("move to").selected_text(now).show_ui(ui, |ui| {
                for m in &machines {
                    ui.selectable_value(to, text(m, "id").to_string(), text(m, "name"));
                }
            }).response.labelled_by(title);
        }
    });
    ui.add_space(8.0);
    if go {
        w.ask_any(&format!("move?server={id}"), Some(json!({"machine": to})), |w, r| match r {
            Ok(_) => {
                let s = &mut w.screens.servers;
                (s.send, s.moving, s.polled) = (None, json!({"running": true}), None);
            }
            Err((_, e)) => w.say(e),
        });
    }
    if close {
        s.send = None;
    }
}

/// Another computer: its name, whether it can be reached, and what we are there.
fn machine(ui: &mut Ui, w: &mut Window, s: &mut State, m: &Value) {
    let (id, name) = (text(m, "id"), text(m, "name"));
    let (owner, trouble) = (m["owner"] == true, text(m, "trouble"));
    ui.push_id(("machine", id), |ui| {
        ui.horizontal(|ui| {
            ui.set_min_height(36.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(danger_button("Forget")).clicked() {
                    let id = id.to_string();
                    let ask = format!("Forget {name}? Its servers stay as they are, but you need a new code to control them from here again.");
                    w.confirm(ask, "Forget", move |w| change_machine(w, json!({"action": "forget", "id": id}), |_, _| {}));
                }
                if ui.add(button("Address")).on_hover_text("Change it when the computer moved to another one").clicked() {
                    s.no_forms();
                    (s.address, s.focus) = (Some((id.into(), format!("{}:{}", text(m, "host"), m["port"]))), true);
                }
                let old = m["old"] == true || owner && newer(VERSION, text(m, "version"));
                if old && ui.add(mint_button("Update commander-server")).on_hover_text("Its Arma servers keep running").clicked() {
                    w.ask_any(&at("update", id), Some(json!({})), |w, r| {
                        w.say(match r {
                            Ok(v) => format!("Updating to {}. It comes back in a few seconds.", text(&v, "version")),
                            Err((_, e)) => e,
                        });
                    });
                }
                if !trouble.is_empty() && ui.add(button("Try again")).clicked() {
                    change_machine(w, json!({"action": "retry", "id": id}), |_, _| {});
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let what = match (trouble.is_empty(), m["known"] == true, owner) {
                        (false, ..) => "not connected",
                        (_, false, _) => "connecting…",
                        (.., true) => "yours",
                        _ => "you are a helper",
                    };
                    ui.add(Label::new(label(&format!("{name} · {what}"))).truncate()).on_hover_text(format!("{}:{}", text(m, "host"), m["port"]));
                });
            });
        });
        if !trouble.is_empty() {
            ui.label(RichText::new(trouble).color(BAD).size(12.5));
            ui.add_space(4.0);
        }
        if let Some((_, address)) = s.address.as_mut().filter(|a| a.0 == id) {
            let mut go = field(ui, "Address", address, "203.0.113.7:8792", "Only the same computer can answer there; any other one is refused.", Some(&mut s.focus));
            ui.add_space(6.0);
            let mut close = false;
            ui.horizontal(|ui| {
                go |= ui.add(main_button("Save address")).clicked();
                close = ui.add(button("Never mind")).clicked();
            });
            ui.add_space(8.0);
            if go {
                change_machine(w, json!({"action": "address", "id": id, "address": address}), |w, _| w.screens.servers.address = None);
            }
            if close {
                s.address = None;
            }
        }
    });
}

/// Add another computer with its code.
fn pair(ui: &mut Ui, w: &mut Window, s: &mut State) {
    let Some(code) = &mut s.pair else {
        if ui.add(button("Add a cloud server")).on_hover_text("Also for a server that a friend shares with you").clicked() {
            s.no_forms();
            (s.pair, s.focus) = (Some(String::new()), true);
        }
        return;
    };
    ui.label(label("Add a cloud server"));
    ui.label(dim("Got a code from a friend who shares a server? Just paste it. For your own cloud machine, log in to it and run this line first. It installs commander-server and shows a code:"));
    let line = "curl -fsSL https://raw.githubusercontent.com/GhostfazeRel/commander/main/install-server.sh | sh";
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add(button("Copy")).clicked() {
                ui.ctx().copy_text(line.into());
                w.say("Copied.");
            }
            let shown = ui.add(TextEdit::singleline(&mut &*line).margin(Margin::symmetric(12, 9)).font(mono(12.0)).desired_width(ui.available_width()));
            shown.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Line that installs commander-server on Linux"));
        });
    });
    ui.label(dim("For a Windows machine, see the README on GitHub. Rented game servers that only give you a web page don't work."));
    let mut go = field(ui, "Code", code, "CMDR-…", "It works once. Yours from commander-server is good for 10 minutes, a helper's for 24 hours.", Some(&mut s.focus));
    ui.add_space(6.0);
    let mut close = false;
    ui.horizontal(|ui| {
        go |= ui.add_enabled(!s.pairing, main_button(if s.pairing { "Connecting…" } else { "Connect" })).clicked();
        close = ui.add(button("Never mind")).clicked();
    });
    if go && !s.pairing {
        s.pairing = true;
        change_machine(w, json!({"action": "pair", "code": code}), |w, v| {
            w.screens.servers.pair = None;
            w.say(format!("Connected to {}.", text(&v, "name")));
        });
    }
    if close {
        s.pair = None;
    }
}

fn job_box(ui: &mut Ui, w: &mut Window, s: &State, machine: &str) {
    if s.moving["running"] == true && s.moving["machine"] == machine {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add(Spinner::new().color(MINT));
            ui.label(text(&s.moving, "text"));
        });
        return;
    }
    let job = s.job(machine);
    let (running, said, error) = (job["running"] == true, text(job, "text"), text(job, "error"));
    if !running && said.is_empty() && error.is_empty() {
        return;
    }
    ui.add_space(8.0);
    let percent = job["percent"].as_f64().filter(|_| running);
    if !error.is_empty() {
        ui.label(RichText::new(error).color(BAD));
    } else {
        ui.label(percent.map_or(said.to_string(), |p| format!("{said} ({p:.0}%)")));
    }
    if running {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(danger_button("Cancel installation")).clicked() {
                    let url = at("job/cancel", machine);
                    w.confirm("Cancel? What was downloaded is kept.", "Cancel installation", move |w| {
                        w.ask_any(&url, Some(json!({})), |w, r| {
                            if let Err((_, e)) = r {
                                w.say(e);
                            }
                        });
                    });
                }
                match percent {
                    Some(p) => ui.add(ProgressBar::new(p as f32 / 100.0).fill(MINT).desired_height(6.0).corner_radius(3)),
                    None => ui.add(Spinner::new().color(MINT)),
                };
            });
        });
    }
}

/// A named text field. True when Enter was pressed in it.
pub(super) fn field(ui: &mut Ui, name: &str, value: &mut String, hint: &str, note: &str, focus: Option<&mut bool>) -> bool {
    ui.add_space(4.0);
    let title = ui.label(dim(name)).id;
    let response = ui.add(input(value, hint).desired_width(f32::INFINITY)).labelled_by(title);
    if focus.is_some_and(std::mem::take) {
        response.request_focus();
        response.scroll_to_me(None);
    }
    if !note.is_empty() {
        ui.label(dim(note));
    }
    response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}

fn install_form(ui: &mut Ui, w: &mut Window, s: &mut State, machine: &str, running: bool) {
    let Some(f) = s.install.as_mut().filter(|f| f.machine == machine) else { return };
    ui.add_space(8.0);
    ui.label(dim(format!("Downloads the Arma Reforger server from Steam{}, about 12 GB, without needing a Steam account. It isn't started by itself.", if machine.is_empty() { "" } else { " to that computer" })));
    let mut go = field(ui, "Server name", &mut f.name, "", "", Some(&mut s.focus));
    go |= field(ui, "Folder", &mut f.dir, "", "An empty or new folder.", None);
    ui.add_space(6.0);
    let mut close = false;
    ui.horizontal(|ui| {
        go |= ui.add_enabled(!running, main_button("Install")).clicked();
        close = ui.add(button("Never mind")).clicked();
    });
    if go && !running {
        start_job(w, &at("job/install", machine), json!({"name": f.name, "dir": f.dir}), machine.into(), true);
    }
    if close {
        s.install = None;
    }
}

fn server_form(ui: &mut Ui, w: &mut Window, s: &mut State, machine: &str) {
    let Some(f) = s.form.as_mut().filter(|f| f.machine == machine) else { return };
    ui.add_space(8.0);
    ui.label(dim(match (f.id.is_empty(), machine.is_empty()) {
        (true, true) => "The server must already be installed on this computer and have a config file. No server yet? Press Install a new server. Hosting from the game's menu instead? Just start hosting, and the LAN game opens here by itself.".to_string(),
        (true, false) => "The server must already be installed on that computer and have a config file, and commander-server's user must be able to write there. No server yet? Press Install a new server.".to_string(),
        _ => format!("Changing {}", f.name),
    }));
    let hint = if cfg!(windows) && machine.is_empty() { r"C:\ReforgerServer" } else { "/home/you/reforger-server" };
    let mut go = field(ui, "Server folder", &mut f.dir, hint, "The folder with the ArmaReforgerServer program.", Some(&mut s.focus));
    go |= field(ui, "Config file", &mut f.config, "config.json in the server folder", "", None);
    go |= field(ui, "Profile folder", &mut f.profile, "profile in the server folder", "Where the server keeps its logs and downloaded mods.", None);
    go |= field(ui, "Start options", &mut f.args, "", "", None);
    ui.add_space(6.0);
    let mut close = false;
    ui.horizontal(|ui| {
        go |= ui.add(main_button("Save server")).clicked();
        close = ui.add(button("Never mind")).clicked();
    });
    if go {
        save(w, f);
    }
    if close {
        s.form = None;
    }
}

fn lan_games(ui: &mut Ui, w: &mut Window, s: &mut State) {
    CollapsingHeader::new("LAN games").id_salt("lan games").show(ui, |ui| {
        if !std::mem::replace(&mut s.lan_asked, true) {
            w.ask("lan", None, |w, r| match r {
                Ok(v) => w.screens.servers.lan = text(&v, "options").to_string(),
                Err((_, e)) => w.say(e),
            });
        }
        ui.label(dim("Host from the game's own menu on this computer, and the LAN game shows up in Commander by itself. You see its players, uptime, memory and errors. Starting, stopping, mods and config backups only work on dedicated servers."));
        ui.label(dim("To list, kick and ban players too, do this once: in Steam, right-click Arma Reforger, choose Properties, and paste this line into Launch Options after anything already there. Then start the game again. The line contains a password, so keep it to yourself."));
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(!s.lan.is_empty(), button("Copy")).clicked() {
                    ui.ctx().copy_text(s.lan.clone());
                    w.say("Copied.");
                }
                let response = ui.add(TextEdit::singleline(&mut s.lan.as_str()).margin(Margin::symmetric(12, 9)).font(mono(12.0)).desired_width(ui.available_width()));
                response.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Launch options for LAN games"));
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::tests::{shot, until, window};
    use egui_kittest::kittest::Queryable;
    use std::fs;

    #[test]
    fn servers_can_be_edited_removed_and_added() {
        let (mut h, dir) = window("servers");
        h.get_by_label("Servers").click();
        h.run_steps(5);
        h.get_by_label("Open now");
        h.get_by_label("LAN games").click();
        until(&mut h, |w| !w.screens.servers.lan.is_empty());
        h.run_steps(30);
        shot(&mut h, "servers");

        h.get_by_label("Edit").click();
        h.run_steps(20);
        shot(&mut h, "servers-edit");
        h.state_mut().screens.servers.form.as_mut().unwrap().args = "-maxFPS 30".into();
        h.get_by_label("Save server").click();
        until(&mut h, |w| !w.screens.servers.open);
        assert!(fs::read_to_string(dir.join("servers.json")).unwrap().contains("-maxFPS 30"));

        h.get_by_label("Servers").click();
        h.run_steps(5);
        h.get_by_label("Remove").click();
        h.run_steps(5);
        h.get_all_by_label("Remove").last().unwrap().click();
        until(&mut h, |w| w.servers.is_empty() && w.server.is_empty());
        until(&mut h, |w| !w.looking && w.looked.is_some());
        h.run_steps(3);
        assert!(!h.state().screens.servers.first, "no welcome after removing the last server");
        h.get_by_label("Add a server").click();
        h.run_steps(20);
        h.state_mut().screens.servers.form.as_mut().unwrap().dir = dir.to_string_lossy().into_owned();
        h.get_by_label("Save server").click();
        until(&mut h, |w| !w.screens.servers.open && w.servers.len() == 1 && !w.server.is_empty() && !w.mods.is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_first_start_opens_by_itself_and_an_installation_is_followed() {
        let (mut h, dir) = window("first");
        h.set_size(vec2(1060.0, 640.0));
        let w = h.state_mut();
        // No more looks and no real answers, so our values stay.
        (w.looking, w.server, w.state) = (false, String::new(), Value::Null);
        w.looked = Some(Instant::now() + Duration::from_secs(600));
        w.servers = vec![];
        w.screens.servers.introduced = false;
        w.screens.servers.polled = w.looked;
        h.run_steps(5);
        h.get_by_label("Install a new server");
        shot(&mut h, "first-start");

        h.get_by_label("Install a new server").click();
        h.run_steps(20);
        shot(&mut h, "first-start-install");

        let w = h.state_mut();
        (w.screens.servers.install, w.screens.servers.mine) = (None, Some(String::new()));
        took(w, String::new(), json!({"running": true, "text": "Downloading", "percent": 41.3, "error": "", "server": ""}));
        h.run_steps(5);
        h.get_by_label("Downloading (41%)");
        shot(&mut h, "installing");

        // It ends while the screen is closed.
        h.state_mut().screens.servers.open = false;
        took(h.state_mut(), String::new(), json!({"running": false, "text": "The server is installed.", "percent": null, "error": "", "server": "new"}));
        assert_eq!(h.state().server, "new");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Another computer with one server, and its code.
    fn elsewhere(name: &str) -> (std::sync::Arc<commander::server::App>, std::path::PathBuf, String) {
        let dir = std::env::temp_dir().join(format!("commander-cloud-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("srv")).unwrap();
        let mods = json!([{"modId": "A", "name": "Cloud mod", "version": "1.0"}]);
        fs::write(dir.join("srv/config.json"), json!({"game": {"name": "Cloud server", "scenarioId": "{59AD59368755F41A}Missions/21_GM_Eden.conf", "maxPlayers": 64, "mods": mods}}).to_string()).unwrap();
        fs::write(dir.join("srv").join(if cfg!(windows) { "ArmaReforgerServer.exe" } else { "ArmaReforgerServer" }), "").unwrap();
        let mut app = commander::server::App::load(0, dir.join("settings/servers.json"), &[dir.join("srv")]);
        app.program = "commander-server";
        let app = std::sync::Arc::new(app);
        let open = commander::link::listen(&app, 0).unwrap();
        app.access.set_port(open.port).unwrap();
        *app.access.open.lock().unwrap() = Some(open);
        let code = commander::access::owner_code(&dir.join("settings"), "127.0.0.1").unwrap();
        (app, dir, code)
    }

    #[test]
    fn a_cloud_server_is_added_and_opened() {
        let (mut h, dir) = window("cloud");
        let (cloud, there, code) = elsewhere("owner");
        h.get_by_label("Servers").click();
        h.run_steps(5);
        h.get_by_label("Add a cloud server").click();
        h.run_steps(20);
        shot(&mut h, "cloud-add");
        h.state_mut().screens.servers.pair = Some("CMDR-nonsense".into());
        h.get_by_label("Connect").click();
        until(&mut h, |w| !w.screens.servers.pairing);
        assert!(h.state().screens.servers.pair.is_some(), "a wrong code stays to be corrected");
        h.state_mut().screens.servers.pair = Some(code);
        h.get_by_label("Connect").click();
        until(&mut h, |w| w.servers.len() == 2 && w.screens.servers.machines.first().is_some_and(|m| m["owner"] == true) && w.screens.servers.jobs.len() == 2);
        h.run_steps(20);
        shot(&mut h, "cloud-servers");
        assert_eq!(h.query_all_by_label("Install a new server").count(), 2);
        h.get_by_label("Move").click();
        h.run_steps(20);
        h.get_by_label("Copy it there");
        shot(&mut h, "cloud-move");
        h.get_by_label("Never mind").click();
        h.run_steps(5);
        h.get_by_label("Open").click();
        until(&mut h, |w| w.away() && w.mods.len() == 1 && text(&w.state, "name") == "Cloud server");
        for name in ["Start", "Automation", "Settings", "Saves", "Admin"] {
            h.get_by_label(name);
        }
        shot(&mut h, "cloud-open");
        h.get_by_role_and_label(Role::Switch, "Cloud mod").click();
        h.run_steps(5);
        h.get_by_label("Save").click();
        until(&mut h, |w| w.edits.is_empty() && !w.saving() && w.mods.iter().all(|m| m["on"] == false));
        assert!(!fs::read_to_string(there.join("srv/config.json")).unwrap().contains("Cloud mod"));
        h.get_by_label("Automation").click();
        h.run_steps(5);
        until(&mut h, |w| w.ctx.memory(|m| m.top_modal_layer()).is_some());
        assert!(h.query_by_label("When a player joins").is_none());
        shot(&mut h, "cloud-automation");
        h.get_by_label("Close").click();
        h.run_steps(5);

        // It goes away and says so, without taking the other server along.
        *cloud.access.open.lock().unwrap() = None;
        until(&mut h, |w| !w.trouble.is_empty() && w.state.is_null() && w.servers.len() == 2);
        shot(&mut h, "cloud-away");
        assert!(h.query_by_label("Start").is_none());
        h.get_by_label("Servers").click();
        until(&mut h, |w| w.screens.servers.machines[0]["trouble"].is_string());
        h.run_steps(20);
        h.get_by_label("Try again");
        assert_eq!(h.query_all_by_label("Edit").count(), 1, "nothing to edit while it is away");
        shot(&mut h, "cloud-away-servers");
        h.get_by_label("Address").click();
        h.run_steps(20);
        shot(&mut h, "cloud-address");
        for d in [dir, there] {
            fs::remove_dir_all(&d).unwrap();
        }
    }

    #[test]
    fn a_helper_sees_only_what_they_may() {
        let (mut h, dir) = window("helped");
        let (cloud, there, _) = elsewhere("helped");
        let ids: Vec<_> = commander::server::call(&cloud, "servers", None).unwrap().as_array().unwrap().iter().map(|s| s["id"].clone()).collect();
        let invite = |rights: Value| commander::server::call(&cloud, "helpers", Some(&json!({"action": "invite", "name": "Greg", "address": "127.0.0.1", "servers": ids, "rights": rights}))).unwrap();
        let code = text(&invite(json!(["power"])), "code").to_string();
        change_machine(h.state_mut(), json!({"action": "pair", "code": code}), |_, _| {});
        until(&mut h, |w| w.servers.len() == 2);
        let id = text(&h.state().servers[1], "id").to_string();
        h.state_mut().open_server(&id);
        until(&mut h, |w| text(&w.state, "name") == "Cloud server");
        h.get_by_label("Start");
        for name in ["Automation", "Settings", "Saves", "Admin", "Add mods", "Full log"] {
            assert!(h.query_by_label(name).is_none(), "{name}");
        }
        shot(&mut h, "helper-little");
        h.get_by_label("Servers").click();
        h.run_steps(20);
        assert_eq!((h.query_all_by_label("Edit").count(), h.query_all_by_label("Helpers").count()), (1, 1), "only for the server at home");
        shot(&mut h, "helper-servers");
        h.get_by_label("Close").click();
        h.run_steps(5);

        // More rights show up by themselves.
        let who = commander::server::call(&cloud, "helpers", None).unwrap()["helpers"][0]["id"].clone();
        commander::server::call(&cloud, "helpers", Some(&json!({"action": "change", "id": who, "servers": ids, "rights": ["mods"]}))).unwrap();
        until(&mut h, |w| w.mods.len() == 1 && !w.may("power"));
        assert!(h.query_by_label("Start").is_none() && h.query_by_label("Full log").is_none());
        h.get_by_label("Add mods");
        shot(&mut h, "helper-mods");
        for d in [dir, there] {
            fs::remove_dir_all(&d).unwrap();
        }
    }

    #[test]
    fn a_lan_game_and_a_long_list_fit() {
        let (mut h, dir) = window("lan-button");
        h.set_size(vec2(1060.0, 640.0));
        let w = h.state_mut();
        w.looking = true;
        w.servers[0]["name"] = json!("A very long server name that goes on and on, far past anything that could ever fit beside four buttons in a row");
        let id = w.server.clone();
        w.servers.push(json!({"id": "lan", "name": "LAN game", "running": true}));
        h.run_steps(5);
        h.get_by_label("LAN game");
        shot(&mut h, "header-lan");
        h.get_by_label("Servers").click();
        h.run_steps(5);
        shot(&mut h, "servers-small");
        h.get_all_by_label("Open").last().unwrap().click();
        h.run_steps(5);
        assert!(h.state().server == "lan" && id != "lan");
        fs::remove_dir_all(&dir).unwrap();
    }
}
