//! The server's settings and scenario.

use crate::theme::*;
use crate::window::{Window, list, text};
use eframe::egui::*;
use serde_json::{Map, Value, json};

/// Key and label.
const NUMBERS: [(&str, &str); 3] = [("maxPlayers", "Players at most"), ("serverMaxViewDistance", "View distance (m)"), ("networkViewDistance", "Network range (m)")];
const SECRETS: [(&str, &str, &str); 2] = [("password", "Password to join", "Remove the join password"), ("passwordAdmin", "Admin password", "Remove the admin password")];

#[derive(Default)]
pub struct State {
    form: Option<Form>,
}

#[derive(Default)]
struct Form {
    /// The answer of "settings": what the form started from.
    data: Value,
    name: String,
    /// None is "Another one, by its ID".
    scenario: Option<String>,
    other: String,
    numbers: [String; 3],
    secrets: [String; 2],
    dropped: [bool; 2],
    visible: bool,
    third_person: bool,
    battl_eye: bool,
    /// Scenario groups, and what to say under the picker.
    groups: Value,
    note: String,
    picking: bool,
    focus_find: bool,
    find: String,
    saving: bool,
}

impl Form {
    fn new(data: Value) -> Form {
        let id = text(&data, "scenarioId");
        Form {
            name: text(&data, "name").into(),
            scenario: (!id.is_empty()).then(|| id.into()),
            numbers: NUMBERS.map(|(k, _)| data[k].as_u64().map_or(String::new(), |n| n.to_string())),
            visible: data["visible"] == true,
            third_person: data["disableThirdPerson"] != true,
            battl_eye: data["battlEye"] == true,
            note: "Looking for scenarios…".into(),
            data,
            ..Default::default()
        }
    }

    /// Only what was changed, as "settings" takes it.
    fn changes(&self) -> Result<Map<String, Value>, String> {
        let data = &self.data;
        let mut set = Map::new();
        let mut put = |key: &str, value: Value, was: Value| {
            if value != was {
                set.insert(key.into(), value);
            }
        };
        put("name", json!(self.name.trim()), json!(text(data, "name")));
        put("scenarioId", json!(self.scenario.as_deref().unwrap_or(self.other.trim())), json!(text(data, "scenarioId")));
        for ((key, label), typed) in NUMBERS.iter().zip(&self.numbers) {
            let (value, was) = (typed.parse::<u64>().ok(), data[key].as_u64());
            let (low, high) = (data["limits"][key][0].as_u64().unwrap_or(0), data["limits"][key][1].as_u64().unwrap_or(u64::MAX));
            if value != was && value.is_some_and(|v| !(low..=high).contains(&v)) {
                return Err(format!("{label} must be a whole number from {low} to {high}."));
            }
            put(key, json!(value), json!(was));
        }
        put("visible", json!(self.visible), data["visible"].clone());
        put("battlEye", json!(self.battl_eye), data["battlEye"].clone());
        put("disableThirdPerson", json!(!self.third_person), data["disableThirdPerson"].clone());
        for (i, (key, ..)) in SECRETS.iter().enumerate() {
            if !self.secrets[i].is_empty() {
                set.insert((*key).into(), json!(self.secrets[i]));
            } else if self.dropped[i] {
                set.insert((*key).into(), json!(""));
            }
        }
        Ok(set)
    }

    /// The name of the picked scenario, as the picker shows it.
    fn picked(&self) -> String {
        let Some(id) = &self.scenario else { return "Another one, by its ID".into() };
        let now = if id == text(&self.data, "scenarioId") { " (now)" } else { "" };
        let found = list(&self.groups).iter().flat_map(|g| list(&g["scenarios"])).find(|s| text(s, "id") == id);
        let name = found.map_or(text(&self.data, "scenario"), |s| text(s, "name"));
        format!("{name}{now}")
    }

