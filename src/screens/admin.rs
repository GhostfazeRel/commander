//! Players online, kick, ban, unban, and the player history.

use crate::server::Res;
use crate::theme::*;
use crate::window::{Window, list, plural, text};
use eframe::egui::collapsing_header::{CollapsingState, paint_default_icon};
use eframe::egui::*;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(5);
const LENGTHS: [(u64, &str); 4] = [(3600, "1 hour"), (86400, "1 day"), (604_800, "7 days"), (0, "Permanent")];

#[derive(Default)]
pub struct State {
    open: bool,
    /// The last answer about who is online; None until there is one.
    players: Option<Result<Vec<Value>, String>>,
    asked: Option<Instant>,
    asking: bool,
    /// The mouse was on the player list in the last frame.
    under_mouse: bool,
    length: usize,
    reason: String,
    enabling: bool,
    bans: Vec<String>,
    loading_bans: bool,
    /// Players and the number of runs they are from.
    history: Option<(Vec<Value>, usize)>,
    loading_history: bool,
    find: String,
}

pub fn open(w: &mut Window) {
    let s = &mut w.screens.admin;
    (s.open, s.asked) = (true, None);
}

pub fn draw(w: &mut Window) {
    if !w.screens.admin.open {
        return;
    }
    let mut s = std::mem::take(&mut w.screens.admin);
    let (admin, running) = (w.state["admin"] == true, w.state["running"] == true);
    if !(admin && running) {
        (s.players, s.asked, s.under_mouse) = (None, None, false);
    } else if !s.asking && !s.under_mouse && s.asked.is_none_or(|t| t.elapsed() >= EVERY) {
        (s.asking, s.asked) = (true, Some(Instant::now()));
        w.ask("admin", Some(json!({"action": "players"})), |w, r| {
            let s = &mut w.screens.admin;
            s.asking = false;
            s.players = Some(r.map(|v| list(&v["players"]).to_vec()).map_err(|e| e.1));
        });
    }
    let ctx = w.ctx.clone();
    let close = screen(&ctx, "Admin", 720.0, |ui| {
        if admin {
            draw_admin(ui, w, &mut s, running);
        } else if !w.owner() {
            ui.label("The owner of this server hasn't turned on admin controls yet. Without them players can't be listed, kicked or banned.");
        } else {
            ui.label("Admin controls let this panel list, kick and ban players. Turning them on adds remote admin to the server config, with a random password, reachable only from the computer it runs on. A backup is made first.");
            ui.add_space(8.0);
            if ui.add_enabled(!s.enabling, main_button("Turn on admin controls")).clicked() {
                enable(w, &mut s);
            }
        }
        draw_history(ui, w, &mut s, admin && running);
    });
    s.open = !close;
    w.screens.admin = s;
}

fn enable(w: &mut Window, s: &mut State) {
    if !w.edits.is_empty() {
        return w.say("Save or discard your mod changes first.");
    }
    s.enabling = true;
    w.ask("admin/enable", Some(json!({})), |w, r| {
        w.screens.admin.enabling = false;
        match r {
            Ok(_) => {
                w.say(if w.state["running"] == true { "Turned on. Restart the server to use it." } else { "Turned on. It works the next time the server starts." });
                w.load_config();
                w.look_again();
            }
            Err((_, e)) => w.say(e),
        }
    });
}

