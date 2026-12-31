//! The desktop window. It gets everything through `server::call`.

use crate::screens::{self, Screens};
pub use crate::server::text;
use crate::server::{App, Res, VERSION, call};
use crate::theme::{self, *};
use eframe::egui::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The open window, for `focus`.
static OPEN: Mutex<Option<Context>> = Mutex::new(None);
/// The server that was shown last, for when the window opens again.
static LAST: Mutex<String> = Mutex::new(String::new());

const LOOK_EVERY: Duration = Duration::from_secs(3);

/// Show the window and wait until it is closed. Can be called again after that. Main thread only.
pub fn open(app: &Arc<App>) -> Result<(), String> {
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default().with_title("Commander").with_app_id("commander").with_inner_size([1400.0, 880.0]).with_min_inner_size([1060.0, 640.0]),
        ..Default::default()
    };
    let app = app.clone();
    let result = eframe::run_native("commander", options, Box::new(move |c| Ok(Box::new(Window::new(app, &c.egui_ctx)))));
    *OPEN.lock().unwrap() = None;
    result.map_err(|e| e.to_string())
}

/// Bring the open window to the front. False if there is none. Works from every thread.
pub fn focus() -> bool {
    let Some(ctx) = OPEN.lock().unwrap().clone() else { return false };
    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(ViewportCommand::Focus);
    ctx.request_repaint();
    true
}

type Then = Box<dyn FnOnce(&mut Window) + Send>;

struct Question {
    text: String,
    yes: String,
    then: Then,
}

#[derive(Clone, PartialEq)]
pub struct Edit {
    pub on: bool,
    pub version: String,
    pub delete: bool,
}

pub struct Window {
    app: Arc<App>,
    pub ctx: Context,
    /// Answers from other threads; each one changes the window when it arrives.
    send: Sender<Then>,
    answers: Receiver<Then>,
    pub looking: bool,
    pub looked: Option<Instant>,

    pub server: String,
    pub servers: Vec<Value>,
    /// The mods and backups of the open server are here.
    loaded: bool,
    pub state: Value,
    /// Why there is no state, if there is none.
    pub trouble: String,
    pub log: Value,
    /// The run that was picked; empty means the newest.
    run: String,
    stats: Value,
    /// What the server is doing for us right now, like "Stopping…".
    busy: String,
    stopping: Option<Instant>,

    pub mods: Vec<Value>,
    pub rev: Value,
    /// Unsaved changes by mod id.
    pub edits: BTreeMap<String, Edit>,
    /// Newest versions on the Workshop, after a check.
    latest: Value,
    checking: bool,
    saving: bool,
    filter: String,
    backups: Vec<Value>,
    backups_rev: Value,

    pub screens: Screens,
    question: Option<Question>,
    toast: Option<(String, Instant)>,
}

pub fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

pub fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], |a| a)
}

/// Compared number by number, so 1.0.10 is newer than 1.0.9.
pub fn newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| {
        let mut n: Vec<u64> = v.split('.').map(|p| p.parse().unwrap_or(0)).collect();
        while n.last() == Some(&0) {
            n.pop();
        }
        n
    };
    parts(a) > parts(b)
}

/// logs_2026-12-24_18-30-00 as a person writes it.
pub fn run_name(run: &str) -> String {
    let (day, time) = run.trim_start_matches("logs_").split_once('_').unwrap_or((run, ""));
    format!("{day} {}", time.replace('-', ":"))
}

fn uptime(seconds: f64) -> String {
    let (h, m) = (seconds as u64 / 3600, seconds as u64 / 60 % 60);
    if h > 0 { format!("{h}h {m}m") } else { format!("{m}m") }
}

/// How long ago something was, given as unix time.
pub fn ago(unix: f64) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    match (now - unix).max(0.0) as usize {
        0..60 => "Just now".into(),
        s @ 60..3600 => format!("{} ago", plural(s / 60, "minute")),
        s @ 3600..86400 => format!("{} ago", plural(s / 3600, "hour")),
        s => format!("{} ago", plural(s / 86400, "day")),
    }
}

