//! The local port. It makes sure that only one Commander runs, and takes "show the window" from a second start.

use crate::desktop;
use crate::server::{App, FOR_TESTS, Res, VERSION, call};
use serde_json::{Value, json};
use std::io::Read;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use tiny_http::{Header, Method, Request, Response};

/// A browser tab that stayed open through the update from 0.5.0 shows this by itself.
const NOW_AN_APP: &str = "Commander is now an app with its own window. You can close this tab.";

/// For people who still start Commander with --web, or whose page just updated itself.
pub fn page_is_gone() -> String {
    let end = if cfg!(windows) { format!("taskkill /F /PID {}", std::process::id()) } else { format!("kill {}", std::process::id()) };
    let install = if cfg!(windows) {
        "irm https://raw.githubusercontent.com/GhostfazeRel/commander/main/install-server.ps1 | iex   (in PowerShell as administrator)"
    } else {
        "curl -fsSL https://raw.githubusercontent.com/GhostfazeRel/commander/main/install-server.sh | sh -s -- \"$(id -un)\""
    };
    format!(
        "The Commander page in the browser is gone since version 1.1.0. commander-server replaces it: you control this machine from the Commander window on your own PC.\n\n\
         Your Arma servers keep running, and so does their automation. To switch over:\n\n\
         1. End this program:  {end}\n\
         2. Install commander-server on this machine:  {install}\n\
         3. Paste the code it shows into Commander on your PC, under Servers > Add a cloud server.\n\n\
         It takes over your server list and automation from here."
    )
}

fn header<'a>(req: &'a Request, name: &'static str) -> &'a str {
    req.headers().iter().find(|h| h.field.equiv(name)).map_or("", |h| h.value.as_str())
}

/// Websites must not be able to reach this: check Host (DNS rebinding) and Origin.
fn allowed(req: &Request, port: u16) -> bool {
    let ok = |host: &str| host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}");
    let origin_ok = header(req, "Origin").strip_prefix("http://").is_some_and(ok);
    ok(header(req, "Host")) && (*req.method() == Method::Get || (origin_ok && header(req, "Content-Type") == "application/json"))
}

/// Everything the window can do, for tests/e2e.py. Never in a normal build, see FOR_TESTS.
fn for_tests(app: &Arc<App>, req: &mut Request) -> Res<Value> {
    let url = req.url().trim_start_matches("/api/").to_string();
    if *req.method() == Method::Get {
        return call(app, &url, None);
    }
    let mut text = String::new();
    let read = req.as_reader().take(1 << 20).read_to_string(&mut text);
    let Some(body) = read.ok().and_then(|_| serde_json::from_str(&text).ok()) else { return Err((400, "Bad request".into())) };
    call(app, &url, Some(&body))
}

/// `show` wakes the window. None with --web, which has no window.
fn answer(req: &Request, show: Option<&Sender<()>>) -> (u16, &'static str, String) {
    let path = req.url().split('?').next().unwrap_or_default();
    let about = || if show.is_some() { NOW_AN_APP.to_string() } else { page_is_gone() };
    match (req.method(), path, show) {
        (Method::Post, "/show", Some(show)) => {
            desktop::show(show);
            (200, "text/plain", "ok".into())
        }
        (Method::Get, "/", _) => (200, "text/plain; charset=utf-8", about()),
        // An old page waits after "Update" until this names the new version, then loads "/" again.
        // An error would leave it at "Installing..." for a minute and then claim that Commander didn't come back.
        (Method::Get, "/api/update", _) => (200, "application/json", json!({"error": about(), "current": VERSION}).to_string()),
        _ if path.starts_with("/api/") => (410, "application/json", json!({"error": about()}).to_string()),
        _ => (404, "text/plain", "Not found".into()),
    }
}

pub fn handle(app: &Arc<App>, mut req: Request, show: Option<&Sender<()>>) {
    let (status, kind, body) = if !allowed(&req, app.port) {
        (403, "text/plain", "Forbidden".to_string())
    } else if FOR_TESTS && req.url().starts_with("/api/") && show.is_some() {
        match for_tests(app, &mut req) {
            Ok(v) => (200, "application/json", v.to_string()),
            Err((code, msg)) => (code, "application/json", json!({"error": msg}).to_string()),
        }
    } else {
        answer(&req, show)
    };
    let mut res = Response::from_string(body).with_status_code(status);
    for (k, v) in [("Content-Type", kind), ("Cache-Control", "no-store"), ("X-Frame-Options", "DENY")] {
        res.add_header(Header::from_bytes(k, v).expect("static header"));
    }
    let _ = req.respond(res);
}