fn draw_admin(ui: &mut Ui, w: &mut Window, s: &mut State, running: bool) {
    let note = match &s.players {
        _ if !running && w.server == "lan" => "The game stopped hosting.",
        _ if !running => "The server is stopped. Start it to see who is online.",
        Some(Err(e)) => e,
        Some(Ok(p)) if p.is_empty() => "Nobody is online.",
        Some(Ok(_)) => "",
        None => "Asking who is online…",
    };
    if !note.is_empty() {
        ui.label(dim(note));
    }
    let players = s.players.as_ref().and_then(|p| p.as_ref().ok()).cloned().unwrap_or_default();
    let shown = ui.vertical(|ui| {
        for p in &players {
            let (uid, name) = (text(p, "uid"), text(p, "name"));
            // Ids go by player, so a click can't land on someone who moved into the row.
            ui.scope_builder(UiBuilder::new().scope_id(Id::unique("player").with(uid)), |ui| {
                line(ui);
                Sides::new().shrink_left().truncate().show(
                    ui,
                    |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.add(Label::new(name).truncate());
                            ui.add(Label::new(RichText::new(uid).font(mono(11.0)).color(DIM)).truncate());
                        });
                    },
                    |ui| {
                        if named(ui, true, danger_button("Ban"), format!("Ban {name}")).clicked() {
                            ban(w, s, uid, name);
                        }
                        if named(ui, true, button("Kick"), format!("Kick {name}")).clicked() {
                            let (uid, name) = (uid.to_string(), name.to_string());
                            w.confirm(format!("Kick {name}? They can join again."), "Kick", move |w| punish(w, name, json!({"action": "kick", "uid": uid})));
                        }
                    },
                );
            });
        }
    });
    // shortcut: no refresh while the mouse rests on the list, so it can't move under a click.
    s.under_mouse = !players.is_empty() && ui.rect_contains_pointer(shown.response.rect);

    if !players.is_empty() || (s.history.is_some() && running) {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.set_min_height(36.0);
            let name = ui.label(dim("Ban length")).id;
            ComboBox::from_id_salt("ban length")
                .selected_text(LENGTHS[s.length].1)
                .show_ui(ui, |ui| {
                    for (i, (_, words)) in LENGTHS.iter().enumerate() {
                        ui.selectable_value(&mut s.length, i, *words);
                    }
                })
                .response
                .labelled_by(name);
            let field = ui.add(input(&mut s.reason, "Ban reason (optional)").char_limit(100).desired_width(ui.available_width()));
            field.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Ban reason"));
        });
    }

    ui.add_space(14.0);
    ui.horizontal(|ui| {
        ui.set_min_height(36.0);
        ui.label(label("Bans"));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add_enabled(running && !s.loading_bans, button("Show bans")).clicked() {
                s.loading_bans = true;
                show_bans(w);
            }
        });
    });
    for row in &s.bans {
        ui.scope_builder(UiBuilder::new().scope_id(Id::unique("ban").with(row)), |ui| {
            line(ui);
            let uid = uid_in(row);
            Sides::new().shrink_left().wrap().show(
                ui,
                |ui| ui.label(RichText::new(row).font(mono(11.0)).color(DIM)),
                |ui| {
                    let Some(uid) = uid else { return };
                    let known = s.history.iter().flat_map(|h| &h.0).find(|p| text(p, "uid") == uid).map(|p| text(p, "name"));
                    let who = known.unwrap_or(row).to_string();
                    if named(ui, true, button("Unban"), format!("Unban {who}")).clicked() {
                        let uid = uid.to_string();
                        w.confirm(format!("Unban {who}? They can join again."), "Unban", move |w| {
                            w.ask("admin", Some(json!({"action": "unban", "uid": uid})), |w, r| {
                                say_answer(w, "", r);
                                show_bans(w);
                            });
                        });
                    }
                },
            );
        });
    }
}

