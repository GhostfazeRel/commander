//! Restart after a crash, planned restarts and what happens during them, mods and saves, Discord, alerts, start with the computer.

use super::settings::{field, toggle};
use crate::theme::*;
use crate::server::scenario_name;
use crate::window::{Window, list, text};
use eframe::egui::*;
use serde_json::{Value, json};

#[derive(Default)]
pub struct State {
    form: Option<Form>,
}

#[derive(Default)]
struct Form {
    crash: bool,
    times: String,
    when_empty: bool,
    /// Only a new link; the saved one never comes here.
    webhook: String,
    saved_link: bool,
    drop_link: bool,
    names: bool,
    /// Desktop alerts.
    tell_crash: bool,
    tell_start_stop: bool,
    tell_join: bool,
    startup: bool,
    /// A commander-server before 1.2.0 doesn't know the next five.
    old: bool,
    safe_mods: bool,
    arma_update: bool,
    backup_saves: bool,
    /// Scenario ids, in their order.
    rotation: Vec<String>,
    /// Scenario groups to pick from. Null while they are looked up.
    groups: Value,
    saving: bool,
}

impl Form {
    fn new(a: &Value) -> Form {
        let on = |key: &str| a[key] == true;
        Form {
            crash: on("crash"),
            times: list(&a["times"]).iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
            when_empty: on("whenEmpty"),
            saved_link: on("webhook"),
            names: on("names"),
            tell_crash: on("notifyCrash"),
            tell_start_stop: on("notifyStartStop"),
            tell_join: on("notifyJoin"),
            startup: on("startup"),
            old: !a["safeMods"].is_boolean(),
            safe_mods: on("safeMods"),
            arma_update: on("armaUpdate"),
            backup_saves: on("backupSaves"),
            rotation: list(&a["rotation"]).iter().filter_map(Value::as_str).map(String::from).collect(),
            ..Default::default()
        }
    }

    /// As "auto" takes it. A null "webhook" keeps the saved link, an empty one removes it.
    fn wanted(&self) -> Value {
        let times: Vec<_> = self.times.split(|c: char| c.is_whitespace() || c == ',' || c == ';').filter(|t| !t.is_empty()).collect();
        let link = self.webhook.trim();
        let link = if !link.is_empty() { Some(link) } else { self.drop_link.then_some("") };
        json!({"crash": self.crash, "times": times, "whenEmpty": self.when_empty, "webhook": link, "names": self.names, "startup": self.startup,
            "notifyCrash": self.tell_crash, "notifyStartStop": self.tell_start_stop, "notifyJoin": self.tell_join,
            "safeMods": self.safe_mods, "armaUpdate": self.arma_update, "backupSaves": self.backup_saves, "rotation": self.rotation})
    }

    /// The scenario's name as the picker shows it. One of a mod that is off now is not in there.
    fn name(&self, id: &str) -> String {
        let found = list(&self.groups).iter().flat_map(|g| list(&g["scenarios"])).find(|s| text(s, "id").eq_ignore_ascii_case(id));
        found.map_or_else(|| scenario_name(id), |s| text(s, "name").into())
    }

