//! commander-server: keeps Arma Reforger servers going on a machine without a desktop, for the Commander on its owner's PC.

use commander::access::{find_address, owner_code};
use commander::link;
use commander::server::*;
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::{env, fs, process, thread};

const NAME: &str = "commander-server";
const HELP: &str = "commander-server               run it (its installer makes it start with the machine)
commander-server code          show a new code for Commander on your PC
    --address NAME             the address in the code, if the one found is wrong
commander-server --port 9000   use another port than 8792
commander-server --version";

fn quit(why: &str) -> ! {
    eprintln!("{why}");
    process::exit(1)
}

/// Programs from the internet with full control of the machine are a bad idea, and so are Arma servers.
#[cfg(unix)]
fn is_root() -> bool {
    unsafe extern "C" {
        fn geteuid() -> u32;
    }
    // SAFETY: takes nothing and always works.
    unsafe { geteuid() == 0 }
}
/// New files, also those of the Arma servers, are for this user only: they hold passwords and players' addresses.
#[cfg(unix)]
fn keep_private() {
    unsafe extern "C" {
        fn umask(mask: u32) -> u32;
    }
    // SAFETY: takes a number and always works.
    unsafe { umask(0o077) };
}
#[cfg(windows)]
fn keep_private() {} // the installer protects the folder

#[cfg(windows)]
fn is_root() -> bool {
    false // the installer starts it with a system account that has few rights
}

fn code(args: &[String]) {
    let address = match args.iter().position(|a| a == "--address") {
        Some(i) => args.get(i + 1).cloned().unwrap_or_default(),
        None => find_address(),
    };
    if !link::valid_host(&address) {
        quit("Can't find this machine's address. Give it yourself: commander-server code --address 203.0.113.7");
    }
    let folder = settings_folder(NAME);
    let code = owner_code(&folder, &address).unwrap_or_else(|(_, e)| quit(&e));
    let port = link::Code::parse(&code).map_or(link::PORT, |c| c.port);
    println!("\nIn Commander on your PC, open Servers > Add a cloud server and paste this. It works once, for 10 minutes:\n\n{code}\n");
    println!("Commander will connect to {address}, TCP port {port}. If this machine has a firewall, also at your provider, open that port there.");
    if TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(2)).is_err() {
        println!("\nBut commander-server isn't running right now, so the code can't be used yet. Start it first.");
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    if small_start(&args) {
        return;
    }
    if args.iter().any(|a| ["--help", "-h", "help"].contains(&a.as_str())) {
        return println!("{HELP}");
    }
    if is_root() {
        quit("commander-server doesn't run as root. Its installer makes it run as a normal user, or use: sudo -u NAME commander-server");
    }
    if args.first().is_some_and(|a| a == "code") {
        return code(&args);
    }
    let Ok(port) = port_option(&args) else {
        eprintln!("{HELP}");
        process::exit(2);
    };
    keep_private();
    let folder = settings_folder(NAME);
    let list = folder.join("servers.json");
    // Someone who used `commander --web` on this machine keeps their servers and automation.
    let before = settings_folder("commander").join("servers.json");
    if !list.exists() && before.is_file() {
        let _ = fs::create_dir_all(&folder).and_then(|_| fs::copy(&before, &list));
    }
    let mut app = App::load(0, list, &usual_places());
    app.program = NAME;
    let app = Arc::new(app);
    if let Some(port) = port.filter(|p| *p != app.access.port())
        && let Err((_, e)) = app.access.set_port(port)
    {
        quit(&e);
    }
    if let Ok(program) = env::current_exe() {
        let _ = fs::remove_file(old_program(&program, NAME)); // left behind by an update on Windows
    }
    // After an update the old process may still hold the port.
    let (begin, restarted) = (Instant::now(), args.iter().any(|a| a == "--restarted"));
    while let Err((_, e)) = app.share_again() {
        if !restarted || begin.elapsed() > Duration::from_secs(10) {
            quit(&e);
        }
        thread::sleep(Duration::from_millis(200));
    }
    app.clear_moves("");
    watch_all(&app);
    println!("commander-server {VERSION} listens on TCP port {}. \"commander-server code\" shows a code for Commander on your PC.", app.access.port());
    loop {
        thread::park();
    }
}
