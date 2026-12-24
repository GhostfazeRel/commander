//! The desktop window. It gets everything through `server::call`, like the page.

use crate::server::App;
use std::sync::Arc;

/// Show the window and wait until it is closed. Can be called again after that. Main thread only.
pub fn open(_app: &Arc<App>) -> Result<(), String> {
    Err("not built yet".into())
}

/// Bring the open window to the front. False if there is none. Works from every thread.
pub fn focus() -> bool {
    false
}