    /// The scenarios that take turns, and a picker for one more.
    fn draw_rotation(&mut self, ui: &mut Ui) {
        ui.label(dim("Scenarios that take turns"));
        let mut change = None;
        for (i, id) in self.rotation.iter().enumerate() {
            let name = self.name(id);
            ui.horizontal(|ui| {
                ui.set_min_height(30.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let mut act = |ui: &mut Ui, words: &str, on: bool, color, to: Option<usize>| {
                        let b = ui.add_enabled(on, small(words, color));
                        b.widget_info(|| WidgetInfo::labeled(Role::Button, on, format!("{words} {name}")));
                        if b.clicked() {
                            change = Some((i, to));
                        }
                    };
                    act(ui, "Remove", true, BAD, None);
                    act(ui, "Down", i + 1 < self.rotation.len(), TEXT, Some(i + 1));
                    act(ui, "Up", i > 0, TEXT, Some(i.saturating_sub(1)));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(Label::new(format!("{}. {name}", i + 1)).truncate()));
                });
            });
        }
        match change {
            Some((i, Some(to))) => self.rotation.swap(i, to),
            Some((i, None)) => drop(self.rotation.remove(i)),
            None => {}
        }
        let mut add = None;
        let words = if self.groups.is_null() { "Looking for scenarios…" } else { "Add a scenario" };
        let width = ui.available_width();
        let pick = ComboBox::from_id_salt("rotation").selected_text(words).width(width).height(260.0).show_ui(ui, |ui| {
            for (g, group) in list(&self.groups).iter().enumerate() {
                let free: Vec<_> = list(&group["scenarios"]).iter().filter(|s| !self.rotation.iter().any(|r| r.eq_ignore_ascii_case(text(s, "id")))).collect();
                if free.is_empty() {
                    continue;
                }
                ui.add(Label::new(label(text(group, "name"))).truncate());
                for (i, s) in free.iter().enumerate() {
                    if ui.push_id((g, i), |ui| ui.selectable_label(false, text(s, "name"))).inner.clicked() {
                        add = Some(text(s, "id").to_string());
                    }
                }
            }
        });
        pick.response.widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, "Add a scenario to the rotation"));
        self.rotation.extend(add);
        ui.label(dim("Each planned restart loads the next one. The mods stay the same, so pick scenarios that work with them."));
    }

    fn draw(&mut self, ui: &mut Ui, w: &mut Window) {
        let away = w.away();
        ui.label(dim(if away { "This server is on another computer. commander-server takes care of it there, also while your PC is off." } else { "Works while Commander is running, also with this window closed." }));
        ui.add_space(6.0);
        toggle(ui, &mut self.crash, "Start the server again after a crash");
        ui.label(dim("After 3 crashes in 10 minutes it stays off. Stop the server here in Commander: if it's killed in another way, that counts as a crash."));
        ui.add_space(6.0);
        field(ui, "Restart every day at", input(&mut self.times, "06:00, 18:00"));
        ui.label(dim(if away { "The time on that computer, which can be in another time zone. Leave it empty for no planned restarts." } else { "This computer's time. Leave it empty for no planned restarts." }));
        toggle(ui, &mut self.when_empty, "Wait until nobody is playing");
        ui.add_space(6.0);
        if self.old {
            ui.label(dim("Update commander-server in Servers to also get safe mod updates, scenario rotation, Arma updates and save backups here."));
        } else {
            toggle(ui, &mut self.arma_update, "Update the Arma server at a planned restart");
            ui.label(dim("Always waits until nobody is playing. An Arma update can't be undone, and mods may need an update after it."));
            ui.add_space(6.0);
            self.draw_rotation(ui);
            ui.add_space(6.0);
            toggle(ui, &mut self.safe_mods, "Go back to the old mods if new ones crash the server");
            ui.label(dim("For a crash while it starts or shortly after. Mods that changed since the last good run get their old version back, and keep it until you update them. The Workshop must still have it."));
            ui.add_space(6.0);
            toggle(ui, &mut self.backup_saves, "Back up the newest save game every 6 hours");
            ui.label(dim("Keeps the newest 10. Backups that you make yourself are never deleted."));
            ui.add_space(6.0);
        }
        let hint = if self.saved_link { "Paste another link to replace the saved one" } else { "https://discord.com/api/webhooks/…" };
        field(ui, "Discord webhook link", input(&mut self.webhook, hint));
        ui.label(dim("Posts when the server starts, stops or crashes, with the last entry of the crash log. In Discord: channel settings, Integrations, Webhooks, New Webhook, Copy Webhook URL."));
        if self.saved_link && !self.drop_link {
            ui.horizontal(|ui| {
                ui.set_min_height(28.0);
                ui.label(dim("A link is saved."));
                if ui.add(small("Remove it", BAD)).clicked() {
                    self.drop_link = true;
                    w.say("Press Save to remove the link.");
                }
            });
        }
        toggle(ui, &mut self.names, "Also post the names of players who join or leave");
        if !away {
            ui.add_space(10.0);
            ui.label(label("Desktop alerts"));
            toggle(ui, &mut self.tell_crash, "When the server crashes or the disk is almost full");
            toggle(ui, &mut self.tell_start_stop, "When it starts or stops");
            toggle(ui, &mut self.tell_join, "When a player joins");
            ui.add_space(10.0);
            toggle(ui, &mut self.startup, "Start Commander with this computer (for all servers)");
        }
        ui.add_space(8.0);
        if ui.add_enabled(!self.saving, main_button("Save")).clicked() {
            self.saving = true;
            w.ask("auto", Some(self.wanted()), |w, r| match r {
                Ok(_) => {
                    w.screens.automation.form = None;
                    w.say("Saved.");
                }
                Err((_, e)) => {
                    if let Some(f) = &mut w.screens.automation.form {
                        f.saving = false;
                    }
                    w.say(e);
                }
            });
        }
    }
}

pub fn open(w: &mut Window) {
    w.ask("auto", None, |w, r| match r {
        Ok(a) => {
            let form = Form::new(&a);
            let old = form.old;
            w.screens.automation.form = Some(form);
            if !old {
                w.ask("scenarios", None, |w, r| {
                    if let Some(f) = &mut w.screens.automation.form {
                        f.groups = r.unwrap_or_else(|_| json!([]));
                    }
                });
            }
        }
        Err((_, e)) => w.say(e),
    });
}

