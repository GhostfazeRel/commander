//! Why friends can't join: everything that could keep them out, with what to do about it.

use crate::theme::*;
use crate::window::{Window, list, text};
use eframe::egui::*;
use serde_json::Value;

#[derive(Default)]
pub struct State {
    /// What "join" answered. None while the screen is closed, null while it is looking.
    found: Option<Value>,
}

pub fn open(w: &mut Window) {
    w.screens.join.found = Some(Value::Null);
    w.ask("join", None, |w, r| {
        // Closed again before the answer came.
        if w.screens.join.found.is_none() {
            return;
        }
        w.screens.join.found = None;
        match r {
            Ok(v) => w.screens.join.found = Some(v),
            Err((404, _)) if w.away() => w.say("commander-server is too old for this. Update it in Servers."),
            Err((_, e)) => w.say(e),
        }
    });
}

fn copy_row(ui: &mut Ui, w: &mut Window, what: &str, address: &str) {
    ui.horizontal(|ui| {
        ui.set_min_height(30.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let b = ui.add(small("Copy", TEXT));
            b.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Copy the address {what}")));
            if b.clicked() {
                ui.ctx().copy_text(address.into());
                w.say("Copied.");
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.label(dim(what));
                ui.add(Label::new(RichText::new(address).font(mono(13.0))).truncate());
            });
        });
    });
}

pub fn draw(w: &mut Window) {
    let Some(found) = w.screens.join.found.clone() else { return };
    let ctx = w.ctx.clone();
    let closed = screen(&ctx, "Why can't friends join?", 600.0, |ui| {
        if found.is_null() {
            ui.label(dim("Checking…"));
            return;
        }
        let checks = list(&found["checks"]);
        let wrong = checks.iter().filter(|c| text(c, "state") == "bad").count();
        ui.label(match wrong {
            0 => RichText::new("Nothing is wrong here. If friends still can't join, go through the notes.").color(MINT),
            1 => RichText::new("One thing is wrong. Fix it first.").color(BAD),
            n => RichText::new(format!("{n} things are wrong. Start with the first one.")).color(BAD),
        });
        ui.add_space(6.0);
        for state in ["bad", "note", "ok"] {
            for c in checks.iter().filter(|c| text(c, "state") == state) {
                let (word, color) = match state {
                    "bad" => ("Fix", BAD),
                    "note" => ("Note", WARN),
                    _ => ("Fine", MINT),
                };
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(vec2(44.0, 20.0), Layout::left_to_right(Align::Center), |ui| {
                        ui.set_min_width(44.0);
                        ui.label(label_in(word, color));
                    });
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(text(c, "title"));
                        if !text(c, "text").is_empty() {
                            ui.label(dim(text(c, "text")));
                        }
                    });
                });
                ui.add_space(4.0);
            }
        }
        let (outside, near) = (text(&found, "address"), text(&found, "near"));
        if !outside.is_empty() || !near.is_empty() {
            ui.add_space(6.0);
            ui.label(label("For Direct Join"));
            for (what, address) in [("over the internet", outside), ("in your own network", near)] {
                if !address.is_empty() {
                    copy_row(ui, w, what, address);
                }
            }
        }
        ui.add_space(8.0);
        if ui.add(button("Check again")).clicked() {
            open(w);
        }
    });
    if closed {
        w.screens.join.found = None;
    }
}

#[cfg(test)]
mod tests {
    use crate::window::tests::{shot, until, window};
    use egui_kittest::kittest::Queryable;
    use serde_json::json;
    use std::fs;

    #[test]
    fn says_why_friends_cant_join() {
        let (mut h, dir) = window("join");
        // A made-up answer, so that the test needs no internet and the picture shows no real address.
        h.state_mut().screens.join.found = Some(json!({"address": "203.0.113.7:2001", "near": "192.168.1.5:2001", "checks": [
            {"state": "ok", "title": "The server is running", "text": ""},
            {"state": "bad", "title": "The server tells players an old address", "text": "Its config says \"publicAddress\": \"198.51.100.1\", but this internet connection has 203.0.113.7. Make it empty."},
            {"state": "note", "title": "There is a password", "text": "Friends need it to join."},
            {"state": "note", "title": "Open the port in your router", "text": "Friends outside your home need UDP port 2001 forwarded to 192.168.1.5. Also allow the server in this computer's firewall. This can't be checked from here."}]}));
        h.run_steps(10);
        h.get_by_label("One thing is wrong. Fix it first.");
        shot(&mut h, "join");
        h.get_by_label("Copy the address over the internet").click();
        h.run_steps(3);
        h.get_by_label("Close").click();
        h.run_steps(5);
        assert!(h.state().screens.join.found.is_none());
        // The real thing.
        h.get_by_label("Can't join?").click();
        until(&mut h, |w| w.screens.join.found.as_ref().is_some_and(|f| !f.is_null()));
        h.get_by_label("The server is off");
        fs::remove_dir_all(&dir).unwrap();
    }
}
