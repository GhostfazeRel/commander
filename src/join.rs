//! Finds out why friends can't join a server, as far as this computer can tell.

use crate::access::{is_public, own_address, public_address};
use crate::server::*;
use serde_json::{Value, json};
use std::net::{IpAddr, UdpSocket};

/// What was found out about the server and this computer.
#[derive(Default)]
struct Facts {
    running: bool,
    starting: bool,
    needs_restart: bool,
    players: u64,
    /// Whether a program here uses the server's port.
    port_used: bool,
    /// Whether "bindAddress" is an address of this computer.
    bind_works: bool,
    own: Option<IpAddr>,
    public: Option<IpAddr>,
}

const OK: &str = "ok";
const BAD: &str = "bad";
/// Fine, but good to know. Also what can't be checked from here.
const NOTE: &str = "note";

fn port(config: &Value, key: &str) -> Option<u64> {
    config[key].as_u64().filter(|p| (1..=65535).contains(p))
}

/// Every check as (state, title, text).
fn checks(config: &Value, f: &Facts) -> Vec<(&'static str, String, String)> {
    let game = &config["game"];
    let bind = port(config, "bindPort").unwrap_or(2001);
    let public_port = port(config, "publicPort").unwrap_or(bind);
    let mut out = vec![];
    let mut say = |state, title: &str, text: String| out.push((state, title.to_string(), text));

    match (f.running, f.starting) {
        (false, _) => say(BAD, "The server is off", "Start it, and wait until it says Running.".into()),
        (_, true) => say(BAD, "The server is still starting", "Nobody can join before it says Running. With many mods that can take a while.".into()),
        _ => say(OK, "The server is running", String::new()),
    }
    let address = text(config, "bindAddress").trim();
    let only_here = address == "localhost" || address.parse::<IpAddr>().is_ok_and(|a| a.is_loopback());
    if only_here {
        say(BAD, "Only this computer can reach the server", format!("Its config says \"bindAddress\": \"{address}\". Make that empty."));
    } else if !f.bind_works {
        say(BAD, "The server's address is wrong", format!("Its config says \"bindAddress\": \"{address}\", which is not an address of this computer. Make it empty."));
    }
    match (f.running && !f.starting, f.port_used) {
        (true, true) => say(OK, "The server listens for players", format!("On UDP port {bind}.")),
        (true, false) if f.bind_works => say(BAD, "The server doesn't listen for players", format!("Nothing uses UDP port {bind}. Restart the server, and look under Problems if it stays like this.")),
        (false, true) if !f.running => say(BAD, "Another program uses the server's port", format!("Something else has UDP port {bind}. Close it, or give this server another port.")),
        _ => {}
    }
    if f.needs_restart {
        say(NOTE, "Saved changes are not used yet", "Restart the server, so that it uses its new settings and mods.".into());
    }
    let typed = text(config, "publicAddress").trim();
    if let (Ok(typed), Some(real)) = (typed.parse::<IpAddr>(), f.public)
        && typed != real
        && !typed.is_unspecified()
    {
        say(BAD, "The server tells players an old address", format!("Its config says \"publicAddress\": \"{typed}\", but this internet connection has {real}. Make it empty."));
    }
    let most = setting(game, "maxPlayers").as_u64().unwrap_or(64);
    if f.running && f.players >= most {
        say(BAD, "The server is full", format!("{} of {most} players are on. Raise the limit in Settings.", f.players));
    }
    let direct = f.public.map_or(String::new(), |a| format!(" They can use Direct Join with {}.", at(a, public_port)));
    if setting(game, "visible") == false {
        say(NOTE, "The server is hidden", format!("Friends don't find it in the game's list.{direct}"));
    }
    if !text(game, "password").is_empty() {
        say(NOTE, "There is a password", "Friends need it to join.".into());
    }
    let platforms = game["supportedPlatforms"].as_array().map_or(&[][..], |a| a);
    let console = platforms.iter().filter_map(Value::as_str).any(|p| p != "PLATFORM_PC");
    if game["crossPlatform"] != true && !console {
        say(NOTE, "Only players on a PC can join", "Friends on Xbox or PlayStation can't. The config decides that with \"crossPlatform\".".into());
    }
    match (f.own, f.public) {
        (Some(own), _) if is_public(own) => {
            say(NOTE, "Open the port in the firewall", format!("Players need UDP port {public_port}. Many providers have a second firewall on their website. This can't be checked from here."));
        }
        (own, public) => {
            let to = own.map_or("this computer".into(), |a| a.to_string());
            let inside = if public_port == bind { String::new() } else { format!(", as port {bind} on this computer") };
            let shared = public.map_or(String::new(), |a| format!(" If your router's own page shows another internet address than {a}, your provider shares it between customers, and friends can't reach you. Ask them for an address of your own."));
            say(NOTE, "Open the port in your router", format!("Friends outside your home need UDP port {public_port} forwarded to {to}{inside}. Also allow the server in this computer's firewall. This can't be checked from here.{shared}"));
        }
    }
    out
}

