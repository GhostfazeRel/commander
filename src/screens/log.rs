//! The full log of a run, live.

use crate::theme::*;
use crate::window::{Window, list, plural, run_name, text};
use eframe::egui::*;
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub struct State {
    open: bool,
    /// Counts openings, so each one starts at the end of the log again.
    opened: u32,
    run: String,
    /// The byte to read from next.
    next: u64,
    lines: Vec<String>,
    asking: bool,
    asked: Option<Instant>,
    more: bool,
    trouble: String,
    find: String,
    errors: bool,
    /// The lines that pass the filter, and what the filter was. Only new lines are looked at each time.
    hits: Vec<usize>,
    filtered: usize,
    filter: (String, bool),
}

impl State {
    fn filter(&mut self) {
        let filter = (self.find.to_lowercase(), self.errors);
        if filter != self.filter {
            (self.filter, self.filtered) = (filter, 0);
            self.hits.clear();
        }
        let (q, errors) = &self.filter;
        for (i, line) in self.lines.iter().enumerate().skip(self.filtered) {
            if (!errors || is_error(line)) && (q.is_empty() || line.to_lowercase().contains(q)) {
                self.hits.push(i);
            }
        }
        self.filtered = self.lines.len();
    }
}

fn is_error(line: &str) -> bool {
    line.split_whitespace().nth(2).is_some_and(|w| w.starts_with("(E):") || w.starts_with("(F):"))
}

pub fn open(w: &mut Window) {
    let s = &mut w.screens.log;
    (s.open, s.opened, s.asked, s.more) = (true, s.opened + 1, None, false);
}

