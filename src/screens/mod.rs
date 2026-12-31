//! Everything that opens over the main window. Each screen has its state, a way to open it, and a `draw` that does
//! nothing while it is closed.

pub mod admin;
pub mod automation;
pub mod helpers;
pub mod join;
pub mod log;
pub mod mods;
pub mod saves;
pub mod servers;
pub mod settings;
pub mod update;

use crate::window::Window;

#[derive(Default)]
pub struct Screens {
    pub admin: admin::State,
    pub automation: automation::State,
    pub helpers: helpers::State,
    pub join: join::State,
    pub log: log::State,
    pub mods: mods::State,
    pub saves: saves::State,
    pub servers: servers::State,
    pub settings: settings::State,
    pub update: update::State,
}

impl Screens {
    /// Another server was opened: only what isn't about one server stays.
    pub fn close_for_server(&mut self) {
        *self = Screens { servers: std::mem::take(&mut self.servers), helpers: std::mem::take(&mut self.helpers), update: std::mem::take(&mut self.update), ..Default::default() };
    }
}

pub fn draw(w: &mut Window) {
    admin::draw(w);
    automation::draw(w);
    join::draw(w);
    log::draw(w);
    mods::draw(w);
    saves::draw(w);
    servers::draw(w);
    helpers::draw(w);
    settings::draw(w);
    update::draw(w);
}
