//! Add mods from the Workshop, share the mod list, and presets.

use crate::theme::*;
use crate::window::{Window, describe, list, plural, text};
use eframe::egui::*;
use serde_json::{Value, json};

const NOTE: &str = "Your list is replaced. Mods that aren't in the new one are turned off, and you can undo it.";

#[derive(Default)]
pub struct State {
    add: Add,
    share: Share,
    presets: Presets,
}

#[derive(Default)]
struct Add {
    open: bool,
    focus: bool,
    query: String,
    /// What was last searched for, which "Show more" goes on with.
    searched: String,
    page: u32,
    found: Vec<Value>,
    more: bool,
    note: String,
    searching: bool,
    /// Id of the mod being added.
    adding: Option<String>,
}

#[derive(Default)]
struct Share {
    open: bool,
    text: String,
    note: String,
    checking: bool,
    /// The text that was checked and can be used.
    ready: Option<String>,
    using: bool,
}

#[derive(Default)]
struct Presets {
    open: bool,
    rev: Value,
    list: Vec<Value>,
    name: String,
}

pub fn open_add(w: &mut Window) {
    (w.screens.mods.add.open, w.screens.mods.add.focus) = (true, true);
}

pub fn open_share(w: &mut Window) {
    w.screens.mods.share.open = true;
}

pub fn open_presets(w: &mut Window) {
    load_presets(w, true);
}

pub fn draw(w: &mut Window) {
    draw_add(w);
    draw_share(w);
    draw_presets(w);
}

/// After a change to the config.
fn changed(w: &mut Window) {
    w.load_config();
    w.look_again();
}

fn restart_note(w: &Window) -> &'static str {
    if w.state["running"] == true { " Restart the server to use it." } else { "" }
}

// ---------- add mods ----------

fn draw_add(w: &mut Window) {
    if !w.screens.mods.add.open {
        return;
    }
    let mut s = std::mem::take(&mut w.screens.mods.add);
    let (mut search_page, mut add) = (None, None);
    let close = screen(&w.ctx, "Add mods", 760.0, |ui| {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let clicked = ui.add_enabled(!s.searching, main_button("Search")).clicked();
                let field = ui.add(input(&mut s.query, "Search the Arma Workshop").char_limit(80).desired_width(f32::INFINITY));
                field.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Search the Arma Workshop"));
                if std::mem::take(&mut s.focus) {
                    field.request_focus();
                }
                let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if entered {
                    field.request_focus();
                }
                if (clicked || entered) && !s.searching && !s.query.trim().is_empty() {
                    s.searched = s.query.trim().to_string();
                    search_page = Some(1);
                }
            });
        });
        if !s.note.is_empty() {
            ui.label(dim(&s.note));
        }
        for m in &s.found {
            ui.separator();
            let id = text(m, "id");
            let have = w.mods.iter().any(|o| o["modId"] == m["id"] && o["on"] == true);
            ui.horizontal(|ui| {
                let room = ui.available_width() - 100.0;
                ui.vertical(|ui| {
                    ui.set_width(room);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
                    ui.hyperlink_to(text(m, "name"), format!("https://reforger.armaplatform.com/workshop/{id}"));
                    ui.label(RichText::new(about(m)).font(mono(11.0)).color(DIM));
                    ui.add(Label::new(dim(text(m, "summary"))).wrap());
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let word = if have { "Added" } else if s.adding.as_deref() == Some(id) { "Adding…" } else { "Add" };
                    if ui.add_enabled(!have && s.adding.is_none(), button(word)).clicked() {
                        add = Some((id.to_string(), text(m, "name").to_string()));
                    }
                });
            });
        }
        if s.more {
            ui.add_space(6.0);
            if ui.add_enabled(!s.searching, button("Show more")).clicked() {
                search_page = Some(s.page + 1);
            }
        }
    });
    s.open = !close;
    w.screens.mods.add = s;
    if let Some(page) = search_page {
        search(w, page);
    }
    if let Some((id, name)) = add {
        add_mod(w, id, name);
    }
}