    fn draw_scenarios(&mut self, ui: &mut Ui) {
        ui.label(dim("Scenario"));
        let (width, name) = (ui.available_width(), self.picked());
        let pick = ui.add(button(name.clone()).right_text(dim(if self.picking { "Keep it" } else { "Change" })).truncate().min_size(vec2(width, 36.0)));
        pick.widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, format!("Scenario: {name}")));
        if pick.clicked() {
            self.picking = !self.picking;
            self.focus_find = self.picking;
            self.find.clear();
        }
        if self.picking {
            Frame::new().fill(BG).stroke(Stroke::new(1.0, LINE2)).corner_radius(4).inner_margin(8).show(ui, |ui| {
                let find = ui.add(input(&mut self.find, "Type to find a scenario").desired_width(f32::INFINITY));
                find.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Find a scenario"));
                if std::mem::take(&mut self.focus_find) {
                    find.request_focus();
                }
                let q = self.find.trim().to_lowercase();
                let current = text(&self.data, "scenarioId");
                let mut chosen = None;
                ScrollArea::vertical().id_salt("scenarios").max_height(220.0).auto_shrink([false, true]).show(ui, |ui| {
                    ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let mut row = |ui: &mut Ui, id: Option<&str>, name: String| {
                            if ui.add(Button::selectable(self.scenario.as_deref() == id, name).truncate()).clicked() {
                                chosen = Some(id.map(String::from));
                            }
                        };
                        let known = list(&self.groups).iter().flat_map(|g| list(&g["scenarios"])).any(|s| text(s, "id") == current);
                        let now = format!("{} (now)", text(&self.data, "scenario"));
                        if !current.is_empty() && !known && now.to_lowercase().contains(&q) {
                            row(ui, Some(current), now);
                        }
                        for (g, group) in list(&self.groups).iter().enumerate() {
                            let all = text(group, "name").to_lowercase().contains(&q);
                            let hits: Vec<&Value> = list(&group["scenarios"]).iter().filter(|s| all || format!("{} {}", text(s, "name"), text(s, "id")).to_lowercase().contains(&q)).collect();
                            if hits.is_empty() {
                                continue;
                            }
                            ui.add_space(6.0);
                            ui.add(Label::new(label(text(group, "name"))).truncate());
                            for (i, s) in hits.iter().enumerate() {
                                let id = text(s, "id");
                                let now = if id == current { " (now)" } else { "" };
                                ui.push_id((g, i), |ui| row(ui, Some(id), format!("{}{now}", text(s, "name"))));
                            }
                        }
                        ui.add_space(6.0);
                        row(ui, None, "Another one, by its ID".into());
                    });
                });
                if let Some(id) = chosen {
                    (self.scenario, self.picking) = (id, false);
                }
            });
        }
        ui.label(dim(&self.note));
        if self.scenario.is_none() {
            field(ui, "Scenario ID", input(&mut self.other, "{ECC61978EDCC2B5A}Missions/23_Campaign.conf"));
        }
    }

    /// True when there is nothing to save and the screen should close.
    fn draw(&mut self, ui: &mut Ui, w: &mut Window) -> bool {
        field(ui, "Server name", input(&mut self.name, "").char_limit(100));
        ui.add_space(4.0);
        self.draw_scenarios(ui);
        ui.add_space(4.0);
        ui.columns(3, |columns| {
            for (i, (ui, (key, name))) in columns.iter_mut().zip(NUMBERS).enumerate() {
                let hint = format!("{} (usual)", self.data["limits"][key][2]);
                field(ui, name, input(&mut self.numbers[i], &hint).char_limit(5));
                self.numbers[i].retain(|c| c.is_ascii_digit());
            }
        });
        ui.label(dim("View distance is how far players can see. Network range is how far away players and vehicles are sent to them; lower it if the server lags."));
        ui.add_space(4.0);
        ui.columns(2, |columns| {
            for (i, (ui, (key, name, remove))) in columns.iter_mut().zip(SECRETS).enumerate() {
                let set = self.data[key] == true;
                let hint = if self.dropped[i] { "Removed when you save" } else if set { "Set" } else { "None" };
                field(ui, name, input(&mut self.secrets[i], hint).char_limit(64));
                if set && !self.dropped[i] && ui.add(small(remove, DIM)).clicked() {
                    self.dropped[i] = true;
                }
            }
        });
        ui.label(dim("Saved passwords are never shown. Leave a field empty to keep its password."));
        ui.add_space(4.0);
        toggle(ui, &mut self.visible, "Show the server in the game's server list");
        toggle(ui, &mut self.third_person, "Allow third person view");
        toggle(ui, &mut self.battl_eye, "BattlEye anti-cheat");
        ui.add_space(8.0);
        if !ui.add_enabled(!self.saving, main_button("Save")).clicked() {
            return false;
        }
        match self.changes() {
            Ok(set) if set.is_empty() => return true,
            Ok(set) => {
                self.saving = true;
                w.ask("settings", Some(json!({"rev": self.data["rev"], "set": set})), |w, r| match r {
                    Ok(_) => {
                        w.screens.settings.form = None;
                        w.say(if w.state["running"] == true { "Saved. Restart the server to use it." } else { "Saved." });
                        w.load_config();
                        w.look_again();
                    }
                    Err((_, e)) => {
                        if let Some(f) = &mut w.screens.settings.form {
                            f.saving = false;
                        }
                        w.say(e);
                    }
                });
            }
            Err(e) => w.say(e),
        }
        false
    }
}

/// A text field under its name, which is also its accessible name.
pub(super) fn field(ui: &mut Ui, name: &str, edit: TextEdit) -> Response {
    let title = ui.label(dim(name));
    ui.add(edit.desired_width(f32::INFINITY)).labelled_by(title.id)
}

/// A switch with its words, which can be clicked too.
pub(super) fn toggle(ui: &mut Ui, on: &mut bool, words: &str) {
    ui.horizontal(|ui| {
        switch(ui, on, words);
        if ui.add(Label::new(words).sense(Sense::click())).clicked() {
            *on = !*on;
        }
    });
}

