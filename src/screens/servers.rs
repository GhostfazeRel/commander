//! The server list: open, add, edit, install, update and remove servers, and LAN games.

use crate::theme::*;
use crate::window::{Window, text};
use eframe::egui::*;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct State {
    open: bool,
    /// Opened by itself because there was no server yet.
    first: bool,
    introduced: bool,
    form: Option<Form>,
    /// The new server's name and folder.
    install: Option<(String, String)>,
    /// Put the cursor in the form that was just opened.
    focus: bool,
    /// The installation or update that runs, or ran last.
    job: Value,
    polled: Option<Instant>,
    /// We started an installation here, so open that server when it is done.
    mine: bool,
    /// The launch options for LAN games. They hold a password.
    lan: String,
    lan_asked: bool,
}

#[derive(Default)]
struct Form {
    id: String,
    name: String,
    dir: String,
    config: String,
    profile: String,
    args: String,
}

pub fn open(w: &mut Window) {
    let s = &mut w.screens.servers;
    (s.open, s.first, s.form, s.install, s.lan_asked) = (true, false, None, None, false);
}

fn add_form(s: &mut State, server: Option<&Value>) {
    let of = |key: &str| server.map_or(String::new(), |v| text(v, key).to_string());
    let args = server.map_or("-maxFPS 60".into(), |v| text(v, "args").to_string());
    let name = server.map_or(String::new(), |v| if text(v, "name").is_empty() { of("dir") } else { of("name") });
    s.form = Some(Form { id: of("id"), name, dir: of("dir"), config: of("config"), profile: of("profile"), args });
    (s.install, s.focus) = (None, true);
}

/// Ask how the installation goes, every second while there is something to see.
fn watch(w: &mut Window) {
    let s = &mut w.screens.servers;
    let wanted = s.job.is_null() || s.job["running"] == true || s.open;
    if !wanted || s.polled.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
        return;
    }
    s.polled = Some(Instant::now());
    w.ask("job", None, |w, r| {
        if let Ok(job) = r {
            took(w, job);
        }
    });
}

fn took(w: &mut Window, job: Value) {
    let s = &mut w.screens.servers;
    let ended = s.job["running"] == true && job["running"] != true;
    s.job = job.clone();
    if !ended {
        return;
    }
    let mine = std::mem::take(&mut s.mine);
    let (said, error, server) = (text(&job, "text"), text(&job, "error"), text(&job, "server"));
    w.say(if error.is_empty() { said } else { error });
    w.look_again();
    if mine && error.is_empty() && !server.is_empty() {
        w.screens.servers.open = false;
        w.open_server(server);
    }
}

fn start_job(w: &mut Window, url: &str, body: Value, install: bool) {
    w.ask(url, Some(body), move |w, r| match r {
        Ok(_) => {
            let s = &mut w.screens.servers;
            (s.job, s.polled, s.mine) = (json!({"running": true}), None, install);
            s.install = None;
        }
        Err((_, e)) => w.say(e),
    });
}

fn save(w: &mut Window, f: &Form) {
    let body = json!({"id": f.id, "dir": f.dir, "config": f.config, "profile": f.profile, "args": f.args});
    w.ask("servers", Some(body), |w, r| match r {
        Ok(v) => {
            (w.screens.servers.open, w.screens.servers.form) = (false, None);
            w.open_server(text(&v, "id"));
            w.look_again();
        }
        Err((_, e)) => w.say(e),
    });
}

fn remove(w: &mut Window, id: String, name: &str) {
    let lost = if id == w.server && !w.edits.is_empty() { " Your unsaved mod changes will be lost." } else { "" };
    w.confirm(format!("Remove {name} from this list? Its files stay, and it keeps running if it is on.{lost}"), "Remove", move |w| {
        w.ask("servers/forget", Some(json!({"id": id})), |w, r| {
            if let Err((_, e)) = r {
                w.say(e);
            }
            w.look_again();
        });
    });
}

pub fn draw(w: &mut Window) {
    watch(w);
    let mut s = std::mem::take(&mut w.screens.servers);
    let none = w.servers.is_empty();
    // Removing the last server is no first start; the welcome would move the buttons under the mouse.
    s.introduced |= !none;
    if !s.introduced && none && !w.looking && w.looked.is_some() && w.trouble.is_empty() {
        (s.introduced, s.open, s.first) = (true, true, true);
    }
    // A LAN game or a server showed up by itself; the window shows it, so get out of the way.
    if s.first && !none && s.job["running"] != true && s.form.as_ref().is_none_or(|f| f.dir.is_empty()) && s.install.is_none() {
        (s.first, s.open) = (false, false);
    }
    if s.open {
        let ctx = w.ctx.clone();
        let title = if s.first { "Welcome to Commander" } else { "Servers" };
        if screen(&ctx, title, 720.0, |ui| body(ui, w, &mut s)) {
            (s.open, s.first) = (false, false);
        }
    }
    w.screens.servers = s;
}

