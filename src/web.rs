//! The page in the browser, for using Commander over SSH. Without --web the port only takes "show the window".

use crate::desktop;
use crate::server::{App, Res, VERSION, call};
use serde_json::{Value, json};
use std::io::Read;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use tiny_http::{Header, Method, Request, Response};

const PAGE: &str = include_str!("index.html");
/// A browser tab that stayed open through the update from 0.5.0 shows this by itself.
const NOW_AN_APP: &str = "Commander is now an app with its own window. You can close this tab.";

fn header<'a>(req: &'a Request, name: &'static str) -> &'a str {
    req.headers().iter().find(|h| h.field.equiv(name)).map_or("", |h| h.value.as_str())
}

/// Other websites must not be able to drive the panel: check Host (DNS rebinding) and Origin.
fn allowed(req: &Request, port: u16) -> bool {
    let ok = |host: &str| host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}");
    let origin_ok = header(req, "Origin").strip_prefix("http://").is_some_and(ok);
    ok(header(req, "Host"))
        && (*req.method() == Method::Get || (origin_ok && header(req, "Content-Type") == "application/json"))
}

fn route(app: &Arc<App>, req: &mut Request) -> Res<Value> {
    let url = req.url().to_string();
    let Some(url) = url.strip_prefix("/api/") else { return Err((404, "Not found".into())) };
    if *req.method() == Method::Get {
        return call(app, url, None);
    }
    let mut text = String::new();
    let read = req.as_reader().take(1 << 20).read_to_string(&mut text);
    let Some(body) = read.ok().and_then(|_| serde_json::from_str(&text).ok()) else { return Err((400, "Bad request".into())) };
    call(app, url, Some(&body))
}

/// What the port answers without --web.
fn app_only(req: &Request, show: &Sender<()>) -> (u16, &'static str, String) {
    let path = req.url().split('?').next().unwrap_or_default();
    match (req.method(), path) {
        (Method::Post, "/show") => {
            desktop::show(show);
            (200, "text/plain", "ok".into())
        }
        (Method::Get, "/") => (200, "text/plain; charset=utf-8", NOW_AN_APP.into()),
        // The 0.5.0 page waits after "Update" until this names the new version, then loads "/" again.
        // An error would leave it at "Installing..." for a minute and then claim that Commander didn't come back.
        (Method::Get, "/api/update") => (200, "application/json", json!({"error": NOW_AN_APP, "current": VERSION}).to_string()),
        _ if path.starts_with("/api/") => (410, "application/json", json!({"error": NOW_AN_APP}).to_string()),
        _ => (404, "text/plain", "Not found".into()),
    }
}

/// `show` is set without --web, and wakes the window.
pub fn handle(app: &Arc<App>, mut req: Request, show: Option<&Sender<()>>) {
    let (status, kind, body) = if !allowed(&req, app.port) {
        (403, "text/plain", "Forbidden".to_string())
    } else if let Some(show) = show {
        app_only(&req, show)
    } else if *req.method() == Method::Get && req.url() == "/" {
        (200, "text/html; charset=utf-8", PAGE.replace("{VERSION}", VERSION))
    } else {
        match route(app, &mut req) {
            Ok(v) => (200, "application/json", v.to_string()),
            Err((code, msg)) => (code, "application/json", json!({"error": msg}).to_string()),
        }
    };
    let mut res = Response::from_string(body).with_status_code(status);
    // DENY framing, so a website can't trick a click on Stop.
    for (k, v) in [("Content-Type", kind), ("Cache-Control", "no-store"), ("X-Frame-Options", "DENY")] {
        res.add_header(Header::from_bytes(k, v).expect("static header"));
    }
    let _ = req.respond(res);
}