pub fn open(w: &mut Window) {
    if !w.edits.is_empty() {
        return w.say("Save or discard your mod changes first.");
    }
    w.ask("settings", None, |w, r| match r {
        Ok(data) => {
            let rev = data["rev"].clone();
            w.screens.settings.form = Some(Form::new(data));
            w.ask("scenarios", None, move |w, r| {
                let Some(f) = w.screens.settings.form.as_mut().filter(|f| f.data["rev"] == rev) else { return };
                match r {
                    Ok(groups) => (f.groups, f.note) = (groups, "From the server and the mods that are on.".into()),
                    Err((_, e)) => f.note = e,
                }
            });
        }
        Err((_, e)) => w.say(e),
    });
}

pub fn draw(w: &mut Window) {
    let Some(mut form) = w.screens.settings.form.take() else { return };
    let ctx = w.ctx.clone();
    // Escape closes the open picker first, not the whole screen.
    if form.picking && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        form.picking = false;
    }
    let mut done = false;
    let closed = screen(&ctx, "Server settings", 620.0, |ui| done = form.draw(ui, w));
    if !closed && !done {
        w.screens.settings.form = Some(form);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::tests::{shot, until, window};
    use egui_kittest::kittest::Queryable;
    use std::fs;

    #[test]
    fn settings_are_saved() {
        let (mut h, dir) = window("settings");
        let file = dir.join("config.json");
        let mut config: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        config["game"]["password"] = json!("oldsecret");
        fs::write(&file, config.to_string()).unwrap();

        h.get_by_label("Settings").click();
        until(&mut h, |w| w.screens.settings.form.as_ref().is_some_and(|f| !f.note.starts_with("Looking")));
        assert!(h.query_by_label_contains("oldsecret").is_none());
        h.state_mut().screens.settings.form.as_mut().unwrap().groups = json!([
            {"name": "Arma Reforger", "scenarios": [{"name": "Conflict Everon", "id": "{ECC61978EDCC2B5A}Missions/23_Campaign.conf"}, {"name": "GM Eden", "id": "{59AD59368755F41A}Missions/21_GM_Eden.conf"}]},
            {"name": "A mod with a very long name that goes on and on and on, far past the edge of any window at all", "scenarios": [{"name": "Kunar at night", "id": "{0000000000000001}Missions/Kunar.conf"}]},
        ]);
        h.run_steps(10);
        shot(&mut h, "settings");
        h.get_by_label("Scenario: GM Eden (now)").click();
        h.run_steps(10);
        h.get_by_role_and_label(Role::TextInput, "Find a scenario").type_text("kunar");
        h.run_steps(5);
        assert!(h.query_by_label("Conflict Everon").is_none());
        shot(&mut h, "settings-picker");
        h.get_by_label("Kunar at night").click();
        h.run_steps(5);
        h.get_by_label("Remove the join password").scroll_to_me();
        h.run_steps(10);
        h.get_by_label("Remove the join password").click();
        h.run_steps(5);
        h.get_by_role_and_label(Role::Switch, "Allow third person view").click();
        h.run_steps(5);
        h.get_by_label("Save").scroll_to_me();
        h.run_steps(10);
        shot(&mut h, "settings-bottom");
        h.get_by_label("Save").click();
        until(&mut h, |w| w.screens.settings.form.is_none());
        let config: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(config["game"]["scenarioId"], "{0000000000000001}Missions/Kunar.conf");
        assert!(config["game"]["password"].is_null());
        assert_eq!(config["game"]["gameProperties"]["disableThirdPerson"], true);
        assert_eq!(config["game"]["maxPlayers"], 32);

        // A config that changed meanwhile is not overwritten.
        h.get_by_label("Settings").click();
        until(&mut h, |w| w.screens.settings.form.is_some());
        let mut config = config;
        config["game"]["name"] = json!("Changed by hand");
        fs::write(&file, config.to_string()).unwrap();
        h.state_mut().screens.settings.form.as_mut().unwrap().name = "Mine".into();
        h.set_size(vec2(1060.0, 640.0));
        h.run_steps(5);
        shot(&mut h, "settings-small");
        h.get_by_label("Save").scroll_to_me();
        h.run_steps(10);
        h.get_by_label("Save").click();
        until(&mut h, |w| w.screens.settings.form.as_ref().is_some_and(|f| !f.saving));
        assert!(fs::read_to_string(&file).unwrap().contains("Changed by hand"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_changes_are_sent() {
        let data = json!({"name": "A", "scenarioId": null, "password": true, "passwordAdmin": false, "maxPlayers": 32, "visible": true, "battlEye": true,
            "disableThirdPerson": false, "limits": {"maxPlayers": [1, 128, 64]}});
        let mut f = Form::new(data);
        assert!(f.changes().unwrap().is_empty());
        f.numbers[0] = "500".into();
        assert_eq!(f.changes().unwrap_err(), "Players at most must be a whole number from 1 to 128.");
        f.numbers[0].clear();
        (f.secrets[1], f.dropped[0]) = ("abc".into(), true);
        assert_eq!(Value::Object(f.changes().unwrap()), json!({"maxPlayers": null, "password": "", "passwordAdmin": "abc"}));
    }
}
