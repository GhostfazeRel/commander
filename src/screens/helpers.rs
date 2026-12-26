//! Friends who control servers from their own Commander: invite them, pick their rights, remove them, see what they did.

use super::servers::field;
use crate::theme::*;
use crate::window::{Window, ago, list, text};
use commander::access::RIGHTS;
use eframe::egui::*;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(3);

#[derive(Default)]
pub struct State {
    open: bool,
    /// The computer they help on; empty for this one.
    machine: String,
    /// What "helpers" answered. Null until then.
    found: Value,
    polled: Option<Instant>,
    form: Option<Form>,
    /// A code that was just made. Only its owner's eyes see it, once.
    code: String,
    port: String,
    address: String,
    busy: bool,
    focus: bool,
}

struct Form {
    /// Empty for a new one.
    id: String,
    name: String,
    /// In the order of the servers and of RIGHTS.
    servers: Vec<(String, String, bool)>,
    rights: [bool; RIGHTS.len()],
}

pub fn open(w: &mut Window, machine: &str) {
    w.screens.helpers = State { open: true, machine: machine.into(), ..Default::default() };
}

fn url(machine: &str) -> String {
    if machine.is_empty() { "helpers".into() } else { format!("helpers?machine={machine}") }
}

fn took(s: &mut State, v: Value) {
    if s.found.is_null() {
        (s.port, s.address) = (v["port"].to_string(), text(&v, "address").to_string());
    }
    s.found = v;
}

fn watch(w: &mut Window, s: &mut State) {
    if s.polled.is_some_and(|t| t.elapsed() < EVERY) {
        return;
    }
    s.polled = Some(Instant::now());
    let machine = s.machine.clone();
    w.ask_any(&url(&machine), None, move |w, r| {
        let s = &mut w.screens.helpers;
        if s.machine != machine {
            return;
        }
        match r {
            Ok(v) => took(s, v),
            Err((_, e)) if s.found.is_null() && s.open => {
                s.open = false;
                w.say(e);
            }
            Err(_) => {}
        }
    });
}

fn change(w: &mut Window, s: &mut State, body: Value, done: impl FnOnce(&mut Window, Value) + Send + 'static) {
    s.busy = true;
    w.ask_any(&url(&s.machine), Some(body), move |w, r| {
        let s = &mut w.screens.helpers;
        (s.busy, s.polled) = (false, None);
        match r {
            Ok(v) => done(w, v),
            Err((_, e)) => w.say(e),
        }
    });
}

fn find_address(w: &mut Window, s: &mut State) {
    change(w, s, json!({"action": "address"}), |w, v| w.screens.helpers.address = text(&v, "address").into());
}

pub fn draw(w: &mut Window) {
    if !w.screens.helpers.open {
        return;
    }
    let mut s = std::mem::take(&mut w.screens.helpers);
    watch(w, &mut s);
    let name = w.screens.servers.machines.iter().find(|m| text(m, "id") == s.machine).map_or("this computer", |m| text(m, "name"));
    let title = format!("Helpers on {name}");
    let ctx = w.ctx.clone();
    if screen(&ctx, &title, 720.0, |ui| body(ui, w, &mut s)) {
        s = State::default();
        super::servers::open(w); // where it came from
    }
    w.screens.helpers = s;
}