/// What a backup would change, in words. None if it changes nothing.
pub fn describe(c: &Value) -> Option<String> {
    if c.is_null() {
        return Some("Not a valid server config".into());
    }
    let some = |key: &str, word: &str| {
        let names = list(&c[key]);
        let what = if names.len() > 3 { plural(names.len(), "mod") } else { names.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ") };
        (!names.is_empty()).then(|| format!("{word} {what}"))
    };
    let versions = c["versions"].as_u64().filter(|n| *n > 0).map(|n| format!("changes {}", plural(n as usize, "mod version")));
    let settings = (c["settings"] == true).then(|| "changes server settings".to_string());
    let parts: Vec<_> = [some("on", "turns on"), some("off", "turns off"), versions, settings].into_iter().flatten().collect();
    (!parts.is_empty()).then(|| format!("Restoring {}", parts.join(", ")))
}

impl Window {
    fn new(app: Arc<App>, ctx: &Context) -> Window {
        theme::apply(ctx);
        *OPEN.lock().unwrap() = Some(ctx.clone());
        let (send, answers) = channel();
        let server = LAST.lock().unwrap().clone();
        let (state, log, stats, latest) = (Value::Null, Value::Null, Value::Null, Value::Null);
        let mut w = Window {
            app, ctx: ctx.clone(), send, answers, looking: false, looked: None, server, servers: vec![], loaded: false, state, trouble: String::new(), log, run: String::new(), stats,
            busy: String::new(), stopping: None, mods: vec![], rev: Value::Null, edits: BTreeMap::new(), latest, checking: false, saving: false, filter: String::new(),
            backups: vec![], backups_rev: Value::Null, screens: Screens::default(), question: None, toast: None,
        };
        w.look();
        w
    }

    // ---------- servers on other computers ----------

    #[cfg(test)]
    pub fn saving(&self) -> bool {
        self.saving
    }

    /// The open server's line in the list.
    fn listed(&self) -> &Value {
        self.servers.iter().find(|s| text(s, "id") == self.server).unwrap_or(&Value::Null)
    }

    /// Whether the open server is on another computer.
    pub fn away(&self) -> bool {
        self.server.contains('@')
    }

    /// Whether everything is allowed on the open server.
    pub fn owner(&self) -> bool {
        !self.away() || self.listed()["owner"] == true
    }

    /// Whether we may do something on the open server. It checks that again itself; this only hides what wouldn't work.
    pub fn may(&self, right: &str) -> bool {
        self.owner() || list(&self.listed()["rights"]).iter().any(|r| r == right)
    }

    // ---------- asking the server code ----------

    /// Ask for `url` (like "log?run=X") on another thread, for the open server. `then` runs when the answer is here,
    /// unless another server was opened meanwhile.
    pub fn ask(&self, url: &str, body: Option<Value>, then: impl FnOnce(&mut Window, Res<Value>) + Send + 'static) {
        let server = self.server.clone();
        self.ask_any(url, body, move |w, r| {
            if w.server == server {
                then(w, r);
            }
        });
    }

    /// The same for things that aren't about the open server: `then` always runs.
    pub fn ask_any(&self, url: &str, body: Option<Value>, then: impl FnOnce(&mut Window, Res<Value>) + Send + 'static) {
        let (path, query) = url.split_once('?').unwrap_or((url, ""));
        // The first "server" wins, so a url can name another one than the open server.
        let url = format!("{path}?{query}&server={}", self.server);
        let (app, send, ctx) = (self.app.clone(), self.send.clone(), self.ctx.clone());
        thread::spawn(move || {
            let answer = call(&app, &url, body.as_ref());
            let _ = send.send(Box::new(move |w: &mut Window| then(w, answer)));
            ctx.request_repaint();
        });
    }

    pub fn say(&mut self, text: impl Into<String>) {
        self.toast = Some((text.into(), Instant::now()));
    }

    pub fn confirm(&mut self, text: impl Into<String>, yes: &str, then: impl FnOnce(&mut Window) + Send + 'static) {
        self.question = Some(Question { text: text.into(), yes: yes.into(), then: Box::new(then) });
    }

    /// Get the servers, then the state, log and speed of the open one.
    fn look(&mut self) {
        if self.looking {
            return;
        }
        (self.looking, self.looked) = (true, Some(Instant::now()));
        let (app, send, ctx) = (self.app.clone(), self.send.clone(), self.ctx.clone());
        let (server, run) = (self.server.clone(), self.run.clone());
        thread::spawn(move || {
            let servers = call(&app, "servers", None);
            let get = |path: &str, run: &str| call(&app, &format!("{path}?server={server}&run={run}"), None);
            let rest = (!server.is_empty()).then(|| (get("state", ""), get("log", &run), get("stats", &run)));
            let _ = send.send(Box::new(move |w: &mut Window| w.looked(&server, &run, servers, rest)));
            ctx.request_repaint();
        });
    }

    fn looked(&mut self, server: &str, run: &str, servers: Res<Value>, rest: Option<(Res<Value>, Res<Value>, Res<Value>)>) {
        self.looking = false;
        // A look that started under another server has an old list, which could switch back.
        if server != self.server {
            return self.looked = None;
        }
        match servers {
            Ok(v) => self.servers = v.as_array().cloned().unwrap_or_default(),
            Err((_, e)) => self.trouble = e,
        }
        // A LAN game stays open after it ends, as long as the server code still knows it.
        let ended = self.server == "lan" && !matches!(&rest, Some((Err((404, _)), ..)));
        if !self.servers.iter().any(|s| text(s, "id") == self.server) && !ended {
            let first = self.servers.iter().find(|s| s["running"] == true).or(self.servers.first());
            return self.show(&first.map_or(String::new(), |s| text(s, "id").to_string()));
        }
        let Some((state, log, stats)) = rest.filter(|_| run == self.run) else { return self.looked = None };
        match state {
            Ok(v) => {
                (self.state, self.trouble) = (v, String::new());
                if !self.loaded {
                    self.load_config();
                }
            }
            Err((_, e)) => {
                self.trouble = e;
                if self.away() {
                    self.state = Value::Null; // nobody knows what it does now
                }
            }
        }
        let on = self.state["running"] == true;
        if !on {
            self.stopping = None;
        }
        if self.busy == "Stopping…" && !on || self.busy == "Starting…" && on {
            self.busy.clear();
        }
        self.log = log.unwrap_or(Value::Null);
        self.stats = stats.unwrap_or(Value::Null);
    }

    fn show(&mut self, id: &str) {
        if self.server == id {
            return;
        }
        self.server = id.to_string();
        *LAST.lock().unwrap() = id.to_string();
        (self.state, self.log, self.stats, self.latest) = (Value::Null, Value::Null, Value::Null, Value::Null);
        (self.run, self.busy, self.trouble, self.stopping) = (String::new(), String::new(), String::new(), None);
        (self.mods, self.backups, self.looked) = (vec![], vec![], None);
        (self.checking, self.saving, self.loaded) = (false, false, false);
        self.edits.clear();
        self.screens.close_for_server();
        self.load_config();
    }

    pub fn load_config(&mut self) {
        if self.server.is_empty() || self.server == "lan" || !self.may("mods") {
            return;
        }
        self.ask("mods", None, |w, r| match r {
            Ok(v) => {
                (w.mods, w.rev, w.loaded) = (list(&v["mods"]).to_vec(), v["rev"].clone(), true);
                w.edits.clear();
            }
            Err((_, e)) => w.say(e),
        });
        self.ask("backups", None, |w, r| {
            if let Ok(v) = r {
                (w.backups, w.backups_rev) = (list(&v["backups"]).to_vec(), v["rev"].clone());
            }
        });
    }

    // ---------- actions ----------

    fn act(&mut self, path: &'static str, doing: &'static str) {
        let n = list(&self.state["players"]).len();
        if path != "start" && n > 0 {
            let yes = if path == "stop" { "Stop" } else { "Restart" };
            return self.confirm(format!("{} online will be disconnected.", plural(n, "player")), yes, move |w| w.act_now(path, doing));
        }
        self.act_now(path, doing);
    }

    fn act_now(&mut self, path: &'static str, doing: &'static str) {
        if path != "start" {
            self.stopping = Some(Instant::now());
        }
        self.busy = doing.into();
        self.ask(path, Some(json!({})), move |w, r| {
            match r {
                // Stopping takes a while; the next looks see when it is done.
                Ok(_) if path == "stop" => {}
                Ok(_) => w.busy.clear(),
                Err((_, e)) => {
                    w.busy.clear();
                    w.say(e);
                }
            }
            if path == "restart" {
                w.stopping = None;
            }
            w.looked = None;
        });
    }

    fn save_mods(&mut self) {
        self.saving = true;
        let changes: Vec<_> = self.edits.iter().map(|(id, e)| json!({"modId": id, "on": e.on, "version": e.version, "delete": e.delete})).collect();
        self.ask("mods", Some(json!({"rev": self.rev, "changes": changes})), |w, r| {
            w.saving = false;
            match r {
                Ok(_) => {
                    w.say(if w.state["running"] == true { "Saved. Restart the server to use it." } else { "Saved." });
                    w.load_config();
                    w.looked = None;
                }
                Err((_, e)) => w.say(e),
            }
        });
    }

    fn restore(&mut self, name: String, what: String) {
        let lost = if self.edits.is_empty() { "" } else { " Your unsaved mod changes will be lost." };
        self.confirm(format!("{what}.{lost}"), "Restore", move |w| {
            w.ask("restore", Some(json!({"name": name, "rev": w.backups_rev})), |w, r| match r {
                Ok(_) => {
                    w.say(if w.state["running"] == true { "Restored. Restart the server to use it." } else { "Restored." });
                    w.load_config();
                    w.looked = None;
                }
                Err((_, e)) => w.say(e),
            });
        });
    }

    fn check_updates(&mut self) {
        self.checking = true;
        self.ask("updates", Some(json!({})), |w, r| {
            w.checking = false;
            match r {
                Ok(v) => {
                    w.latest = v["latest"].clone();
                    let old = w.outdated().len();
                    let mut say = if old > 0 { format!("{} can be updated.", plural(old, "mod")) } else { "All mods are up to date.".into() };
                    let missing: Vec<_> = list(&v["missing"]).iter().filter_map(Value::as_str).collect();
                    if !missing.is_empty() {
                        say += &format!(" Not found on the Workshop: {}.", missing.join(", "));
                    }
                    w.say(say);
                }
                Err((_, e)) => w.say(e),
            }
        });
    }

    // ---------- mods ----------

    /// How a mod will be after saving.
    fn now(&self, m: &Value) -> Edit {
        self.edits.get(text(m, "modId")).cloned().unwrap_or_else(|| saved(m))
    }

    fn edit(&mut self, m: &Value, e: Edit) {
        let id = text(m, "modId").to_string();
        let was = saved(m);
        // The version of a mod that is off doesn't matter.
        if !e.delete && e.on == was.on && (!e.on || e.version == was.version) { self.edits.remove(&id) } else { self.edits.insert(id, e) };
    }

    fn update_for(&self, m: &Value) -> Option<String> {
        let (e, new) = (self.now(m), self.latest[text(m, "modId")].as_str()?);
        (e.on && !e.version.is_empty() && newer(new, &e.version)).then(|| new.to_string())
    }

    /// Mods with a newer version on the Workshop, and that version.
    fn outdated(&self) -> Vec<(Value, String)> {
        self.mods.iter().filter_map(|m| Some((m.clone(), self.update_for(m)?))).collect()
    }

    // ---------- drawing ----------

    fn draw_header(&mut self, ui: &mut Ui, rect: Rect) {
        panel(ui, rect, vec2(26.0, 0.0), |ui| {
            accent_line(ui.painter(), Rect::from_min_size(rect.min + vec2(1.0, 1.0), vec2(rect.width() - 2.0, 2.0)));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                self.draw_buttons(ui);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let (logo, _) = ui.allocate_exact_size(vec2(38.0, 38.0), Sense::hover());
                    ui.painter().rect_stroke(logo, 4.0, Stroke::new(1.0, LINE2), StrokeKind::Inside);
                    ui.painter().text(logo.center(), Align2::CENTER_CENTER, "CR", FontId::new(12.0, FontFamily::Name("label".into())), TEXT);
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.add_space((ui.available_height() - 38.0).max(0.0) / 2.0);
                        let name = [text(&self.state, "name"), text(self.listed(), "name"), "Commander"].into_iter().find(|n| !n.is_empty()).unwrap_or_default();
                        ui.add(Label::new(RichText::new(name.to_uppercase()).font(bold(13.0)).extra_letter_spacing(3.6)).truncate());
                        let sub = self.subtitle();
                        ui.add(Label::new(RichText::new(&sub).size(12.0).color(if self.trouble.is_empty() { DIM } else { BAD })).truncate()).on_hover_text(sub);
                    });
                });
            });
        });
    }

    fn subtitle(&self) -> String {
        if !self.trouble.is_empty() {
            let at = text(self.listed(), "machineName");
            return if at.is_empty() { self.trouble.clone() } else { format!("{at} · {}", self.trouble) };
        }
        if self.servers.is_empty() {
            return if self.looked.is_some() && !self.looking { "No server yet" } else { "Loading…" }.into();
        }
        let s = &self.state;
        let on = s["running"] == true;
        let players: Vec<_> = list(&s["players"]).iter().filter_map(Value::as_str).collect();
        let parts = [
            text(self.listed(), "machineName").to_string(),
            if self.busy.is_empty() { text(s, "note").to_string() } else { self.busy.clone() },
            if s["needsRestart"] == true && self.busy.is_empty() { "Restart to use the saved config".into() } else { String::new() },
            text(s, "scenario").to_string(),
            s["port"].as_u64().map_or(String::new(), |p| format!("port {p}")),
            if self.server == "lan" && !on { "The game stopped hosting".into() } else { String::new() },
            players.join(", "),
        ];
        parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" · ")
    }

    /// From right to left.
    fn draw_buttons(&mut self, ui: &mut Ui) {
        let (on, known, lan) = (self.state["running"] == true, !self.state.is_null(), self.server == "lan");
        if known && !lan && self.may("power") {
            ui.add_enabled_ui(self.busy.is_empty(), |ui| {
                if !on && ui.add(main_button("Start")).clicked() {
                    self.act("start", "Starting…");
                }
                if on && ui.add(danger_button("Stop")).clicked() {
                    self.act("stop", "Stopping…");
                }
                if on && ui.add(button("Restart")).clicked() {
                    self.act("restart", "Restarting…");
                }
            });
            if on && self.stopping.is_some_and(|s| s.elapsed() > Duration::from_secs(20)) && ui.add(danger_button("Force stop")).clicked() {
                self.confirm("Force stop the server? Anything it hasn't saved is lost.", "Force stop", |w| {
                    w.ask("kill", Some(json!({})), |w, r| {
                        if let Err((_, e)) = r {
                            w.say(e);
                        }
                        w.looked = None;
                    });
                });
            }
        }
        if known && !lan {
            if self.owner() && ui.add(button("Automation")).clicked() {
                screens::automation::open(self);
            }
            if self.may("saves") && ui.add(button("Saves")).clicked() {
                screens::saves::open(self);
            }
            if self.may("settings") && ui.add(button("Settings")).clicked() {
                screens::settings::open(self);
            }
        }
        if known && self.may("players") && ui.add(button("Admin")).clicked() {
            screens::admin::open(self);
        }
        if ui.add(button("Servers")).clicked() {
            screens::servers::open(self);
        }
        if !lan && self.servers.iter().any(|s| text(s, "id") == "lan") && ui.add(mint_button("LAN game")).clicked() {
            self.open_server("lan");
        }
    }

    /// Open another server, asking first if that loses unsaved mod changes.
    pub fn open_server(&mut self, id: &str) {
        // It becomes part of our requests, and may come from another computer.
        if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '@') {
            return;
        }
        if self.edits.is_empty() {
            return self.show(id);
        }
        let id = id.to_string();
        self.confirm("Your unsaved mod changes will be lost.", "Open the other server", move |w| w.show(&id));
    }

    /// Look at the server again right away, after something changed.
    pub fn look_again(&mut self) {
        self.looked = None;
    }

    /// What the server is doing until players can join. Only for the run that is on now.
    fn starting(&self) -> Option<&Value> {
        let newest = self.run.is_empty() && self.state["running"] == true && self.stopping.is_none();
        Some(&self.log["starting"]).filter(|s| newest && s.is_object())
    }

    /// A progress bar while the server starts. Says whether it is there.
    pub fn draw_starting(&self, ui: &mut Ui) -> bool {
        let Some(s) = self.starting() else { return false };
        let name = text(s, "mod");
        let what = match text(s, "stage") {
            "mods" if s["to"].is_string() => format!("Updating {name} to {}", text(s, "to")),
            "mods" => format!("Downloading {name}"),
            "scenario" => "Mods are ready, loading the scenario".into(),
            _ => "Starting and checking the mods".into(),
        };
        let percent = s["percent"].as_u64();
        let mut more: Vec<_> = s["count"].as_u64().map(|n| format!("mod {n}")).into_iter().collect();
        if let Some(p) = percent {
            more.push(format!("{p}%"));
            if let (Some(have), Some(all @ 1..)) = (s["mb"].as_u64(), s["ofMb"].as_u64()) {
                more.push(format!("{have}/{all} MB"));
            }
            match s["speed"].as_f64().unwrap_or(0.0) {
                v if v >= 1000.0 => more.push(format!("{:.1} MB/s", v / 1000.0)),
                v if v >= 1.0 => more.push(format!("{v:.0} KB/s")),
                _ => {}
            }
        }
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(more.join(" · ")).font(mono(11.5)).color(DIM));
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(Label::new(RichText::new(&what).size(13.0)).truncate()));
            });
        });
        let (rect, bar) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
        bar.widget_info(|| WidgetInfo::labeled(Role::ProgressIndicator, true, format!("Server start: {what}")));
        ui.painter().rect_filled(rect, 3.0, LINE);
        let part = |from: f32, to: f32| Rect::from_x_y_ranges(rect.lerp_inside(vec2(from, 0.0)).x..=rect.lerp_inside(vec2(to, 0.0)).x, rect.y_range());
        if let Some(p) = percent {
            ui.painter().rect_filled(part(0.0, p as f32 / 100.0), 3.0, MINT);
        } else {
            // No number to show, so something moves along to say that it goes on.
            let at = (ui.input(|i| i.time) / 1.8).fract() as f32 * 1.25;
            ui.painter().rect_filled(part((at - 0.25).max(0.0), at.min(1.0)), 3.0, MINT);
            ui.ctx().request_repaint_after(Duration::from_millis(33));
        }
        ui.add_space(8.0);
        true
    }

    /// Server, FPS, players and memory, each with its line over time.
    fn draw_speed(&mut self, ui: &mut Ui, rect: Rect) {
        let on = self.state["running"] == true;
        let live = on && self.run.is_empty();
        // With the server off, the newest run is over and would look live. An older run was picked on purpose.
        let old = !self.run.is_empty();
        let points: Vec<[f64; 4]> = list(&self.stats["points"]).iter().filter(|_| on || old).map(|p| std::array::from_fn(|i| p[i].as_f64().unwrap_or(0.0))).collect();
        let max = |i: usize| points.iter().map(|p| p[i]).fold(0.0, f64::max);
        let places = self.state["maxPlayers"].as_f64().unwrap_or(0.0);
        ui.painter().rect(rect, 6.0, PANEL, Stroke::new(1.0, LINE), StrokeKind::Inside);
        let first = 210.0;
        let each = (rect.width() - first) / 3.0;
        let column = |i: usize| {
            let left = rect.left() + if i == 0 { 0.0 } else { first + each * (i as f32 - 1.0) };
            Rect::from_min_size(pos2(left, rect.top()), vec2(if i == 0 { first } else { each }, rect.height()))
        };
        for i in 1..4 {
            ui.painter().vline(column(i).left(), rect.shrink(1.0).y_range(), Stroke::new(1.0, LINE));
        }
        ui.scope_builder(UiBuilder::new().max_rect(column(0).shrink2(vec2(26.0, 18.0))), |ui| {
            ui.horizontal(|ui| {
                ui.label(label("Server"));
                if !self.state.is_null() && self.server != "lan" && self.may("settings") {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let link = ui.add(Button::new(RichText::new("Can't join?").font(mono(11.0)).color(DIM).underline()).frame(false).min_size(vec2(0.0, 18.0)));
                        if link.on_hover_text("Find out why friends can't join").clicked() {
                            screens::join::open(self);
                        }
                    });
                }
            });
            let (word, color) = if self.state.is_null() { ("--", TEXT) } else if self.starting().is_some() { ("Starting", WARN) } else if on { ("Running", MINT) } else if self.server == "lan" { ("Ended", TEXT) } else { ("Stopped", TEXT) };
            ui.label(readout(word, color));
            if on {
                ui.label(dim(format!("for {}", uptime(self.state["uptime"].as_f64().unwrap_or(0.0)))));
            }
            if old && !points.is_empty() {
                ui.label(dim("Graphs: older run"));
            } else if points.is_empty() && on && self.starting().is_none() {
                ui.label(dim("Restart it once to see graphs"));
            }
        });
        let gb = |mb: f64| format!("{:.1} GB", mb / 1024.0);
        let online = list(&self.state["players"]).len();
        let whole = |v: f64| format!("{v:.0}");
        let (last_fps, last_players, last_memory) = points.last().map_or(("--".into(), "--".into(), "--".into()), |p| (whole(p[1]), whole(p[3]), gb(p[2])));
        let now_players = match places {
            _ if !live => last_players,
            0.0 => online.to_string(),
            _ => format!("{online}/{places:.0}"),
        };
        let now_memory = self.state["memoryMb"].as_f64().filter(|_| live).map_or(last_memory, gb);
        let columns: [(&str, usize, f64, String, Color32, &dyn Fn(f64) -> String); 3] = [
            ("Server FPS", 1, max(1).max(60.0), last_fps, MINT, &whole),
            ("Players", 3, max(3).max(4.0), now_players, SKY, &whole),
            ("Memory", 2, max(2) * 1.15, now_memory, DIM, &gb),
        ];
        for (i, (name, key, top, now, color, show)) in columns.into_iter().enumerate() {
            ui.scope_builder(UiBuilder::new().max_rect(column(i + 1).shrink2(vec2(22.0, 18.0))), |ui| {
                let line: Vec<(f64, f64)> = points.iter().map(|p| (p[0], p[key])).collect();
                let head = ui.cursor().min;
                let chart_at = Rect::from_min_max(head + vec2(0.0, 62.0), ui.max_rect().max);
                let under_mouse = ui.scope_builder(UiBuilder::new().max_rect(chart_at), |ui| chart(ui, chart_at.size(), &line, top, color, &format!("{name} over time, now {now}"))).inner;
                ui.scope_builder(UiBuilder::new().max_rect(Rect::from_min_size(head, vec2(chart_at.width(), 60.0))), |ui| {
                    ui.horizontal(|ui| {
                        ui.label(label(name));
                        let note = match under_mouse {
                            Some((t, _)) => format!("{:02}:{:02}", t as i64 / 3600 % 24, t as i64 / 60 % 60),
                            None if key == 1 && !line.is_empty() => format!("lowest {}", whole(line.iter().map(|p| p.1).fold(f64::MAX, f64::min))),
                            None if key != 1 && !line.is_empty() => format!("most {}", show(max(key))),
                            None => String::new(),
                        };
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(RichText::new(note).font(mono(11.0)).color(DIM)));
                    });
                    let slow = key == 1 && line.last().is_some_and(|p| p.1 < 20.0) && live;
                    ui.label(readout(under_mouse.map_or(now, |p| show(p.1)), if slow { WARN } else { TEXT }));
                });
            });
        }
    }

    fn draw_mods(&mut self, ui: &mut Ui, rect: Rect) {
        panel(ui, rect, vec2(26.0, 20.0), |ui| {
            let on = self.mods.iter().filter(|m| self.now(m).on).count();
            ui.horizontal(|ui| {
                ui.set_min_height(36.0);
                ui.label(label(&format!("Mods {on}/{}", self.mods.len())));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add_enabled(!self.checking && on > 0, button(if self.checking { "Checking…" } else { "Check updates" })).clicked() {
                        self.check_updates();
                    }
                    if ui.add(button("Share")).clicked() {
                        screens::mods::open_share(self);
                    }
                    if ui.add(button("Presets")).clicked() {
                        screens::mods::open_presets(self);
                    }
                    if ui.add(button("Add mods")).clicked() {
                        screens::mods::open_add(self);
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let old = self.outdated();
                    if !old.is_empty() && ui.add(mint_button(format!("Update all ({})", old.len()))).clicked() {
                        for (m, version) in old {
                            self.edit(&m, Edit { on: true, version, delete: false });
                        }
                        self.say("Press Save to keep the new versions.");
                    }
                    ui.add(input(&mut self.filter, "Find a mod").desired_width(ui.available_width()));
                });
            });
            if !self.edits.is_empty() {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.set_min_height(36.0);
                    ui.label(RichText::new(plural(self.edits.len(), "unsaved change")).color(WARN).size(12.5));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add_enabled(!self.saving, main_button("Save")).clicked() {
                            self.save_mods();
                        }
                        if ui.add(button("Discard")).clicked() {
                            self.edits.clear();
                        }
                    });
                });
            }
            ui.add_space(6.0);
            let q = self.filter.to_lowercase();
            let shown: Vec<Value> = self.mods.iter().filter(|m| format!("{} {}", text(m, "name"), text(m, "modId")).to_lowercase().contains(&q)).cloned().collect();
            if shown.is_empty() {
                ui.label(dim(if self.state.is_null() { "" } else if self.mods.is_empty() { "No mods yet." } else { "No mod has that name." }));
            }
            let off: Vec<String> = self.mods.iter().filter(|m| !self.now(m).on).map(|m| text(m, "name").to_string()).collect();
            ui.spacing_mut().item_spacing.y = 0.0;
            ScrollArea::vertical().id_salt("mods").auto_shrink(false).show_rows(ui, 46.0, shown.len(), |ui, rows| {
                for m in &shown[rows] {
                    self.draw_mod(ui, m, &off);
                }
            });
        });
    }

    fn draw_mod(&mut self, ui: &mut Ui, m: &Value, off: &[String]) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::hover());
        let id = text(m, "modId").to_string();
        let name = if text(m, "name").is_empty() { &id } else { text(m, "name") };
        let changed = self.edits.contains_key(&id);
        if changed || ui.rect_contains_pointer(rect) {
            ui.painter().rect_filled(rect, 0.0, RAISE);
        }
        ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, LINE));
        if changed {
            accent_line(ui.painter(), Rect::from_min_size(rect.min + vec2(0.0, 10.0), vec2(2.0, 26.0)));
        }
        let mut e = self.now(m);
        ui.scope_builder(UiBuilder::new().id_salt(&id).max_rect(rect.shrink2(vec2(12.0, 0.0))).layout(Layout::left_to_right(Align::Center)), |ui| {
            ui.spacing_mut().item_spacing = vec2(12.0, 2.0);
            let mut touched = switch(ui, &mut e.on, name).changed();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (what, why) = if e.delete { ("Keep", "Don't delete it") } else { ("Delete", "Remove it from this list when you press Save") };
                let delete = ui.add(small(what, if e.delete { TEXT } else { BAD }).min_size(vec2(76.0, 28.0))).on_hover_text(why);
                delete.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{what} {name}")));
                if delete.clicked() {
                    e = if e.delete { saved(m) } else { Edit { on: false, delete: true, ..e.clone() } };
                    touched = true;
                }
                ui.add_enabled_ui(e.on, |ui| {
                    let version = TextEdit::singleline(&mut e.version).hint_text(RichText::new("newest").color(DIM)).font(mono(12.0)).margin(Margin::symmetric(10, 6)).desired_width(76.0);
                    let field = ui.add(version).on_hover_text("Empty means the newest version");
                    field.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, format!("Version of {name}")));
                    touched |= field.changed();
                });
                if let Some(new) = self.update_for(m)
                    && ui.add(small(format!("Update to {new}"), MINT)).clicked()
                {
                    (e.version, touched) = (new, true);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let needed: Vec<_> = list(&m["neededBy"]).iter().filter_map(Value::as_str).filter(|n| !off.iter().any(|o| o == n)).collect();
                    let more = if needed.len() > 3 { format!(" and {} more", needed.len() - 3) } else { String::new() };
                    let warning = format!("Still needed by {}{more}", needed.iter().take(3).copied().collect::<Vec<_>>().join(", "));
                    let mut job = text::LayoutJob::default();
                    job.append(name, 0.0, TextFormat { strikethrough: if e.delete { Stroke::new(1.0, DIM) } else { Stroke::NONE }, ..TextFormat::simple(FontId::proportional(14.0), if e.on { TEXT } else { DIM }) });
                    if !e.on && !needed.is_empty() {
                        job.append(&warning, 12.0, TextFormat::simple(FontId::proportional(12.0), WARN));
                    }
                    if ui.add(Label::new(job).truncate().selectable(false).sense(Sense::click())).clicked() {
                        (e.on, touched) = (!e.on, true);
                    }
                });
            });
            if touched {
                e.delete &= !e.on; // turning it on again keeps it
                e.version = e.version.trim().to_string();
                self.edit(m, e.clone());
            }
        });
    }

    fn draw_problems(&mut self, ui: &mut Ui, rect: Rect) {
        panel(ui, rect, vec2(26.0, 20.0), |ui| {
            let log = self.log.clone();
            let newest = self.run.is_empty();
            ui.horizontal(|ui| {
                ui.set_min_height(36.0);
                let title = ui.label(label("Problems")).id;
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let runs = list(&log["runs"]);
                    if runs.is_empty() {
                        return;
                    }
                    if ui.add(button("Full log")).clicked() {
                        screens::log::open(self);
                    }
                    let name = |i: usize, r: &str| if i == 0 { format!("Latest: {}", run_name(r)) } else { run_name(r) };
                    let picked = runs.iter().position(|r| r == &log["run"]).unwrap_or(0);
                    let before = self.run.clone();
                    ComboBox::from_id_salt("run").selected_text(name(picked, runs[picked].as_str().unwrap_or(""))).show_ui(ui, |ui| {
                        for (i, r) in runs.iter().filter_map(Value::as_str).enumerate() {
                            ui.selectable_value(&mut self.run, if i == 0 { String::new() } else { r.to_string() }, name(i, r));
                        }
                    }).response.labelled_by(title);
                    if before != self.run {
                        self.looked = None;
                    }
                });
            });
            ui.add_space(4.0);
            self.draw_starting(ui);
            ScrollArea::vertical().id_salt("problems").auto_shrink(false).show(ui, |ui| {
                if log["run"].is_null() {
                    if !self.state.is_null() {
                        ui.label(dim("No logs yet. Start the server once."));
                    }
                    return;
                }
                let crash = text(&log, "crash");
                if !crash.is_empty() && !(newest && self.state["running"] == true) {
                    let title = match (log["crashed"] == true, newest) {
                        (true, true) => "The last run crashed",
                        (true, false) => "This run crashed",
                        (false, true) => "Script errors in the last run, which closed normally",
                        (false, false) => "Script errors in this run, which closed normally",
                    };
                    ui.label(label_in(title, if log["crashed"] == true { BAD } else { WARN }));
                    Frame::new().fill(BG).stroke(Stroke::new(1.0, LINE)).corner_radius(4).inner_margin(Margin::symmetric(14, 12)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ScrollArea::vertical().id_salt("crash").max_height(110.0).show(ui, |ui| ui.label(RichText::new(crash).font(mono(12.0)).color(TEXT)));
                    });
                    ui.add_space(8.0);
                }
                let (fresh, usual): (Vec<&Value>, Vec<&Value>) = list(&log["errors"]).iter().partition(|e| e["new"] == true);
                let compared = log["compared"].as_u64().unwrap_or(0) as usize;
                ui.label(dim(match (compared, fresh.len()) {
                    (0, _) => "No earlier run to compare with, so every error is shown.".to_string(),
                    (_, 0) => "Nothing new compared with earlier runs.".to_string(),
                    (c, n) => format!("{} not seen in the {} before this one", plural(n, "error"), plural(c, "run")),
                }));
                let line = |ui: &mut Ui, e: &Value, color: Color32| {
                    let times = e["count"].as_u64().filter(|n| *n > 1).map_or(String::new(), |n| format!("{n}× "));
                    ui.label(RichText::new(format!("{times}{}", text(e, "text"))).font(mono(11.5)).color(color))
                };
                for e in fresh {
                    let r = ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.vertical(|ui| line(ui, e, TEXT))
                    });
                    ui.painter().vline(r.response.rect.left(), r.response.rect.y_range(), Stroke::new(2.0, BAD));
                }
                if !usual.is_empty() {
                    ui.add_space(4.0);
                    let title = dim(format!("{}, also in earlier runs", plural(usual.len(), "usual error")));
                    CollapsingHeader::new(title).id_salt("usual").show(ui, |ui| {
                        for e in usual {
                            line(ui, e, DIM);
                        }
                    });
                }
            });
        });
    }

    fn draw_backups(&mut self, ui: &mut Ui, rect: Rect) {
        panel(ui, rect, vec2(26.0, 20.0), |ui| {
            let backups = self.backups.clone();
            let mut chosen = None;
            ui.horizontal(|ui| {
                ui.set_min_height(36.0);
                ui.label(label("Config backups"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // Only what Commander itself saved can be undone.
                    let last = backups.first().filter(|b| text(b, "name").contains(".bak-panel-") && !b["changes"].is_null()).filter(|b| describe(&b["changes"]).is_some());
                    if ui.add_enabled(last.is_some(), button("Undo last change")).clicked() {
                        chosen = last;
                    }
                });
            });
            ui.add_space(4.0);
            ui.spacing_mut().item_spacing.y = 2.0;
            ScrollArea::vertical().id_salt("backups").auto_shrink(false).show(ui, |ui| {
                if backups.is_empty() && !self.state.is_null() {
                    ui.label(dim("None yet. One is made each time you save."));
                }
                for b in &backups {
                    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::hover());
                    ui.painter().hline(row.x_range(), row.top(), Stroke::new(1.0, LINE));
                    let what = describe(&b["changes"]);
                    ui.scope_builder(UiBuilder::new().max_rect(row.shrink2(vec2(4.0, 0.0))).layout(Layout::right_to_left(Align::Center)), |ui| {
                        if ui.add_enabled(what.is_some() && !b["changes"].is_null(), button("Restore")).clicked() {
                            chosen = Some(b);
                        }
                        ui.vertical(|ui| {
                            ui.add_space(9.0);
                            ui.label(ago(b["time"].as_f64().unwrap_or(0.0))).on_hover_text(text(b, "name"));
                            ui.add(Label::new(dim(what.as_deref().unwrap_or("Same as the current config"))).truncate());
                        });
                    });
                }
            });
            if let Some(b) = chosen {
                self.restore(text(b, "name").to_string(), describe(&b["changes"]).unwrap_or_default());
            }
        });
    }

    /// For a helper who may see neither mods nor logs.
    fn draw_little(&mut self, ui: &mut Ui, rect: Rect) {
        panel(ui, rect, vec2(26.0, 20.0), |ui| {
            ui.label(label("Players"));
            ui.add_space(6.0);
            self.draw_starting(ui);
            let players = list(&self.state["players"]);
            if players.is_empty() && !self.state.is_null() {
                ui.label(dim("Nobody is online."));
            }
            for p in players.iter().filter_map(Value::as_str) {
                ui.add(Label::new(p).truncate());
            }
            ui.add_space(10.0);
            ui.label(dim("The owner of this server decides what you can see and do here. Ask them if you need more."));
        });
    }

    fn draw_question(&mut self) {
        let Some(q) = &self.question else { return };
        let mut answer = None;
        let frame = Frame::new().fill(PANEL).stroke(Stroke::new(1.0, LINE2)).corner_radius(6).inner_margin(28);
        let modal = Modal::new(Id::unique("question")).frame(frame).backdrop_color(Color32::from_black_alpha(170)).show(&self.ctx, |ui| {
            ui.set_width(400.0);
            ui.label(&q.text);
            ui.add_space(16.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(main_button(&q.yes)).clicked() {
                    answer = Some(true);
                }
                if ui.add(button("Cancel")).clicked() {
                    answer = Some(false);
                }
            });
        });
        if answer.is_some() || modal.should_close() {
            let q = self.question.take();
            if let Some(q) = q.filter(|_| answer == Some(true)) {
                (q.then)(self);
            }
        }
    }

    fn draw_toast(&mut self) {
        let Some((words, since)) = &self.toast else { return };
        if since.elapsed() > Duration::from_secs(7) {
            return self.toast = None;
        }
        Area::new(Id::unique("toast")).order(Order::Tooltip).anchor(Align2::CENTER_BOTTOM, vec2(0.0, -28.0)).interactable(false).show(&self.ctx, |ui| {
            Frame::new().fill(RAISE).stroke(Stroke::new(1.0, LINE2)).corner_radius(6).inner_margin(Margin::symmetric(20, 14)).show(ui, |ui| {
                ui.set_max_width(700.0);
                ui.label(words);
            });
        });
    }
}