/// Author, version, size and rating of a search result.
fn about(m: &Value) -> String {
    let author = text(m, "author");
    let size = m["size"].as_f64().unwrap_or(0.0);
    let size = if size > 1e9 { format!("{:.1} GB", size / 1e9) } else { format!("{} MB", (size / 1e6).round().max(1.0)) };
    let ratings = m["ratings"].as_u64().unwrap_or(0);
    let parts = [
        if author.is_empty() { String::new() } else { format!("by {author}") },
        text(m, "version").to_string(),
        size,
        if ratings == 0 { String::new() } else { format!("{:.0}% of {}", m["rating"].as_f64().unwrap_or(0.0) * 100.0, plural(ratings as usize, "rating")) },
    ];
    parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" · ")
}

/// Like the page's encodeURIComponent.
fn encode(query: &str) -> String {
    query.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

fn search(w: &mut Window, page: u32) {
    let s = &mut w.screens.mods.add;
    (s.searching, s.note) = (true, "Searching…".into());
    let url = format!("search?q={}&page={page}", encode(&s.searched));
    w.ask(&url, None, move |w, r| found(w, page, r));
}

fn found(w: &mut Window, page: u32, r: Result<Value, (u16, String)>) {
    let s = &mut w.screens.mods.add;
    s.searching = false;
    let r = match r {
        Ok(r) => r,
        Err((_, e)) => return s.note = e,
    };
    if page == 1 {
        s.found.clear();
    }
    // The Workshop can repeat a mod on the next page.
    let new: Vec<_> = list(&r["mods"]).iter().filter(|m| !s.found.iter().any(|o| o["id"] == m["id"])).cloned().collect();
    s.found.extend(new);
    s.page = page;
    let count = r["count"].as_u64().unwrap_or(0) as usize;
    s.note = if count == 0 { "No mods found. Try fewer or other words.".into() } else { format!("{} found", plural(count, "mod")) };
    s.more = !list(&r["mods"]).is_empty() && s.found.len() < count;
}

fn add_mod(w: &mut Window, id: String, name: String) {
    if !w.edits.is_empty() {
        return w.say("Save or discard your other mod changes first.");
    }
    w.screens.mods.add.adding = Some(id.clone());
    w.ask("mods/add", Some(json!({"rev": w.rev, "id": id})), move |w, r| {
        w.screens.mods.add.adding = None;
        match r {
            Ok(v) => {
                changed(w);
                let added: Vec<_> = list(&v["added"]).iter().filter_map(Value::as_str).collect();
                // The mod itself is the last one; the ones before it are what it needs.
                let needed = &added[..added.len().saturating_sub(1)];
                let extra = if needed.is_empty() { String::new() } else { format!(" and {} it needs: {}", plural(needed.len(), "mod"), needed.join(", ")) };
                w.say(format!("Added {name}{extra}.{}", restart_note(w)));
            }
            Err((_, e)) => w.say(e),
        }
    });
}

// ---------- share the mod list ----------

fn draw_share(w: &mut Window) {
    if !w.screens.mods.share.open {
        return;
    }
    let mut s = std::mem::take(&mut w.screens.mods.share);
    let (mut copy, mut check, mut apply) = (false, false, false);
    let close = screen(&w.ctx, "Share the mod list", 640.0, |ui| {
        ui.add(Label::new(dim("Copy the mods that are on, with their versions, and send them to a friend. The list has no passwords or other settings.")).wrap());
        copy = ui.add(button("Copy my list")).clicked();
        ui.add_space(8.0);
        ui.separator();
        let title = ui.label("Use someone else's list");
        ScrollArea::vertical().id_salt("share text").max_height(200.0).show(ui, |ui| {
            let field = TextEdit::multiline(&mut s.text)
                .hint_text(RichText::new("Paste a mod list or a whole server config here").color(DIM))
                .font(mono(12.0))
                .margin(Margin::symmetric(12, 9))
                .desired_rows(9)
                .desired_width(f32::INFINITY);
            if ui.add(field).labelled_by(title.id).changed() {
                s.ready = None;
            }
        });
        ui.add(Label::new(dim(if s.note.is_empty() { NOTE } else { &s.note })).wrap());
        ui.horizontal(|ui| {
            check = ui.add_enabled(!s.checking, button("Show what changes")).clicked();
            if s.ready.is_some() {
                apply = ui.add_enabled(!s.using, main_button("Use this list")).clicked();
            }
        });
    });
    s.open = !close;
    w.screens.mods.share = s;
    if copy {
        copy_list(w);
    }
    if check {
        check_list(w);
    }
    if apply {
        use_list(w);
    }
}

fn copy_list(w: &mut Window) {
    let on: Vec<_> = w
        .mods
        .iter()
        .filter(|m| m["on"] == true)
        .map(|m| {
            let mut entry = json!({"modId": m["modId"], "name": m["name"]});
            if !text(m, "version").is_empty() {
                entry["version"] = m["version"].clone();
            }
            entry
        })
        .collect();
    w.ctx.copy_text(format!("{:#}", json!(on)));
    w.say("Copied.");
}

fn check_list(w: &mut Window) {
    if !w.edits.is_empty() {
        return w.say("Save or discard your mod changes first.");
    }
    w.screens.mods.share.checking = true;
    let asked = w.screens.mods.share.text.clone();
    w.ask("mods/import", Some(json!({"rev": w.rev, "text": asked})), move |w, r| {
        let s = &mut w.screens.mods.share;
        s.checking = false;
        if s.text != asked {
            return; // changed while we asked
        }
        match r {
            Ok(v) => {
                s.ready = (v["same"] != true).then_some(asked);
                s.note = if v["same"] == true { "That is the list you already have.".into() } else { list_changes(&v["changes"]) };
            }
            Err((_, e)) => (s.note, s.ready) = (e, None),
        }
    });
}

fn list_changes(c: &Value) -> String {
    let names = |key: &str, word: &str| {
        let names: Vec<_> = list(&c[key]).iter().filter_map(Value::as_str).collect();
        (!names.is_empty()).then(|| format!("{word} ({}): {}", names.len(), names.join(", ")))
    };
    let versions = c["versions"].as_u64().filter(|n| *n > 0).map(|n| format!("Changes {}", plural(n as usize, "mod version")));
    let parts: Vec<_> = [names("on", "Turns on"), names("off", "Turns off"), versions].into_iter().flatten().collect();
    if parts.is_empty() { "Only changes the order of your mods or details like their names".into() } else { parts.join(". ") }
}

fn use_list(w: &mut Window) {
    let Some(ready) = w.screens.mods.share.ready.clone() else { return };
    w.screens.mods.share.using = true;
    w.ask("mods/import", Some(json!({"rev": w.rev, "text": ready, "apply": true})), |w, r| {
        w.screens.mods.share.using = false;
        match r {
            Ok(_) => {
                w.screens.mods.share = Share::default();
                w.say(if w.state["running"] == true { "Saved. Restart the server to use it." } else { "Saved." });
                changed(w);
            }
            Err((_, e)) => w.say(e),
        }
    });
}

// ---------- presets ----------

/// The screen only opens once the presets are here.
fn load_presets(w: &mut Window, open: bool) {
    w.ask("presets", None, move |w, r| match r {
        Ok(v) => {
            let s = &mut w.screens.mods.presets;
            (s.rev, s.list) = (v["rev"].clone(), list(&v["presets"]).to_vec());
            s.open |= open;
        }
        Err((_, e)) => w.say(e),
    });
}

fn draw_presets(w: &mut Window) {
    if !w.screens.mods.presets.open {
        return;
    }
    let mut s = std::mem::take(&mut w.screens.mods.presets);
    let (mut used, mut delete, mut save) = (None, None, false);
    let close = screen(&w.ctx, "Presets", 640.0, |ui| {
        ui.add(Label::new(dim("A preset is a mod list with its scenario. Mods keep the versions you have now, and you can undo a switch.")).wrap());
        for p in &s.list {
            ui.separator();
            let name = text(p, "name");
            let same = p["same"] == true;
            ui.horizontal(|ui| {
                let room = ui.available_width() - 190.0;
                ui.vertical(|ui| {
                    ui.set_width(room);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    ui.add(Label::new(name).truncate());
                    let what = preset_about(p);
                    ui.add(Label::new(dim(&what)).truncate()).on_hover_text(what);
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if p["fixed"] != true && ui.add(danger_button("Delete")).clicked() {
                        delete = Some(name.to_string());
                    }
                    if ui.add_enabled(!same, button(if same { "In use" } else { "Use" })).clicked() {
                        used = Some(name.to_string());
                    }
                });
            });
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let clicked = ui.add_enabled(!s.name.trim().is_empty(), main_button("Save the current mods and scenario")).clicked();
                let field = ui.add(input(&mut s.name, "Name, for example Anizay").char_limit(60).desired_width(f32::INFINITY));
                field.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Name of the new preset"));
                save = clicked || field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            });
        });
    });
    s.open = !close;
    let name = s.name.trim().to_string();
    let taken = s.list.iter().any(|p| p["name"] == name.as_str());
    w.screens.mods.presets = s;
    if let Some(name) = used {
        preset(w, "use", name);
    }
    if let Some(name) = delete {
        w.confirm(format!("Delete the preset {name}? Your current mods stay as they are."), "Delete", |w| preset(w, "delete", name));
    }
    if save && !name.is_empty() {
        if taken {
            w.confirm(format!("Replace the preset {name}?"), "Replace", |w| preset(w, "save", name));
        } else {
            preset(w, "save", name);
        }
    }
}

