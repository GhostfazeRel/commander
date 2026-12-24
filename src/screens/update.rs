//! A newer Commander: look for it at the start and every hour, ask, install. And quitting.

use crate::theme::*;
use crate::window::{Window, text};
use eframe::egui::*;
use serde_json::{Value, json};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(3600);
const DAY: Duration = Duration::from_secs(86400);
/// The version that was put off, and when. Kept while Commander runs, also when the window is closed.
static LATER: Mutex<Option<(String, Instant)>> = Mutex::new(None);

#[derive(Default)]
pub struct State {
    /// When we asked last, and under which server.
    asked: Option<(String, Instant)>,
    answered: bool,
    /// The newer version, if there is one.
    found: Value,
    open: bool,
    installing: bool,
}

pub fn quit(w: &mut Window) {
    w.confirm("Quit Commander? Running servers stay on.", "Quit", |w| {
        w.ask("quit", Some(json!({})), |w, r| {
            if let Err((_, e)) = r {
                w.say(e);
            }
        });
    });
}

fn look(w: &mut Window) {
    let s = &w.screens.update;
    // An answer is dropped when another server is opened meanwhile, so then ask again.
    let due = s.asked.as_ref().is_none_or(|(server, when)| when.elapsed() >= EVERY || !s.answered && *server != w.server);
    // Tests must not use the network.
    if !due || cfg!(test) {
        return;
    }
    (w.screens.update.asked, w.screens.update.answered) = (Some((w.server.clone(), Instant::now())), false);
    w.ask("update", None, |w, r| {
        w.screens.update.answered = true;
        if let Ok(v) = r {
            w.screens.update.found = v["update"].clone();
        }
    });
}

fn later(w: &mut Window) {
    *LATER.lock().unwrap() = Some((text(&w.screens.update.found, "version").to_string(), Instant::now()));
    w.screens.update.open = false;
}

fn install(w: &mut Window) {
    if !w.edits.is_empty() {
        return w.say("Close this and save your mod changes first.");
    }
    w.screens.update.installing = true;
    // When it works, Commander restarts by itself and there is nothing more to do here.
    w.ask("update", Some(json!({})), |w, r| {
        if let Err((_, e)) = r {
            w.screens.update.installing = false;
            w.say(e);
        }
    });
}

pub fn draw(w: &mut Window) {
    look(w);
    let found = w.screens.update.found.clone();
    if found.is_null() {
        return;
    }
    let version = text(&found, "version");
    if !w.screens.update.open {
        let put_off = LATER.lock().unwrap().as_ref().is_some_and(|(v, when)| v == version && when.elapsed() < DAY);
        // Not on top of something else that is open.
        if put_off || w.ctx.memory(|m| m.top_modal_layer()).is_some() {
            return;
        }
        w.screens.update.open = true;
    }
    let installing = w.screens.update.installing;
    // The changelog list is in a code block.
    let notes = text(&found, "notes").lines().filter(|l| !l.starts_with("```")).collect::<Vec<_>>().join("\n");
    let (mut now, mut not_now) = (false, false);
    let closed = screen(&w.ctx, "Commander update", 500.0, |ui| {
        ui.label(format!("Commander {version} is ready. Updating takes a few seconds: Commander restarts by itself, and running servers stay on."));
        if !notes.trim().is_empty() {
            ui.add_space(6.0);
            Frame::new().fill(BG).stroke(Stroke::new(1.0, LINE)).corner_radius(4).inner_margin(Margin::symmetric(14, 12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(notes.trim()).font(mono(12.0)));
            });
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            now = ui.add_enabled(!installing, main_button(if installing { "Installing…" } else { "Update" })).clicked();
            not_now = ui.add_enabled(!installing, button("Later")).clicked();
        });
    });
    if now {
        install(w);
    } else if not_now || closed {
        later(w);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::tests::{shot, until, window};
    use egui_kittest::kittest::Queryable;

    #[test]
    fn an_update_is_offered_and_can_wait() {
        let (mut h, dir) = window("update");
        h.state_mut().screens.update.found = json!({"version": "9.9.9", "notes": "```\n+ A desktop app\n= Faster start\n- The old page\n```"});
        h.run_steps(5);
        h.get_by_label("Update");
        shot(&mut h, "update");
        h.get_by_label("Later").click();
        h.run_steps(5);
        assert!(h.query_by_label("Update").is_none() && !h.state().screens.update.open);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn quitting_asks_first() {
        let (mut h, dir) = window("quit");
        h.get_by_label("Quit").click();
        h.run_steps(5);
        h.get_by_label("Quit Commander? Running servers stay on.");
        shot(&mut h, "quit");
        // Saying yes would end the tests.
        h.get_by_label("Cancel").click();
        until(&mut h, |w| !w.screens.update.open);
        assert!(h.query_by_label("Quit Commander? Running servers stay on.").is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