fn at(address: IpAddr, port: u64) -> String {
    if address.is_ipv6() { format!("[{address}]:{port}") } else { format!("{address}:{port}") }
}

impl Panel {
    /// Everything that can keep friends out. Asks the internet for this connection's address.
    pub(crate) fn join_check(&self) -> Res<Value> {
        let (config, _) = self.read_config()?;
        let state = self.state()?;
        let running = state["running"] == true;
        let bind = port(&config, "bindPort").unwrap_or(2001);
        let address = match text(&config, "bindAddress").trim() {
            "" => "0.0.0.0",
            a => a,
        };
        let own = own_address();
        let facts = Facts {
            running,
            starting: running && self.is_starting(),
            needs_restart: state["needsRestart"] == true,
            players: state["players"].as_array().map_or(0, |p| p.len() as u64),
            bind_works: UdpSocket::bind((address, 0)).is_ok(),
            port_used: UdpSocket::bind((address, bind as u16)).is_err(),
            own,
            public: public_address(own).and_then(|a| a.parse().ok()),
        };
        let list: Vec<_> = checks(&config, &facts).into_iter().map(|(state, title, text)| json!({"state": state, "title": title, "text": text})).collect();
        let outside = port(&config, "publicPort").unwrap_or(bind);
        let near = facts.own.filter(|a| !is_public(*a)).map(|a| at(a, bind));
        Ok(json!({"checks": list, "address": facts.public.map(|a| at(a, outside)), "near": near}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fine() -> Facts {
        let home = Some("192.168.1.5".parse().unwrap());
        Facts { running: true, port_used: true, bind_works: true, own: home, public: Some("203.0.113.7".parse().unwrap()), ..Default::default() }
    }
    fn wrong(config: Value, f: &Facts) -> Vec<String> {
        checks(&config, f).into_iter().filter(|c| c.0 == BAD).map(|c| c.1).collect()
    }

    #[test]
    fn a_good_server_has_nothing_wrong() {
        let config = json!({"bindPort": 2001, "publicPort": 2010, "game": {"name": "x"}});
        assert!(wrong(config.clone(), &fine()).is_empty());
        let router = checks(&config, &fine()).pop().unwrap();
        assert_eq!((router.0, router.1.as_str()), (NOTE, "Open the port in your router"));
        assert!(router.2.contains("UDP port 2010 forwarded to 192.168.1.5, as port 2001"), "{}", router.2);
        let rented = Facts { own: fine().public, ..fine() };
        assert_eq!(checks(&config, &rented).pop().unwrap().1, "Open the port in the firewall");
    }

    #[test]
    fn finds_what_keeps_friends_out() {
        let config = |more: Value| {
            let mut c = json!({"bindPort": 2001, "game": {"maxPlayers": 2}});
            c.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            c
        };
        let plain = config(json!({}));
        assert_eq!(wrong(plain.clone(), &Facts { running: false, port_used: false, ..fine() }), ["The server is off"]);
        assert_eq!(wrong(plain.clone(), &Facts { running: false, ..fine() }), ["The server is off", "Another program uses the server's port"]);
        assert_eq!(wrong(plain.clone(), &Facts { starting: true, port_used: false, ..fine() }), ["The server is still starting"]);
        assert_eq!(wrong(plain.clone(), &Facts { port_used: false, ..fine() }), ["The server doesn't listen for players"]);
        assert_eq!(wrong(plain, &Facts { players: 2, ..fine() }), ["The server is full"]);
        assert_eq!(wrong(config(json!({"bindAddress": "127.0.0.1"})), &fine()), ["Only this computer can reach the server"]);
        assert_eq!(wrong(config(json!({"bindAddress": "10.9.9.9"})), &Facts { bind_works: false, port_used: true, ..fine() }), ["The server's address is wrong"]);
        assert_eq!(wrong(config(json!({"publicAddress": "198.51.100.1"})), &fine()), ["The server tells players an old address"]);
        assert!(wrong(config(json!({"publicAddress": "203.0.113.7"})), &fine()).is_empty());
    }

    #[test]
    fn says_what_friends_need() {
        let config = json!({"game": {"password": "secret1", "visible": false, "supportedPlatforms": ["PLATFORM_PC"]}});
        let found = checks(&config, &fine());
        let has = |title: &str| found.iter().any(|c| c.0 == NOTE && c.1 == title);
        assert!(has("The server is hidden") && has("There is a password") && has("Only players on a PC can join"));
        assert!(found.iter().any(|c| c.2.contains("Direct Join with 203.0.113.7:2001")));
        assert!(!format!("{found:?}").contains("secret1"));
        assert!(!checks(&json!({"game": {"crossPlatform": true}}), &fine()).iter().any(|c| c.1.starts_with("Only players")));
    }
}