pub fn draw(w: &mut Window) {
    let Some(mut form) = w.screens.automation.form.take() else { return };
    let ctx = w.ctx.clone();
    if !screen(&ctx, "Automation", 560.0, |ui| form.draw(ui, w)) {
        w.screens.automation.form = Some(form);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::tests::{shot, until, window};
    use egui_kittest::kittest::Queryable;
    use std::fs;

    #[test]
    fn automation_is_saved() {
        let (mut h, dir) = window("automation");
        h.get_by_label("Automation").click();
        until(&mut h, |w| w.screens.automation.form.is_some());
        h.get_by_role_and_label(Role::Switch, "Start the server again after a crash").click();
        let form = h.state().screens.automation.form.as_ref().unwrap();
        assert!(form.tell_crash && !form.tell_join, "a crash is told without asking for it");
        h.get_by_role_and_label(Role::TextInput, "Restart every day at").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::TextInput, "Restart every day at").type_text("18:00; 6:00");
        h.run_steps(3);
        h.get_by_role_and_label(Role::TextInput, "Discord webhook link").click();
        h.run_steps(3);
        h.get_by_role_and_label(Role::TextInput, "Discord webhook link").type_text("https://example.com/x");
        h.run_steps(3);
        h.get_by_label("Save").scroll_to_me();
        h.run_steps(10);
        h.get_by_label("Save").click();
        h.step();
        // Refused before anything is sent to the link, and the screen stays.
        until(&mut h, |w| w.screens.automation.form.as_ref().is_some_and(|f| !f.saving));
        until(&mut h, |w| w.screens.automation.form.as_ref().is_some_and(|f| !f.groups.is_null()));
        let form = h.state_mut().screens.automation.form.as_mut().unwrap();
        (form.saved_link, form.webhook) = (true, String::new());
        let (eden, everon) = ("{59AD59368755F41A}Missions/21_GM_Eden.conf", "{ECC61978EDCC2B5A}Missions/23_Campaign.conf");
        form.groups = json!([{"name": "Arma Reforger", "scenarios": [{"name": "Game Master Eden", "id": eden}, {"name": "Conflict Everon", "id": everon}]}]);
        h.run_steps(5);
        for name in ["Game Master Eden", "Conflict Everon"] {
            h.get_by_label("Add a scenario to the rotation").scroll_to_me();
            h.run_steps(10);
            h.get_by_label("Add a scenario to the rotation").click();
            h.run_steps(5);
            h.get_by_label(name).click();
            h.run_steps(5);
        }
        h.get_by_label("Up Conflict Everon").click();
        h.run_steps(5);
        assert_eq!(h.state().screens.automation.form.as_ref().unwrap().rotation, [everon, eden]);
        for name in ["Update the Arma server at a planned restart", "Go back to the old mods if new ones crash the server", "Back up the newest save game every 6 hours"] {
            h.get_by_role_and_label(Role::Switch, name).scroll_to_me();
            h.run_steps(10);
            h.get_by_role_and_label(Role::Switch, name).click();
            h.run_steps(5);
        }
        shot(&mut h, "automation");
        h.get_by_role_and_label(Role::Switch, "When a player joins").scroll_to_me();
        h.run_steps(10);
        h.get_by_role_and_label(Role::Switch, "When a player joins").click();
        h.run_steps(5);
        h.get_by_label("Remove it").scroll_to_me();
        h.run_steps(10);
        h.get_by_label("Remove it").click();
        h.run_steps(5);
        assert_eq!(h.state().screens.automation.form.as_ref().unwrap().wanted()["webhook"], "");
        h.set_size(vec2(1060.0, 640.0));
        h.run_steps(5);
        shot(&mut h, "automation-small");
        h.get_by_label("Save").scroll_to_me();
        h.run_steps(10);
        h.get_by_label("Save").click();
        until(&mut h, |w| w.screens.automation.form.is_none());
        let saved: Value = serde_json::from_str(&fs::read_to_string(dir.join("servers.json")).unwrap()).unwrap();
        let text = saved.to_string();
        assert!(text.contains(r#""safeMods":true"#) && text.contains(r#""armaUpdate":true"#) && text.contains(r#""backupSaves":true"#), "{text}");
        assert!(text.find("23_Campaign").unwrap() < text.find("21_GM_Eden").unwrap(), "{text}");
        assert!(text.contains(r#""notifyJoin":true"#) && text.contains(r#""crash":true"#) && text.contains(r#"["06:00","18:00"]"#), "{text}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_saved_link_is_kept() {
        let form = Form::new(&json!({"webhook": true, "times": ["06:00", "18:00"]}));
        assert_eq!((form.times.as_str(), form.webhook.as_str()), ("06:00, 18:00", ""));
        assert!(form.wanted()["webhook"].is_null());
        assert!(form.old && !Form::new(&json!({"safeMods": false})).old);
    }
}
