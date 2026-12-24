//! The page in the browser, for using Commander over SSH.

use crate::server::{App, Res, VERSION, call};
use serde_json::{Value, json};
use std::io::Read;
use std::sync::Arc;
use tiny_http::{Header, Method, Request, Response};

const PAGE: &str = include_str!("index.html");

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

pub fn handle(app: &Arc<App>, mut req: Request) {
    let (status, kind, body) = if !allowed(&req, app.port) {
        (403, "text/plain", "Forbidden".to_string())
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