fn body(ui: &mut Ui, w: &mut Window, s: &mut State) {
    ui.label(dim("A helper uses their own Commander, and can only do what you tick, on the servers you pick. Folders, start options, installing, automation and other helpers always stay yours."));
    if s.found.is_null() {
        ui.label(dim("Loading…"));
        return;
    }
    ui.add_space(6.0);
    let found = s.found.clone();
    if found["always"] != true {
        share(ui, w, s, &found);
    }
    let open = found["open"] == true;
    if !s.code.is_empty() {
        code(ui, w, s);
    } else if s.form.is_some() {
        form(ui, w, s);
    } else if open && ui.add_enabled(!list(&found["servers"]).is_empty(), main_button("Invite a helper")).on_disabled_hover_text("Add a server first").clicked() {
        s.form = Some(Form { id: String::new(), name: String::new(), servers: servers(&found, &Value::Null), rights: rights(&json!(["see"])) });
        s.focus = true;
        if s.address.is_empty() {
            // Over the internet it is the address that we use ourselves. At home it has to be found.
            match w.screens.servers.machines.iter().find(|m| text(m, "id") == s.machine) {
                Some(m) => s.address = text(m, "host").into(),
                None => find_address(w, s),
            }
        }
    }
    let (people, invites) = (list(&found["helpers"]), list(&found["invites"]));
    if !people.is_empty() || !invites.is_empty() {
        ui.add_space(14.0);
        ui.label(label("Who can connect"));
    }
    for p in people {
        person(ui, w, s, &found, p);
    }
    for i in invites {
        let hours = i["until"].as_f64().map_or(0.0, |t| (t - now()) / 3600.0).max(0.0).ceil();
        entry(ui, text(i, "id"), text(i, "name"), &format!("Invited, the code works for {hours:.0} more hours"), DIM, |ui| {
            if ui.add_enabled(!s.busy, danger_button("Take back")).clicked() {
                change(w, s, json!({"action": "remove", "id": i["id"]}), |w, _| w.say("That code doesn't work any more."));
            }
        });
    }
    let activity = list(&found["activity"]);
    if !activity.is_empty() {
        ui.add_space(14.0);
        ui.label(label("Who did what"));
        for (i, a) in activity.iter().enumerate() {
            ui.push_id(("activity", i), |ui| {
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(ago(a["time"].as_f64().unwrap_or(0.0))).font(mono(11.0)).color(DIM));
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(Label::new(format!("{} · {}", text(a, "who"), text(a, "what"))).truncate()));
                    });
                });
            });
        }
    }
}

fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

fn servers(found: &Value, picked: &Value) -> Vec<(String, String, bool)> {
    let all = list(&found["servers"]);
    all.iter().map(|s| (text(s, "id").into(), text(s, "name").into(), list(picked).contains(&s["id"]) || picked.is_null() && all.len() == 1)).collect()
}

fn rights(picked: &Value) -> [bool; RIGHTS.len()] {
    RIGHTS.map(|r| list(picked).iter().any(|p| p == r.0))
}

/// At home: whether other computers can connect at all.
fn share(ui: &mut Ui, w: &mut Window, s: &mut State, found: &Value) {
    let mut on = found["share"] == true;
    ui.horizontal(|ui| {
        ui.set_min_height(28.0);
        let changed = ui.add_enabled_ui(!s.busy, |ui| switch(ui, &mut on, "Share servers on this computer").changed()).inner;
        ui.label("Share servers on this computer");
        if changed {
            let port = s.port.trim().parse::<u64>().unwrap_or(0);
            change(w, s, json!({"action": "share", "on": on, "port": port}), move |w, _| {
                if on && w.screens.helpers.address.is_empty() {
                    let mut s = std::mem::take(&mut w.screens.helpers);
                    find_address(w, &mut s);
                    w.screens.helpers = s;
                }
            });
        }
        if on && found["open"] != true && !s.busy {
            ui.label(RichText::new("Not listening. The port is used by another program; turn it off and on, or pick another port.").color(BAD).size(12.5));
        }
    });
    let windows = if cfg!(windows) { " If Windows asks, allow Commander on private and public networks." } else { "" };
    ui.label(dim(format!("This computer has to be on, and TCP port {} has to be forwarded to it in your router, next to the one for players.{windows} Only people with a code from you can connect, and everything is encrypted. Some internet providers don't give you an address of your own; then it can't work from outside your home.", s.port)));
    if !on {
        field(ui, "Port", &mut s.port, "8792", "", None);
        s.port.retain(|c| c.is_ascii_digit());
    }
    ui.add_space(8.0);
}