fn draw_history(ui: &mut Ui, w: &mut Window, s: &mut State, can_ban: bool) {
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        ui.set_min_height(36.0);
        ui.label(label("Player history"));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let word = if s.history.is_some() { "Refresh" } else { "Show history" };
            if ui.add_enabled(!s.loading_history, button(word)).clicked() {
                s.loading_history = true;
                w.ask("history", None, |w, r| {
                    w.screens.admin.loading_history = false;
                    match r {
                        Ok(v) => w.screens.admin.history = Some((list(&v["players"]).to_vec(), v["runs"].as_u64().unwrap_or(0) as usize)),
                        Err((_, e)) => w.say(e),
                    }
                });
            }
            if s.history.as_ref().is_some_and(|h| h.0.len() >= 6) {
                let field = ui.add(input(&mut s.find, "Find a player").desired_width(220.0));
                field.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Find a player"));
            }
        });
    });
    let Some((people, runs)) = &s.history else { return };
    ui.label(dim(if people.is_empty() {
        "Nobody in the logs yet.".into()
    } else {
        format!("{} in the last {}, from the server's logs.", plural(people.len(), "player"), plural(*runs, "run"))
    }));
    let q = s.find.to_lowercase();
    let hits: Vec<Value> = people.iter().filter(|p| format!("{} {}", text(p, "name"), text(p, "uid")).to_lowercase().contains(&q)).take(200).cloned().collect();
    for p in &hits {
        let (uid, name) = (text(p, "uid"), text(p, "name"));
        let who = if uid.is_empty() { name } else { uid };
        ui.scope_builder(UiBuilder::new().scope_id(Id::unique("history").with(who)), |ui| {
            line(ui);
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                if !uid.is_empty() {
                    let r = named(ui, can_ban, danger_button("Ban"), format!("Ban {name}"));
                    if r.on_disabled_hover_text("Needs a running server with admin controls on").clicked() {
                        ban(w, s, uid, name);
                    }
                }
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
                    let came = if p["online"] == true { "Online now".to_string() } else { format!("Last came {}", text(p, "last")) };
                    let summary = format!("{came} · {} · {} in total", plural(p["count"].as_u64().unwrap_or(0) as usize, "visit"), long(&p["seconds"]));
                    let mut visits = CollapsingState::load_with_default_open(ui.ctx(), ui.make_persistent_id("visits"), false);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let arrow = visits.show_toggle_button(ui, paint_default_icon);
                        arrow.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Visits of {name}")));
                        if ui.add(Label::new(name).truncate().selectable(false).sense(Sense::click())).clicked() {
                            visits.toggle(ui);
                        }
                    });
                    ui.label(dim(summary));
                    visits.show_body_unindented(ui, |ui| {
                        ui.label(RichText::new(if uid.is_empty() { "The log has no ID for this player" } else { uid }).font(mono(11.0)).color(DIM));
                        for v in list(&p["visits"]) {
                            ui.label(dim(format!("{}, {}", text(v, "from"), long(&v["seconds"]))));
                        }
                    });
                });
            });
        });
    }
}

fn line(ui: &mut Ui) {
    ui.add_space(2.0);
    let top = ui.cursor().top();
    ui.painter().hline(ui.max_rect().x_range(), top, Stroke::new(1.0, LINE));
    ui.add_space(4.0);
}

/// A button that screen readers can tell from the same one in the next row.
fn named(ui: &mut Ui, enabled: bool, b: Button<'_>, name: String) -> Response {
    let r = ui.add_enabled(enabled, b);
    r.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, &name));
    r
}

fn ban(w: &mut Window, s: &State, uid: &str, name: &str) {
    let (seconds, time) = LENGTHS[s.length];
    let body = json!({"action": "ban", "uid": uid, "seconds": seconds, "reason": s.reason});
    let name = name.to_string();
    w.confirm(format!("Ban {name} ({})?", time.to_lowercase()), "Ban", move |w| punish(w, name, body));
}

fn say_answer(w: &mut Window, who: &str, r: Res<Value>) {
    match r {
        Ok(v) => w.say(format!("{who}{}", text(&v, "answer"))),
        Err((_, e)) => w.say(e),
    }
}

fn punish(w: &mut Window, name: String, body: Value) {
    w.ask("admin", Some(body), move |w, r| {
        say_answer(w, &format!("{name}: "), r);
        w.screens.admin.asked = None;
        w.screens.admin.under_mouse = false;
    });
}

fn show_bans(w: &mut Window) {
    w.ask("admin", Some(json!({"action": "bans"})), |w, r| {
        w.screens.admin.loading_bans = false;
        match r {
            Ok(v) => w.screens.admin.bans = text(&v, "answer").lines().filter(|l| !l.trim().is_empty()).map(String::from).collect(),
            Err((_, e)) => w.say(e),
        }
    });
}

/// The player id in a line of the ban list.
fn uid_in(line: &str) -> Option<&str> {
    line.split(|c: char| !(c.is_ascii_hexdigit() || c == '-')).find(|t| t.len() == 36 && t.split('-').map(str::len).eq([8, 4, 4, 4, 12]))
}

