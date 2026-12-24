//! Commander: local control panel for Arma Reforger dedicated servers and games hosted from the game itself (LAN games).
// No console window on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod desktop;
mod screens;
mod server;
mod theme;
mod web;
mod window;

use server::*;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use std::{env, fs, thread};
use sysinfo::{Pid, ProcessesToUpdate, System};
use tiny_http::Server;

/// How to start, from the program's options.
#[derive(Debug, PartialEq)]
struct Start {
    /// The page in the browser instead of the window, for using Commander over SSH.
    web: bool,
    background: bool,
    /// An update started us, because someone pressed Update. They want to see it again.
    updated: bool,
    window: bool,
    browser: bool,
}

/// `replaced` says that this process was already running when its program file was written.
fn start(args: &[String], replaced: bool) -> Start {
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let (web, background, restarted) = (has("--web"), has("--background"), has("--restarted"));
    let updated = restarted || replaced;
    // After an update the page or window is already there.
    let browser = web && has("--open") && !restarted && !background;
    Start { web, background, updated, window: !web && (!background || updated), browser }
}

/// An update on Linux, also one done by 0.5.0, puts the new program into the running process without telling it.
fn replaced() -> bool {
    let pid = Pid::from_u32(std::process::id());
    let Ok(mut system) = System::new() else { return false };
    system.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);
    let written = env::current_exe().and_then(fs::metadata).and_then(|m| m.modified());
    let written = written.ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    cfg!(unix) && system.process(pid).is_some_and(|p| written > p.start_time() + 1)
}

/// Ask the Commander that holds the port to show its window.
fn ask_to_show(port: u16) -> bool {
    let Ok(mut c) = TcpStream::connect(("127.0.0.1", port)) else { return false };
    let _ = c.set_read_timeout(Some(Duration::from_secs(5)));
    let host = format!("127.0.0.1:{port}");
    desktop::allow_focus();
    let request = format!(
        "POST /show HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\nContent-Type: application/json\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    let mut answer = String::new();
    c.write_all(request.as_bytes()).is_ok() && BufReader::new(c).read_line(&mut answer).is_ok() && answer.split(' ').nth(1) == Some("200")
}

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
    // Started again by an update: the old process may still hold the port.
    let restarted = args.iter().any(|a| a == "--restarted");
    let how = start(&args, replaced());
    let port = match args.iter().position(|a| a == "--port").map(|i| args.get(i + 1).and_then(|p| p.parse().ok())) {
        None => DEFAULT_PORT,
        Some(Some(p)) => p,
        Some(None) => {
            eprintln!("Usage: commander [--background] [--web [--open]] [--port NUMBER] [--version]");
            std::process::exit(2);
        }
    };
    let url = format!("http://127.0.0.1:{port}/");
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
            // Usually Commander is already running, so just show it.
            if !how.web && !how.background && ask_to_show(port) {
                std::process::exit(0);
            }
            eprintln!("Can't use port {port}: {e}");
            // Whatever holds it has no window to show: --web, or a version before 1.0.0. Both have a page.
            let open = if how.web { how.browser } else { !how.background };
            if open {
                open_browser(&url);
            }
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
    let (show, shows) = mpsc::channel();
    if !how.web {
        desktop::start(app.clone(), show.clone());
    }
    watch_all(&app);
    // Several workers, because a restart keeps one busy until the server has stopped.
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let (server, app, show) = (server.clone(), app.clone(), (!how.web).then(|| show.clone()));
            thread::spawn(move || {
                while let Ok(req) = server.recv() {
                    web::handle(&app, req, show.as_ref());
                }
            })
        })
        .collect();
    if how.web {
        println!("Commander: {url}");
        if how.browser {
            open_browser(&url);
        }
        for w in workers {
            let _ = w.join();
        }
        return;
    }
    if how.window {
        let _ = show.send(());
    }
    // Only a start by hand ends without a window. In the background and after an update the automation goes on.
    let mut give_up = how.window && !how.background && !how.updated;
    // Windows must be opened on the main thread, one after the other. Closing one leaves Commander running.
    for () in &shows {
        if let Err(e) = window::open(&app) {
            desktop::no_window(&e);
            if give_up {
                desktop::remove();
                std::process::exit(1);
            }
        }
        give_up = false;
        while shows.try_recv().is_ok() {} // asked for while it was opening
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_pick_window_or_page() {
        let how = |args: &str, replaced| start(&args.split_whitespace().map(String::from).collect::<Vec<_>>(), replaced);
        // window, browser
        let looks = |args, replaced| (how(args, replaced).window, how(args, replaced).browser);
        assert_eq!(looks("", false), (true, false));
        assert_eq!(looks("--open", false), (true, false)); // the app launcher entry
        assert_eq!(looks("--background --port 8791", false), (false, false)); // start with the computer
        assert_eq!(looks("--background --restarted", false), (true, false)); // updated on Windows
        assert_eq!(looks("--background", true), (true, false)); // updated on Linux
        assert_eq!(looks("--web", false), (false, false));
        assert_eq!(looks("--web --open", false), (false, true));
        assert_eq!(looks("--web --open --restarted", false), (false, false));
        assert!(how("--restarted", false).updated && !how("", false).updated);
    }
}