/// The new code, to be sent to the helper.
fn code(ui: &mut Ui, w: &mut Window, s: &mut State) {
    ui.label(label_in("Send this code to your helper", MINT));
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add(main_button("Copy code")).clicked() {
                ui.ctx().copy_text(s.code.clone());
                w.say("Copied.");
            }
            let shown = ui.add(TextEdit::singleline(&mut s.code.as_str()).margin(Margin::symmetric(12, 9)).font(mono(12.0)).desired_width(ui.available_width()));
            shown.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Code for your helper"));
        });
    });
    ui.label(dim("They install Commander, open Servers > Add a cloud server and paste it. It works once, for 24 hours, for whoever has it, so send it privately. It isn't shown again."));
    if ui.add(button("Done")).clicked() {
        s.code.clear();
    }
}

fn form(ui: &mut Ui, w: &mut Window, s: &mut State) {
    let Some(f) = &mut s.form else { return };
    let new = f.id.is_empty();
    ui.label(label(&if new { "Invite a helper".to_string() } else { format!("Rights of {}", f.name) }));
    if new {
        field(ui, "Name", &mut f.name, "Greg", "", Some(&mut s.focus));
        field(ui, "Address they connect to", &mut s.address, if s.busy { "Looking for it…" } else { "203.0.113.7" }, "Your address on the internet, or a name for it. For someone in your own home, this computer's local address.", None);
    }
    ui.add_space(6.0);
    ui.label(dim("Servers"));
    for (_, name, on) in &mut f.servers {
        super::settings::toggle(ui, on, if name.is_empty() { "Server without a name" } else { name });
    }
    ui.add_space(6.0);
    ui.label(dim("Rights"));
    for (i, (_, name, about)) in RIGHTS.iter().enumerate() {
        if i == 0 {
            ui.label(dim(format!("{name} is always on: {}", about.to_lowercase())));
            continue;
        }
        ui.horizontal(|ui| {
            super::settings::toggle(ui, &mut f.rights[i], name);
            ui.add(Label::new(dim(*about)).truncate());
        });
    }
    ui.add_space(8.0);
    let (mut go, mut close) = (false, false);
    ui.horizontal(|ui| {
        go = ui.add_enabled(!s.busy, main_button(if new { "Make a code" } else { "Save rights" })).clicked();
        close = ui.add(button("Never mind")).clicked();
    });
    if go {
        let servers: Vec<_> = f.servers.iter().filter(|s| s.2).map(|s| &s.0).collect();
        let rights: Vec<_> = RIGHTS.iter().zip(f.rights).filter(|r| r.1).map(|r| r.0.0).collect();
        let body = json!({"action": if new { "invite" } else { "change" }, "id": f.id, "name": f.name, "address": s.address, "servers": servers, "rights": rights});
        change(w, s, body, |w, v| {
            let s = &mut w.screens.helpers;
            (s.form, s.code) = (None, text(&v, "code").to_string());
        });
    }
    if close {
        s.form = None;
    }
}

/// A line with a name, what to know about it, and buttons.
fn entry(ui: &mut Ui, id: &str, name: &str, about: &str, color: Color32, buttons: impl FnOnce(&mut Ui)) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.top(), Stroke::new(1.0, LINE));
    ui.scope_builder(UiBuilder::new().id_salt(id).max_rect(rect).layout(Layout::right_to_left(Align::Center)), |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 2.0);
        buttons(ui);
        ui.with_layout(Layout::top_down(Align::Min), |ui| {
            ui.add_space(8.0);
            ui.add(Label::new(name).truncate());
            ui.add(Label::new(RichText::new(about).size(12.0).color(color)).truncate());
        });
    });
}