fn long(seconds: &Value) -> String {
    let s = seconds.as_i64().unwrap_or(0);
    if s >= 3600 { format!("{} h {} min", s / 3600, s / 60 % 60) } else { format!("{} min", s / 60) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::tests::{shot, until, window};
    use egui_kittest::kittest::Queryable;
    use std::fs;

    const UID: &str = "0a1b2c3d-1111-2222-3333-444455556666";

    #[test]
    fn turns_admin_on_and_bans_from_history() {
        let (mut h, dir) = window("admin");
        let log = format!(
            "18:30:01.000  NETWORK      : ### Connecting player: connectionID=1, Name=Greg\n\
             18:30:02.000  BACKEND      : Authenticated player: rplIdentity=0x00000001 identityId={UID} name=Greg\n\
             19:45:00.000  NETWORK      : Player disconnected: connectionID=1\n"
        );
        fs::write(dir.join("profile/logs/logs_2026-12-24_18-30-00/console.log"), log).unwrap();
        open(h.state_mut());
        h.run_steps(5);
        shot(&mut h, "admin-off");
        h.get_by_label("Turn on admin controls").click();
        until(&mut h, |w| w.state["admin"] == true);
        assert!(fs::read_to_string(dir.join("config.json")).unwrap().contains("\"rcon\""));
        h.get_by_label("The server is stopped. Start it to see who is online.");
        h.get_by_label("Show history").click();
        until(&mut h, |w| w.screens.admin.history.is_some());
        h.get_by_label("1 player in the last 2 runs, from the server's logs.");
        h.get_by_label("Greg").click();
        h.run_steps(20);
        h.get_by_label(UID);
        shot(&mut h, "admin-history");
        // Stopped, so Ban can't be pressed.
        h.get_by_label("Ban Greg").click();
        h.run_steps(5);
        assert!(h.query_by_label("Cancel").is_none());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_click_hits_the_player_it_was_drawn_on() {
        let (mut h, dir) = window("admin-players");
        let p = |uid: &str, name: &str| json!({"uid": uid, "name": name});
        let other = "ffffffff-1111-2222-3333-444455556666";
        let long = "A player with a name so long that it can never fit beside the two buttons of the row, not even in a wide window like this one";
        let w = h.state_mut();
        w.looking = true; // no more looks, so our values stay
        w.state = json!({"running": true, "admin": true, "players": []});
        open(w);
        let s = &mut w.screens.admin;
        (s.asking, s.players) = (true, Some(Ok(vec![p(UID, "Greg"), p(other, long), p("c", "Two Words")])));
        s.bans = vec![format!("{UID} ; banned for 1 day ; team killing")];
        s.history = Some((vec![json!({"uid": UID, "name": "Greg", "online": true, "count": 3, "seconds": 7300, "visits": []})], 4));
        h.run_steps(10);
        shot(&mut h, "admin-players");
        h.set_size(vec2(1060.0, 640.0));
        h.run_steps(10);
        shot(&mut h, "admin-small");

        // The list changes between seeing it and the click arriving.
        h.get_by_role_and_label(Role::Button, "Kick Two Words").click();
        h.state_mut().screens.admin.players = Some(Ok(vec![p("c", "Two Words"), p(UID, "Greg")]));
        h.run_steps(5);
        for wrong in ["Kick Greg? They can join again.", "Kick A player"] {
            assert!(h.query_by_label(wrong).is_none());
        }
        if h.query_by_label("Cancel").is_some() {
            h.get_by_label("Kick Two Words? They can join again.");
            h.get_by_label("Cancel").click();
            h.run_steps(5);
        }
        h.get_by_role_and_label(Role::Button, "Unban Greg").click();
        h.run_steps(5);
        h.get_by_label("Unban Greg? They can join again.");
        h.get_by_label("Cancel").click();
        h.run_steps(5);
        h.get_all_by_label("Ban Greg").next().unwrap().click();
        h.run_steps(5);
        h.get_by_label("Ban Greg (1 hour)?");
        shot(&mut h, "admin-question");
        h.state_mut().screens.admin.asked = Some(Instant::now());
        h.get_by_role_and_label(Role::Button, "Ban").click();
        // The server here is stopped, so the answer says that; it arriving shows the ban was sent.
        until(&mut h, |w| w.screens.admin.asked.is_none());
        h.get_by_label("The server is not running.");
        assert_eq!((uid_in("x 1234 ; y"), uid_in(&format!("id={UID};"))), (None, Some(UID)));
        fs::remove_dir_all(&dir).unwrap();
    }
}