fn body(ui: &mut Ui, w: &mut Window, s: &mut State) {
    if w.servers.is_empty() {
        ui.label("Commander runs your Arma Reforger servers from this window. There is no server here yet. Pick one of three ways:");
        ui.label(dim("Add a server that is already installed on this computer. Install a new one. Or just host a LAN game from the game's own menu, and it opens here by itself."));
    }
    for server in w.servers.clone() {
        row(ui, w, s, &server);
    }
    job_box(ui, w, s);
    ui.add_space(8.0);
    let running = s.job["running"] == true;
    ui.horizontal(|ui| {
        if ui.add(button("Add a server")).clicked() {
            add_form(s, None);
        }
        if ui.add_enabled(!running, button("Install a new server")).clicked() {
            (s.form, s.focus) = (None, true);
            s.install = Some(("My Arma server".into(), text(&s.job, "folder").to_string()));
        }
    });
    install_form(ui, w, s, running);
    server_form(ui, w, s);
    ui.add_space(8.0);
    lan_games(ui, w, s);
}

fn row(ui: &mut Ui, w: &mut Window, s: &mut State, server: &Value) {
    let (id, lan) = (text(server, "id").to_string(), text(server, "id") == "lan");
    let name = if text(server, "name").is_empty() { "Config can't be read" } else { text(server, "name") };
    let running = server["running"] == true;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, LINE));
    ui.scope_builder(UiBuilder::new().id_salt(&id).max_rect(rect).layout(Layout::right_to_left(Align::Center)), |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 2.0);
        if !lan {
            if ui.add(danger_button("Remove")).clicked() {
                let called = if text(server, "name").is_empty() { text(server, "dir") } else { name };
                remove(w, id.clone(), called);
            }
            let can = !running && s.job["running"] != true;
            let why = if running { "Stop the server first" } else { "Get the newest version from Steam" };
            if ui.add_enabled(can, button("Update")).on_hover_text(why).on_disabled_hover_text(why).clicked() {
                start_job(w, &format!("job/update?server={id}"), json!({}), false);
            }
            if ui.add(button("Edit")).clicked() {
                add_form(s, Some(server));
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
            let path = if lan { "Hosted from the game on this computer" } else { text(server, "config") };
            ui.add(Label::new(RichText::new(path).font(mono(11.0)).color(DIM)).truncate());
        });
    });
}

fn job_box(ui: &mut Ui, w: &mut Window, s: &State) {
    let (running, said, error) = (s.job["running"] == true, text(&s.job, "text"), text(&s.job, "error"));
    if !running && said.is_empty() && error.is_empty() {
        return;
    }
    ui.add_space(8.0);
    let percent = s.job["percent"].as_f64().filter(|_| running);
    if !error.is_empty() {
        ui.label(RichText::new(error).color(BAD));
    } else {
        ui.label(percent.map_or(said.to_string(), |p| format!("{said} ({p:.0}%)")));
    }
    if running {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(danger_button("Cancel installation")).clicked() {
                    w.confirm("Cancel? What was downloaded is kept.", "Cancel installation", |w| {
                        w.ask("job/cancel", Some(json!({})), |w, r| {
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
fn field(ui: &mut Ui, name: &str, value: &mut String, hint: &str, note: &str, focus: Option<&mut bool>) -> bool {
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

fn install_form(ui: &mut Ui, w: &mut Window, s: &mut State, running: bool) {
    let Some((name, dir)) = &mut s.install else { return };
    ui.add_space(8.0);
    ui.label(dim("Downloads the Arma Reforger server from Steam, about 12 GB, without needing a Steam account. It isn't started by itself."));
    let mut go = field(ui, "Server name", name, "", "", Some(&mut s.focus));
    go |= field(ui, "Folder", dir, "", "An empty or new folder.", None);
    ui.add_space(6.0);
    let mut close = false;
    ui.horizontal(|ui| {
        go |= ui.add_enabled(!running, main_button("Install")).clicked();
        close = ui.add(button("Never mind")).clicked();
    });
    if go && !running {
        start_job(w, "job/install", json!({"name": name, "dir": dir}), true);
    }
    if close {
        s.install = None;
    }
}

fn server_form(ui: &mut Ui, w: &mut Window, s: &mut State) {
    let Some(f) = &mut s.form else { return };
    ui.add_space(8.0);
    ui.label(dim(if f.id.is_empty() {
        "The server must already be installed on this computer and have a config file. No server yet? Press Install a new server. Hosting from the game's menu instead? Just start hosting, and the LAN game opens here by itself.".to_string()
    } else {
        format!("Changing {}", f.name)
    }));
    let hint = if cfg!(windows) { r"C:\ReforgerServer" } else { "/home/you/reforger-server" };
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
        (w.screens.servers.install, w.screens.servers.mine) = (None, true);
        took(w, json!({"running": true, "text": "Downloading", "percent": 41.3, "error": "", "server": ""}));
        h.run_steps(5);
        h.get_by_label("Downloading (41%)");
        shot(&mut h, "installing");

        // It ends while the screen is closed.
        h.state_mut().screens.servers.open = false;
        took(h.state_mut(), json!({"running": false, "text": "The server is installed.", "percent": null, "error": "", "server": "new"}));
        assert_eq!(h.state().server, "new");
        fs::remove_dir_all(&dir).unwrap();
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