fn person(ui: &mut Ui, w: &mut Window, s: &mut State, found: &Value, p: &Value) {
    let owner = p["owner"] == true;
    let connected = match p["ago"].as_u64() {
        _ if p["connected"] == true => "connected now".to_string(),
        Some(seconds) => format!("last seen {}", ago(now() - seconds as f64).to_lowercase()),
        None => "not seen since Commander started here".into(),
    };
    let names: Vec<_> = list(&found["servers"]).iter().filter(|v| list(&p["servers"]).contains(&v["id"])).map(|v| text(v, "name")).collect();
    let can: Vec<_> = RIGHTS.iter().filter(|r| list(&p["rights"]).iter().any(|x| x == r.0)).map(|r| r.1).collect();
    let what = if owner { "owner's PC, can do everything".into() } else { format!("{} · {}", if names.is_empty() { "no server".into() } else { names.join(", ") }, can.join(", ")) };
    let color = if p["connected"] == true { MINT } else { DIM };
    entry(ui, text(p, "id"), text(p, "name"), &format!("{connected} · {what}"), color, |ui| {
        if ui.add_enabled(!s.busy, danger_button("Remove")).clicked() {
            let (body, machine) = (json!({"action": "remove", "id": p["id"]}), s.machine.clone());
            let ask = if owner { "Remove this owner's PC? If it is the one you use now, you need a new code from commander-server to get back in.".to_string() } else { format!("Remove {}? They are locked out at once.", text(p, "name")) };
            w.confirm(ask, "Remove", move |w| {
                let mut s = std::mem::take(&mut w.screens.helpers);
                if s.machine == machine {
                    change(w, &mut s, body, |w, _| w.say("Removed."));
                }
                w.screens.helpers = s;
            });
        }
        if !owner && ui.add(button("Change")).clicked() {
            s.code.clear();
            s.form = Some(Form { id: text(p, "id").into(), name: text(p, "name").into(), servers: servers(found, &p["servers"]), rights: rights(&p["rights"]) });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::tests::{shot, until, window};
    use commander::link::{Code, Machine};
    use egui_kittest::kittest::Queryable;

    #[test]
    fn a_helper_is_invited_changed_and_removed() {
        let (mut h, dir) = window("helpers");
        h.get_by_label("Servers").click();
        h.run_steps(5);
        h.get_by_label("Helpers").click();
        until(&mut h, |w| !w.screens.helpers.found.is_null());
        h.run_steps(20);
        assert!(h.query_by_label("Invite a helper").is_none(), "sharing is off at first");
        shot(&mut h, "helpers-off");
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let s = &mut h.state_mut().screens.helpers;
        (s.port, s.address) = (free.to_string(), "127.0.0.1".into());
        h.get_by_role_and_label(Role::Switch, "Share servers on this computer").click();
        until(&mut h, |w| w.screens.helpers.found["open"] == true);
        h.get_by_label("Invite a helper").click();
        h.run_steps(20);
        h.state_mut().screens.helpers.form.as_mut().unwrap().name = "Greg".into();
        h.get_by_role_and_label(Role::Switch, "Players").click();
        h.run_steps(5);
        shot(&mut h, "helpers-invite");
        h.get_by_label("Make a code").scroll_to_me();
        h.run_steps(10);
        h.get_by_label("Make a code").click();
        until(&mut h, |w| !w.screens.helpers.code.is_empty());
        h.run_steps(10);
        shot(&mut h, "helpers-code");
        let code = Code::parse(&h.state().screens.helpers.code).unwrap();
        assert_eq!((code.host.as_str(), code.port), ("127.0.0.1", free));
        let greg = Machine::pair(&code).unwrap();
        assert_eq!(greg.ask(&json!({"path": "servers"})).unwrap()["rights"], json!(["see", "players"]));
        h.get_by_label("Done").click();
        until(&mut h, |w| w.screens.helpers.found["helpers"][0]["connected"] == true);
        h.run_steps(10);
        shot(&mut h, "helpers-list");
        h.get_by_label("Change").click();
        h.run_steps(20);
        h.get_by_role_and_label(Role::Switch, "Mods").click();
        h.run_steps(5);
        h.get_by_label("Save rights").scroll_to_me();
        h.run_steps(10);
        h.get_by_label("Save rights").click();
        until(&mut h, |w| list(&w.screens.helpers.found["helpers"][0]["rights"]).len() == 3);
        h.get_by_label("Remove").click();
        h.run_steps(5);
        h.get_by_label("Remove Greg? They are locked out at once.");
        h.get_all_by_label("Remove").last().unwrap().click();
        until(&mut h, |w| list(&w.screens.helpers.found["helpers"]).is_empty());
        assert_eq!(greg.ask(&json!({"path": "servers"})).unwrap_err().0, 403);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