/// Mod count, scenario and what using it would change.
fn preset_about(p: &Value) -> String {
    let count = p["mods"].as_u64().unwrap_or(0) as usize;
    let mut changes = p["changes"].clone();
    changes["settings"] = false.into(); // the scenario is already named
    let what = describe(&changes).map_or("same mods".into(), |d| d.trim_start_matches("Restoring ").to_string());
    let parts = [
        if count == 0 { String::new() } else { plural(count, "mod") },
        text(p, "scenario").to_string(),
        if p["same"] == true { String::new() } else { what },
    ];
    parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" · ")
}

fn preset(w: &mut Window, action: &'static str, name: String) {
    if !w.edits.is_empty() {
        return w.say("Save or discard your mod changes first.");
    }
    w.ask("presets", Some(json!({"rev": w.screens.mods.presets.rev, "action": action, "name": name})), move |w, r| {
        match r {
            Ok(_) if action == "use" => {
                changed(w);
                w.say(format!("Now using {name}.{}", restart_note(w)));
            }
            Ok(_) if action == "save" => {
                w.screens.mods.presets.name.clear();
                w.say(format!("Saved as {name}."));
            }
            Ok(_) => {}
            Err((_, e)) => w.say(e),
        }
        load_presets(w, false);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::tests::{shot, until, window};
    use egui_kittest::kittest::Queryable;
    use std::fs;

    #[test]
    fn search_results_are_shown() {
        let (mut h, dir) = window("add-mods");
        let on = text(&h.state().mods[0], "modId").to_string();
        h.get_by_label("Add mods").click();
        h.run_steps(5);
        let rows = json!([
            {"id": on, "name": "Already there", "author": "Greg", "version": "1.0.3", "summary": "A mod that is on.", "size": 2_400_000_000u64, "rating": 0.93, "ratings": 1},
            {"id": "0123456789ABCDEF", "name": "A very long mod name that goes on and on and on until it can't possibly fit in the row any more, ever", "author": "Ola",
             "version": "2.0.0", "summary": "Adds vehicles, weapons and a long description that has to wrap onto a second line so the row gets taller than usual.", "size": 300_000, "rating": 0.5, "ratings": 12},
        ]);
        let w = h.state_mut();
        w.looking = true;
        found(w, 1, Ok(json!({"count": 40, "mods": rows.clone()})));
        found(w, 2, Ok(json!({"count": 40, "mods": rows})));
        assert_eq!((w.screens.mods.add.found.len(), w.screens.mods.add.more), (2, true));
        h.run_steps(5);
        h.get_by_label("40 mods found");
        h.get_by_label("by Greg · 1.0.3 · 2.4 GB · 93% of 1 rating");
        h.get_by_label("by Ola · 2.0.0 · 1 MB · 50% of 12 ratings");
        h.get_by_label("Added");
        h.get_by_label("Show more");
        shot(&mut h, "add-mods");
        h.set_size(vec2(1060.0, 640.0));
        h.run_steps(5);
        shot(&mut h, "add-mods-small");
        h.state_mut().edits.insert(on, crate::window::Edit { on: false, version: String::new(), delete: false });
        h.get_by_label("Add").click();
        h.run_steps(5);
        h.get_by_label("Save or discard your other mod changes first.");
        assert!(h.state().screens.mods.add.adding.is_none());
        assert_eq!(encode("a b&ž"), "a%20b%26%C5%BE");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_list_is_copied_and_used() {
        let (mut h, dir) = window("share-mods");
        h.get_by_label("Share").click();
        h.run_steps(5);
        h.get_by_label("Copy my list").click();
        let copied = (0..5).find_map(|_| {
            h.step();
            h.output().platform_output.commands.iter().find_map(|c| match c {
                OutputCommand::CopyText(t) => Some(t.clone()),
                _ => None,
            })
        });
        let copied: Value = serde_json::from_str(&copied.expect("nothing was copied")).unwrap();
        assert_eq!(list(&copied).len(), h.state().mods.iter().filter(|m| m["on"] == true).count());
        h.get_by_label("Use someone else's list").focus();
        h.run_steps(2);
        h.get_by_label("Use someone else's list").type_text(r#"[{"modId":"0123456789ABCDEF","name":"Their tank","version":"1.0.0"}]"#);
        h.run_steps(5);
        h.get_by_label("Show what changes").click();
        until(&mut h, |w| w.screens.mods.share.ready.is_some());
        assert!(h.state().screens.mods.share.note.starts_with("Turns on (1): Their tank. Turns off ("));
        shot(&mut h, "share-mods");
        h.set_size(vec2(1060.0, 640.0));
        h.run_steps(5);
        shot(&mut h, "share-mods-small");
        h.get_by_label("Use this list").click();
        until(&mut h, |w| !w.screens.mods.share.open && w.mods.iter().filter(|m| m["on"] == true).count() == 1);
        assert!(fs::read_to_string(dir.join("config.json")).unwrap().contains("0123456789ABCDEF"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn presets_are_saved_used_and_deleted() {
        let (mut h, dir) = window("presets");
        let before = fs::read_to_string(dir.join("config.json")).unwrap();
        h.get_by_label("Presets").click();
        until(&mut h, |w| w.screens.mods.presets.open);
        h.get_by_label("Name of the new preset").focus();
        h.run_steps(2);
        h.get_by_label("Name of the new preset").type_text("Friday");
        h.run_steps(2);
        h.key_press(Key::Enter);
        until(&mut h, |w| w.screens.mods.presets.list.len() == 2 && w.screens.mods.presets.name.is_empty());
        h.get_by_label("In use");
        // The same name again asks first.
        h.state_mut().screens.mods.presets.name = "Friday".into();
        h.run_steps(2);
        h.get_by_label("Save the current mods and scenario").click();
        h.run_steps(5);
        h.get_by_label("Replace the preset Friday?");
        h.get_by_label("Cancel").click();
        h.run_steps(5);
        // The fixed preset without mods, then back.
        h.get_by_label("Use").click();
        until(&mut h, |w| w.mods.iter().all(|m| m["on"] != true) && w.screens.mods.presets.list.iter().any(|p| p["name"] == "Friday" && p["same"] == false));
        shot(&mut h, "presets");
        h.set_size(vec2(1060.0, 640.0));
        h.run_steps(5);
        shot(&mut h, "presets-small");
        h.get_by_label("Use").click();
        until(&mut h, |w| w.mods.iter().any(|m| m["on"] == true) && w.screens.mods.presets.list.iter().any(|p| p["name"] == "Friday" && p["same"] == true));
        assert_eq!(serde_json::from_str::<Value>(&before).unwrap()["game"]["mods"], serde_json::from_str::<Value>(&fs::read_to_string(dir.join("config.json")).unwrap()).unwrap()["game"]["mods"]);
        h.get_by_label("Delete").click();
        h.run_steps(5);
        h.get_by_label("Delete the preset Friday? Your current mods stay as they are.");
        h.get_all_by_label("Delete").last().unwrap().click();
        until(&mut h, |w| w.screens.mods.presets.list.len() == 1);
        fs::remove_dir_all(&dir).unwrap();
    }
}