fn saved(m: &Value) -> Edit {
    Edit { on: m["on"] == true, version: text(m, "version").to_string(), delete: false }
}

impl eframe::App for Window {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        while let Ok(answer) = self.answers.try_recv() {
            answer(self);
        }
        if self.looked.is_none_or(|t| t.elapsed() >= LOOK_EVERY) {
            self.look();
        }
        ui.ctx().request_repaint_after(Duration::from_millis(500));

        let all = ui.max_rect();
        ui.painter().rect_filled(all, 0.0, BG);
        let (area, gap) = (all.shrink(20.0), 16.0);
        let row = |top: f32, height: f32| Rect::from_min_size(pos2(area.left(), top), vec2(area.width(), height));
        let header = row(area.top(), 80.0);
        let low = self.state["lowDisk"].as_f64();
        let warning = row(header.bottom() + gap, 44.0);
        let speed = row(if low.is_some() { warning.bottom() } else { header.bottom() } + gap, 168.0);
        let foot = Rect::from_min_max(pos2(area.left(), area.bottom() - 14.0), area.max);
        let body = Rect::from_min_max(pos2(area.left(), speed.bottom() + gap), pos2(area.right(), foot.top() - 12.0));
        self.draw_header(ui, header);
        if let Some(free) = low {
            panel(ui, warning, vec2(26.0, 0.0), |ui| {
                let words = format!("The server's disk is almost full: {:.1} GB left. Saves, logs and mod updates can fail. Delete old files there.", free / 1e9);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(Label::new(RichText::new(words).color(WARN)).truncate()));
            });
        }
        self.draw_speed(ui, speed);
        let (mods, logs) = (self.server != "lan" && self.may("mods"), self.may("logs"));
        // Before the first server is known, the panels are drawn empty.
        if !mods && !logs {
            self.draw_little(ui, body);
        } else if !mods {
            self.draw_problems(ui, body);
        } else {
            let (left, right) = body.split_left_right_at_x(body.left() + body.width() * 0.53);
            let (left, right) = (Rect::from_min_max(left.min, left.max - vec2(gap / 2.0, 0.0)), Rect::from_min_max(right.min + vec2(gap / 2.0, 0.0), right.max));
            let (top, bottom) = right.split_top_bottom_at_y(right.top() + right.height() * 0.56);
            self.draw_mods(ui, left);
            if logs {
                self.draw_problems(ui, Rect::from_min_max(top.min, top.max - vec2(0.0, gap / 2.0)));
            }
            self.draw_backups(ui, if logs { Rect::from_min_max(bottom.min + vec2(0.0, gap / 2.0), bottom.max) } else { right });
        }
        let version = ui.painter().text(foot.center() - vec2(24.0, 0.0), Align2::CENTER_CENTER, format!("COMMANDER {VERSION}  ·"), mono(11.0), DIM);
        let at = Rect::from_min_size(pos2(version.right() + 6.0, foot.center().y - 9.0), vec2(40.0, 18.0));
        let quit = ui.put(at, Button::new(RichText::new("Quit").font(mono(11.0)).color(DIM).underline()).frame(false));
        if quit.on_hover_text("Closing the window keeps Commander running. Quit ends it.").clicked() {
            screens::update::quit(self);
        }
        screens::draw(self);
        self.draw_question();
        self.draw_toast();
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use std::{env, fs};

    /// The real window over a stopped server with two mods and two runs, without a screen.
    pub fn window(name: &str) -> (Harness<'static, Window>, std::path::PathBuf) {
        let dir = env::temp_dir().join(format!("commander-window-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let program = if cfg!(windows) { "ArmaReforgerServer.exe" } else { "ArmaReforgerServer" };
        for (run, line) in [("logs_2026-12-23_20-00-00", "an old error"), ("logs_2026-12-24_18-30-00", "Can't load the tank")] {
            fs::create_dir_all(dir.join("profile/logs").join(run)).unwrap();
            fs::write(dir.join("profile/logs").join(run).join("console.log"), format!("18:30:01.000 SCRIPT    (E): {line}\n18:40:00.000  RPL          : Replication finished.\n")).unwrap();
        }
        let m = |id: &str, name: &str| json!({"modId": id, "name": name, "version": "1.0.9"});
        let mods = [m("A", "WCS_M1A1"), m("B", "Middle East Insurgents"), m("C", "More AI Options"), m("D", "Kunar Province"), m("E", "RHS - Status Quo"), m("F", "Zeliks Character")];
        let config = json!({"bindPort": 2001, "game": {"name": "Arab Reforged", "scenarioId": "{59AD59368755F41A}Missions/21_GM_Eden.conf", "maxPlayers": 32, "mods": mods}});
        fs::write(dir.join("config.json"), config.to_string()).unwrap();
        fs::write(dir.join(program), "").unwrap();
        let app = Arc::new(App::load(0, dir.join("servers.json"), &[dir.clone()]));
        let builder = Harness::builder().with_size([1400.0, 880.0]).with_max_steps(200).allow_missing_glyphs();
        // Only pictures need a graphics driver, and GitHub's machines have none. Take them with `-- --test-threads=1`: Vulkan's loader crashes when several start at once.
        let builder = if env::var_os("COMMANDER_SHOTS").is_some() { builder.wgpu() } else { builder };
        let mut h = builder.build_eframe(|c| Window::new(app, &c.egui_ctx));
        until(&mut h, |w| !w.mods.is_empty() && !w.log.is_null() && !w.state.is_null());
        (h, dir)
    }

    pub fn until(h: &mut Harness<Window>, done: impl Fn(&Window) -> bool) {
        for _ in 0..1000 {
            h.step();
            if done(h.state()) {
                return h.run_steps(5);
            }
            thread::sleep(Duration::from_millis(10));
        }
        let w = h.state();
        panic!("the window never got there: server {:?}, servers {:?}, state {}, trouble {:?}, {} mods, log {}, looking {}, toast {:?}", w.server, w.servers, w.state, w.trouble, w.mods.len(), w.log, w.looking, w.toast);
    }

    /// Set COMMANDER_SHOTS to a folder to get pictures of the window.
    pub fn shot(h: &mut Harness<Window>, name: &str) {
        h.check_accessibility();
        if let Ok(to) = env::var("COMMANDER_SHOTS") {
            h.render().unwrap().save(std::path::Path::new(&to).join(format!("{name}.png"))).unwrap();
        }
    }

    #[test]
    fn mods_can_be_turned_off_and_saved() {
        let (mut h, dir) = window("mods");
        assert_eq!((h.state().mods.len(), text(&h.state().state, "name")), (6, "Arab Reforged"));
        h.get_by_role_and_label(Role::Switch, "More AI Options").click();
        h.run_steps(20);
        h.get_by_label("1 unsaved change");
        shot(&mut h, "stopped");
        h.get_by_label("Save").click();
        until(&mut h, |w| w.edits.is_empty() && !w.backups.is_empty());
        assert!(!fs::read_to_string(dir.join("config.json")).unwrap().contains("More AI Options"));
        h.get_by_label("Undo last change").click();
        h.run_steps(5);
        shot(&mut h, "question");
        h.get_all_by_label("Restore").last().unwrap().click();
        until(&mut h, |w| w.mods.iter().all(|m| m["on"] == true));
        assert!(fs::read_to_string(dir.join("config.json")).unwrap().contains("More AI Options"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_start_shows_its_progress() {
        let (mut h, dir) = window("starting");
        let w = h.state_mut();
        w.looking = true; // no more looks, so our values stay
        (w.state["running"], w.state["uptime"]) = (json!(true), json!(70));
        w.log["starting"] = json!({"stage": "engine"});
        h.run_steps(3);
        h.get_by_label("Starting");
        h.get_by_role_and_label(Role::ProgressIndicator, "Server start: Starting and checking the mods");
        shot(&mut h, "starting-engine");
        h.state_mut().log["starting"] = json!({"stage": "mods", "mod": "Middle East Insurgents", "count": 4, "to": "1.3.6", "percent": 72, "mb": 49, "ofMb": 69, "speed": 4974.23});
        h.run_steps(3);
        h.get_by_label("mod 4 · 72% · 49/69 MB · 5.0 MB/s");
        shot(&mut h, "starting-mods");
        screens::log::open(h.state_mut());
        h.run_steps(10);
        shot(&mut h, "starting-log");
        h.state_mut().log["starting"] = Value::Null;
        h.run_steps(3);
        h.get_by_label("Running");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn mods_can_be_deleted() {
        let (mut h, dir) = window("delete-mod");
        h.get_by_label("Delete More AI Options").click();
        h.run_steps(5);
        h.get_by_label("Keep More AI Options").click();
        h.run_steps(5);
        assert!(h.state().edits.is_empty());
        h.get_by_label("Delete More AI Options").click();
        h.run_steps(5);
        shot(&mut h, "delete-mod");
        h.get_by_label("Save").click();
        until(&mut h, |w| w.edits.is_empty() && w.mods.len() == 5);
        assert!(!fs::read_to_string(dir.join("config.json")).unwrap().contains("More AI Options"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_running_server_is_drawn() {
        let (mut h, dir) = window("running");
        let w = h.state_mut();
        (w.looking, w.latest) = (true, json!({"A": "1.0.12", "C": "1.0.9"})); // no more looks, so our values stay
        w.state = json!({"name": "Arab Reforged", "scenario": "Game Master Eden", "maxPlayers": 32, "port": 2001, "running": true, "admin": true,
            "uptime": 9300, "memoryMb": 6900, "players": ["Greg", "Two Words", "Ola"], "needsRestart": true});
        let points: Vec<_> = (0..300).map(|i| {
            let x = i as f64;
            let dip = if (120..135).contains(&i) { 31.0 } else { 0.0 };
            json!([66600.0 + x * 31.0, 58.0 + (x * 0.7).sin() * 1.6 - dip, 4200.0 + x * 9.0 + (x * 0.3).sin() * 60.0, (x / 45.0).floor().min(3.0) + if i > 200 { 2.0 } else { 0.0 }])
        }).collect();
        w.stats = json!({"run": "x", "points": points});
        h.run_steps(10);
        for text in ["Running", "Stop", "Restart", "Update to 1.0.12", "Update all (1)"] {
            h.get_by_label(text);
        }
        shot(&mut h, "running");
        h.state_mut().state["lowDisk"] = json!(3_200_000_000u64);
        h.set_size(vec2(1060.0, 640.0));
        h.run_steps(5);
        assert!(h.query_by_label_contains("almost full: 3.2 GB left").is_some());
        shot(&mut h, "low-disk-small");
        h.state_mut().state["lowDisk"] = Value::Null;
        h.set_size(vec2(1400.0, 880.0));
        h.run_steps(5);
        assert!(h.query_by_label_contains("almost full").is_none());
        h.get_by_label("Stop").click();
        h.run_steps(5);
        h.get_by_label("3 players online will be disconnected.");
        h.get_by_label("Cancel").click();
        h.run_steps(5);
        assert!(h.state().busy.is_empty() && h.query_by_label("Cancel").is_none());

        use egui_kittest::kittest::NodeT;
        let lines = |h: &Harness<Window>| h.query_all_by_role(Role::Image).filter(|n| n.accesskit_node().label().is_some_and(|l| l.ends_with("now --"))).count();
        assert_eq!(lines(&h), 0);
        h.state_mut().state["running"] = json!(false);
        h.run_steps(3);
        h.get_by_label("Stopped");
        assert_eq!(lines(&h), 3, "a server that is off has no numbers");
        shot(&mut h, "off");
        h.state_mut().run = "x".into();
        h.run_steps(3);
        h.get_by_label("Graphs: older run");
        assert_eq!(lines(&h), 0);
        shot(&mut h, "older-run");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_forgotten_lan_game_makes_way() {
        let (mut h, dir) = window("lan");
        h.state_mut().show("lan");
        until(&mut h, |w| w.server != "lan" && text(&w.state, "name") == "Arab Reforged");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn puts_things_in_words() {
        assert!(newer("1.0.10", "1.0.9") && !newer("1.0", "1.0.0") && !newer("1.0.9", "1.0.10"));
        assert_eq!(run_name("logs_2026-12-24_18-30-00"), "2026-12-24 18:30:00");
        assert_eq!((uptime(9300.0), uptime(125.0)), ("2h 35m".into(), "2m".into()));
        assert_eq!(describe(&json!({"on": ["A"], "off": [], "versions": 2, "settings": false})).unwrap(), "Restoring turns on A, changes 2 mod versions");
        assert_eq!(describe(&json!({"on": [], "off": [], "versions": 0, "settings": false})), None);
    }
}
