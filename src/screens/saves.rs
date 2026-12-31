//! The server's save games: start from an older one, back them up, put a backup back.

use crate::theme::*;
use crate::window::{Window, ago, list, text};
use eframe::egui::*;
use serde_json::{Value, json};

#[derive(Default)]
pub struct State {
    /// What "saves" answered. None while the screen is closed.
    found: Option<Value>,
    /// A copy is being made or put back.
    busy: bool,
}

pub fn open(w: &mut Window) {
    w.ask("saves", None, |w, r| match r {
        Ok(v) => w.screens.saves = State { found: Some(v), busy: false },
        Err((_, e)) => w.say(e),
    });
}

/// Ask for a change, say how it went and show the list again.
fn change(w: &mut Window, action: &'static str, id: String, done: &'static str) {
    w.screens.saves.busy = true;
    w.ask("saves", Some(json!({"action": action, "id": id})), move |w, r| {
        w.screens.saves.busy = false;
        match r {
            Ok(_) => {
                w.say(done);
                w.look_again();
                if action == "start" { w.screens.saves.found = None } else { open(w) }
            }
            Err((_, e)) => w.say(e),
        }
    });
}

fn size(bytes: u64) -> String {
    if bytes >= 1_000_000 { format!("{:.1} MB", bytes as f64 / 1e6) } else { format!("{} KB", bytes.div_ceil(1000)) }
}

/// The scenario, and which save of it.
fn title(s: &Value) -> String {
    let playthrough = s["playthrough"].as_u64().filter(|n| *n > 0).map_or(String::new(), |n| format!(", playthrough {}", n + 1));
    let number = s["number"].as_u64().map_or(String::new(), |n| format!(" · save {n}"));
    format!("{}{number}{playthrough}", text(s, "scenario"))
}

/// One save or backup, with its buttons from right to left.
fn row(ui: &mut Ui, s: &Value, about: String, buttons: impl FnOnce(&mut Ui)) {
    ui.separator();
    ui.push_id(text(s, "id"), |ui| {
        ui.horizontal(|ui| {
            ui.set_min_height(40.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                buttons(ui);
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.add(Label::new(title(s)).truncate());
                    ui.add(Label::new(dim(about)).truncate());
                });
            });
        });
    });
}

pub fn draw(w: &mut Window) {
    let Some(found) = w.screens.saves.found.clone() else { return };
    let (on, busy, owner) = (w.state["running"] == true, w.screens.saves.busy, w.owner());
    let when = |s: &Value, key: &str| ago(s[key].as_f64().unwrap_or(0.0));
    let ctx = w.ctx.clone();
    let close = screen(&ctx, "Save games", 720.0, |ui| {
        ui.label(dim("The game saves by itself while the server runs, and deletes old saves after a while. A backup stays until you delete it."));
        ui.add_space(6.0);
        let saves = list(&found["saves"]);
        if saves.is_empty() {
            ui.label(dim("No saves yet. They appear once a scenario that supports saving has run."));
        }
        for s in saves {
            row(ui, s, format!("{} · {}", when(s, "time"), size(s["size"].as_u64().unwrap_or(0))), |ui| {
                let id = text(s, "id").to_string();
                let current = s["current"] == true;
                let why = if on { "Stop the server first" } else { "Pick this save's scenario in Settings first" };
                if ui.add_enabled(!on && !busy && current, button("Start from here")).on_disabled_hover_text(why).clicked() {
                    let ask = format!("Start the server from {}? This is only for this one start. Later starts and restarts work as usual.", title(s));
                    w.confirm(ask, "Start", |w| change(w, "start", id, "Starting from that save."));
                } else if ui.add_enabled(!busy, button("Back up")).clicked() {
                    change(w, "backup", id, "Backed up.");
                }
            });
        }
        ui.add_space(14.0);
        ui.label(label("Backups"));
        let backups = list(&found["backups"]);
        if backups.is_empty() {
            ui.label(dim("None yet."));
        }
        for b in backups {
            row(ui, b, format!("Saved {} · {} {}", when(b, "time").to_lowercase(), if b["auto"] == true { "automatic backup" } else { "backed up" }, when(b, "made").to_lowercase()), |ui| {
                let id = text(b, "id").to_string();
                if owner && ui.add_enabled(!busy, danger_button("Delete")).clicked() {
                    let id = id.clone();
                    w.confirm(format!("Delete the backup of {}? This can't be undone.", title(b)), "Delete", |w| change(w, "delete", id, "Backup deleted."));
                }
                if ui.add_enabled(!on && !busy, button("Put back")).on_disabled_hover_text("Stop the server first").clicked() {
                    let ask = format!("Put {} back? If the server still has this save, that one is backed up first.", title(b));
                    w.confirm(ask, "Put back", |w| change(w, "restore", id, "Put back. You can start from it now."));
                }
            });
        }
    });
    if close {
        w.screens.saves.found = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::tests::{shot, until, window};
    use egui_kittest::kittest::Queryable;
    use std::fs;

    #[test]
    fn a_save_is_backed_up_and_put_back() {
        let (mut h, dir) = window("saves");
        let game = dir.join("profile/profile/.save/game/59AD59368755F41A-Eden/playthrough000");
        for (n, scenario) in [(6, "{59AD59368755F41A}Missions/21_GM_Eden.conf"), (7, "{59AD59368755F41A}Missions/21_GM_Eden.conf"), (3, "{0123456789ABCDEF}Missions/Conflict_with_a_very_long_name_that_goes_on_and_on_and_never_seems_to_end.conf")] {
            let save = game.join(format!("savepoint{n:03}"));
            fs::create_dir_all(save.join("WorldState")).unwrap();
            fs::write(save.join("WorldState/world.bin"), "x".repeat(26_000)).unwrap();
            fs::write(save.join("meta-info.json"), json!({"m_Id": format!("id-{n}"), "m_iSavedAtUnix": 1795894555 + n, "m_sMissionResource": scenario}).to_string()).unwrap();
        }
        h.get_by_label("Saves").click();
        until(&mut h, |w| w.screens.saves.found.is_some());
        assert_eq!(h.query_all_by_label("Back up").count(), 3);
        h.query_all_by_label("Back up").next().unwrap().click();
        until(&mut h, |w| w.screens.saves.found.as_ref().is_some_and(|f| list(&f["backups"]).len() == 1));
        shot(&mut h, "saves");
        fs::remove_dir_all(game.join("savepoint007")).unwrap(); // as the game does with old saves
        h.get_by_label("Put back").click();
        h.run_steps(5);
        shot(&mut h, "saves-question");
        h.query_all_by_label("Put back").last().unwrap().click();
        until(&mut h, |w| !w.screens.saves.busy);
        assert_eq!(fs::read(game.join("savepoint007/WorldState/world.bin")).unwrap().len(), 26_000);
        h.set_size(vec2(1060.0, 640.0));
        h.run_steps(5);
        shot(&mut h, "saves-small");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saves_have_names_and_sizes() {
        assert_eq!(title(&json!({"scenario": "Eden", "playthrough": 0, "number": 21})), "Eden · save 21");
        assert_eq!(title(&json!({"scenario": "Eden", "playthrough": 1, "number": 2})), "Eden · save 2, playthrough 2");
        assert_eq!((size(26_715), size(3_400_000)), ("27 KB".into(), "3.4 MB".into()));
    }
}
