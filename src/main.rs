//! Commander: local control panel for Arma Reforger dedicated servers and games hosted from the game itself (LAN games).
// No console window on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[allow(dead_code)] // until main uses it
mod screens;
mod server;
mod theme;
mod web;
#[allow(dead_code)] // until main uses it
mod window;

use server::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::{env, fs, thread};
use tiny_http::Server;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version") {
        return println!("{VERSION}");
    }
    #[cfg(windows)]
    if let [flag, pid] = &args[..]
        && flag == "--ctrl-c"
    {
        std::process::exit(if pid.parse().is_ok_and(send_ctrl_c) { 0 } else { 1 });
    }
    // Whatever started us may ignore Ctrl+C, and servers would inherit that and never stop.
    // SAFETY: a null handler with 0 only switches normal Ctrl+C handling back on.
    #[cfg(windows)]
    unsafe {
        SetConsoleCtrlHandler(std::ptr::null(), 0);
    }
    // Started again by an update: the page is already open, and the old process may still hold the port.
    let restarted = args.iter().any(|a| a == "--restarted");
    // On Windows people start it with a double-click, so it always opens the page.
    let background = args.iter().any(|a| a == "--background");
    let open = !restarted && !background && (cfg!(windows) || args.iter().any(|a| a == "--open"));
    let port = match args.iter().position(|a| a == "--port").map(|i| args.get(i + 1).and_then(|p| p.parse().ok())) {
        None => DEFAULT_PORT,
        Some(Some(p)) => p,
        Some(None) => {
            eprintln!("Usage: commander [--open | --background] [--port NUMBER] [--version]");
            std::process::exit(2);
        }
    };
    let url = format!("http://127.0.0.1:{port}/");
    let browser = || {
        if open {
            open_browser(&url);
        }
    };
    let begin = Instant::now();
    let bound = loop {
        match std::net::TcpListener::bind(("127.0.0.1", port)) {
            Err(_) if restarted && begin.elapsed() < Duration::from_secs(10) => thread::sleep(Duration::from_millis(100)),
            result => break result,
        }
    };
    if let (Ok(_), Ok(program)) = (&bound, env::current_exe()) {
        let _ = fs::remove_file(old_program(&program)); // left behind by an update on Windows
    }
    let listener = match bound {
        Ok(l) => l,
        Err(e) => {
            // Usually the panel is already running, so just show it.
            eprintln!("Can't use port {port}: {e}");
            browser();
            std::process::exit(if open { 0 } else { 1 });
        }
    };
    let server = Arc::new(Server::from_listener(listener, None).expect("start web server"));
    let settings = env::var_os(if cfg!(windows) { "APPDATA" } else { "XDG_CONFIG_HOME" }).map_or_else(|| home().join(".config"), PathBuf::from);
    let mut usual_places = vec![home().join("reforger-server"), home().join("arma-reforger-server")];
    let steam = "steamapps/common/Arma Reforger Server";
    match env::var_os("ProgramFiles(x86)") {
        Some(programs) => usual_places.push(Path::new(&programs).join("Steam").join(steam)),
        None => usual_places.push(home().join(".local/share/Steam").join(steam)),
    }
    let app = Arc::new(App::load(port, settings.join("commander/servers.json"), &usual_places));
    println!("Commander: {url}");
    browser();
    watch_all(&app);
    // Several workers, because a restart keeps one busy until the server has stopped.
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let (server, app) = (server.clone(), app.clone());
            thread::spawn(move || {
                while let Ok(req) = server.recv() {
                    web::handle(&app, req);
                }
            })
        })
        .collect();
    for w in workers {
        let _ = w.join();
    }
}