pub fn draw(w: &mut Window) {
    if !w.screens.log.open {
        return;
    }
    let mut s = std::mem::take(&mut w.screens.log);
    // The run that the main window shows: the picked one, or the newest.
    let run = text(&w.log, "run");
    if run != s.run {
        (s.run, s.next, s.asked, s.more, s.filtered) = (run.to_string(), 0, None, false, 0);
        s.lines.clear();
        s.hits.clear();
    }
    if !s.run.is_empty() && !s.asking && (s.more || s.asked.is_none_or(|t| t.elapsed() >= EVERY)) {
        (s.asking, s.asked) = (true, Some(Instant::now()));
        let (run, from) = (s.run.clone(), s.next);
        w.ask(&format!("lines?run={run}&from={from}"), None, move |w, r| {
            let s = &mut w.screens.log;
            (s.asking, s.more) = (false, false);
            if s.run != run || s.next != from {
                return;
            }
            match r {
                Ok(v) => {
                    s.trouble.clear();
                    if let Some(next) = v["next"].as_u64().filter(|n| *n > from) {
                        (s.next, s.more) = (next, v["more"] == true);
                        s.lines.extend(text(&v, "text").lines().map(String::from));
                    }
                }
                Err((_, e)) => s.trouble = e,
            }
        });
    }
    w.ctx.request_repaint_after(EVERY);
    s.filter();

    let title = if s.run.is_empty() || list(&w.log["runs"]).is_empty() { "Full log".to_string() } else { format!("Full log, {}", run_name(&s.run)) };
    let ctx = w.ctx.clone();
    let close = screen(&ctx, &title, 1200.0, |ui| {
        ui.horizontal(|ui| {
            let field = ui.add(input(&mut s.find, "Find in the log").desired_width(320.0));
            field.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Find in the log"));
            ui.add_space(8.0);
            switch(ui, &mut s.errors, "Only errors");
            ui.label(dim("Only errors"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled(!s.hits.is_empty(), button("Copy")).on_hover_text("Copy the lines shown here").clicked() {
                    ui.ctx().copy_text(s.hits.iter().map(|i| s.lines[*i].as_str()).collect::<Vec<_>>().join("\n"));
                    w.say(format!("Copied {}.", plural(s.hits.len(), "line")));
                }
            });
        });
        // What is left of the window under the title, the controls above and the note below.
        let bar = if w.draw_starting(ui) { 44.0 } else { 0.0 };
        let height = (ui.ctx().content_rect().height() - 120.0 - 44.0 - 110.0 - bar).max(120.0);
        Frame::new().fill(BG).stroke(Stroke::new(1.0, LINE)).corner_radius(4).inner_margin(10).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let row = ui.fonts_mut(|f| f.row_height(&mono(12.0)));
            ScrollArea::vertical()
                .id_salt(("log lines", s.opened, &s.run))
                .max_height(height)
                .min_scrolled_height(height)
                .auto_shrink(false)
                .stick_to_bottom(true)
                .show_rows(ui, row, s.hits.len(), |ui, rows| {
                    for &i in &s.hits[rows] {
                        // Cut at the edge; egui shows the whole line on hover.
                        ui.add(Label::new(RichText::new(&s.lines[i]).font(mono(12.0))).truncate());
                    }
                });
        });
        let note = if s.trouble.is_empty() { format!("{}. New lines appear by themselves; scroll up to stop following.", plural(s.hits.len(), "line")) } else { s.trouble.clone() };
        ui.label(dim(note));
    });
    s.open = !close;
    if close {
        // A big log is not worth keeping while nobody looks.
        (s.run, s.lines, s.hits) = Default::default();
    }
    w.screens.log = s;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::tests::{shot, until, window};
    use egui_kittest::kittest::Queryable;
    use std::fs::{self, OpenOptions};
    use std::io::Write;

    #[test]
    fn follows_searches_and_copies_a_long_log() {
        let (mut h, dir) = window("log");
        let path = dir.join("profile/logs/logs_2026-12-24_18-30-00/console.log");
        let mut text: String = (0..40_000).map(|i| format!("18:30:01.000  DEFAULT      : line number {i}\n")).collect();
        text += &format!("18:31:00.000 SCRIPT    (E): a very long error {}\n", "that goes on ".repeat(60));
        fs::write(&path, &text).unwrap();
        h.get_by_label("Full log").click();
        // More than one piece of 1 MB.
        until(&mut h, |w| w.screens.log.lines.len() == 40_001);
        h.get_by_label("40001 lines. New lines appear by themselves; scroll up to stop following.");
        h.get_by_label_contains("line number 39999");
        shot(&mut h, "log");

        writeln!(OpenOptions::new().append(true).open(&path).unwrap(), "18:32:00.000  RPL          : the newest line").unwrap();
        h.state_mut().screens.log.asked = None;
        until(&mut h, |w| w.screens.log.lines.len() == 40_002);
        h.get_by_label_contains("the newest line");

        // Scrolled up, new lines don't pull the view down.
        let over = h.get_by_label_contains("the newest line").rect().center();
        h.hover_at(over);
        h.event(Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, 2000.0), modifiers: Modifiers::NONE, phase: TouchPhase::Move, source: MouseWheelSource::Unknown });
        h.run_steps(30);
        assert!(h.query_by_label_contains("the newest line").is_none());
        writeln!(OpenOptions::new().append(true).open(&path).unwrap(), "18:33:00.000  RPL          : one more").unwrap();
        h.state_mut().screens.log.asked = None;
        until(&mut h, |w| w.screens.log.lines.len() == 40_003);
        assert!(h.query_by_label_contains("one more").is_none());

        h.get_by_role_and_label(Role::Switch, "Only errors").click();
        h.run_steps(5);
        assert_eq!(h.state().screens.log.hits, [40_000]);
        shot(&mut h, "log-errors");
        h.get_by_label("Copy").click();
        h.run_steps(5);
        h.get_by_label("Copied 1 line.");

        h.state_mut().screens.log.errors = false;
        h.state_mut().screens.log.find = "NUMBER 123".into();
        h.run_steps(5);
        assert_eq!(h.state().screens.log.hits.len(), 111);
        h.set_size(vec2(1060.0, 640.0));
        h.run_steps(10);
        shot(&mut h, "log-small");
        fs::remove_dir_all(&dir).unwrap();
    }
}
