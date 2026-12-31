//! Everything Commander does with servers. The window uses it through `call`, and other PCs through `access::remote_call`.

use crate::access::{self, Access};
use crate::care;
use crate::link::{Code, Machine};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::io::{BufRead, Read, Seek, SeekFrom, Write};
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use std::{env, fs, thread};
use sysinfo::{Process, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

pub const DEFAULT_PORT: u16 = 8791;
const FIRST_RCON_PORT: u64 = 19999;
/// Remote admin port of a LAN game. Servers get theirs from FIRST_RCON_PORT up.
const LAN_PORT: u64 = 19998;
/// The LAN game's id in the server list.
const LAN: &str = "lan";
/// Start of the game's program name, ArmaReforgerSteam.exe. Linux cuts process names to 15 letters.
const GAME: &str = "ArmaReforgerSte";
pub const VERSION: &str = match option_env!("COMMANDER_TEST_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};
const REPO: &str = "GhostfazeRel/commander";
// tests/e2e.py builds with a pretend GitHub. Normal builds have no way to change these.
const TEST_GITHUB: Option<&str> = option_env!("COMMANDER_TEST_GITHUB");
const GITHUB_API: &str = match TEST_GITHUB {
    Some(url) => url,
    None => "https://api.github.com",
};
const GITHUB: &str = match TEST_GITHUB {
    Some(url) => url,
    None => "https://github.com",
};
const DISCORD: &str = match TEST_GITHUB {
    Some(url) => url,
    None => "https://discord.com",
};
/// Where Valve keeps SteamCMD, the tool that installs dedicated servers without a Steam account.
const STEAM: &str = match TEST_GITHUB {
    Some(url) => url,
    None => "https://steamcdn-a.akamaihd.net",
};
/// Tells a computer its own address on the internet.
pub(crate) const PUBLIC_ADDRESS: &str = match TEST_GITHUB {
    Some(url) => url,
    None => "https://api.ipify.org",
};
/// Only in the builds that tests/e2e.py makes, which control Commander through its local port.
pub const FOR_TESTS: bool = TEST_GITHUB.is_some();
/// The Arma Reforger server on Steam.
/// The public half of the key that releases are signed with. The other half is not on GitHub, so someone
/// who gets into the account there still can't send out an update. See release.sh.
const SIGNED_BY: &str = match option_env!("COMMANDER_TEST_KEY") {
    Some(k) => k,
    None => "J+8ZqRdbIQ0H0Pt4Zng5nhZKJjiRJWdbMo+OlWR8Z14=",
};
const SERVER_APP: &str = "1874900";
const WORKSHOP: &str = "https://reforger.armaplatform.com/workshop";
const SERVER: &str = "ArmaReforgerServer";
/// A server that crashes this often within CRASH_WINDOW is not started again.
const MAX_CRASHES: usize = 3;
const CRASH_WINDOW: Duration = Duration::from_secs(600);
/// Number settings with the lowest and highest value the server takes, and what it uses when they are missing.
const NUMBERS: [(&str, u64, u64, u64); 3] =
    [("maxPlayers", 1, 128, 64), ("serverMaxViewDistance", 500, 10000, 1600), ("networkViewDistance", 500, 5000, 1500)];
/// Settings that are on or off, with what the server uses when they are missing.
const SWITCHES: [(&str, bool); 3] = [("visible", true), ("battlEye", true), ("disableThirdPerson", false)];
/// How many runs the player history looks back.
const HISTORY_RUNS: usize = 100;
/// The most points a speed graph gets.
const STATS_POINTS: usize = 360;
/// The server folder that is being installed or updated. Nothing may start from it then.
static BUSY_FOLDER: Mutex<Option<PathBuf>> = Mutex::new(None);
/// The preset that is always there, and its scenario, which comes with the server.
const NO_MODS: &str = "No mods";
const NO_MODS_SCENARIO: &str = "{59AD59368755F41A}Missions/21_GM_Eden.conf";

pub type Res<T> = Result<T, (u16, String)>;

/// What the app adds to this code: alerts, and tidying up its tray icon. commander-server has no desktop.
pub struct Desktop {
    pub notify: fn(&str, &str),
    pub remove: fn(),
}
pub static DESKTOP: OnceLock<Desktop> = OnceLock::new();

/// The news whose switch is on in a server's automation, as one text.
fn chosen(auto: &Value, news: &[(&str, String)]) -> Option<String> {
    let lines: Vec<_> = news.iter().filter(|n| auto[n.0] == true).map(|n| n.1.as_str()).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

pub(crate) fn bad<T>(msg: impl Into<String>) -> Res<T> {
    Err((400, msg.into()))
}

pub(crate) fn fail(what: &str) -> impl Fn(std::io::Error) -> (u16, String) + '_ {
    move |e| (500, format!("{what}: {e}"))
}

/// The text under a key, or nothing.
pub fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

/// One server on this machine.
pub struct Panel {
    /// Folder with the server program.
    pub(crate) dir: PathBuf,
    pub(crate) config: PathBuf,
    pub(crate) profile: PathBuf,
    /// Extra start options, split at spaces.
    args: String,
    /// Remote admin password of a LAN game; only its profile folder is used then.
    lan: Option<String>,
    /// Held while the config is written or the server is started or restarted.
    lock: Mutex<()>,
    rcon: Mutex<Option<Rcon>>,
    /// What Commander does by itself; see `automation`.
    auto: Mutex<Value>,
    life: Mutex<Life>,
    /// People were told that the disk is nearly full.
    pub(crate) told_disk: Mutex<bool>,
}

/// What `watch` remembers about a server between two looks.
#[derive(Default)]
struct Life {
    /// Process id and start time of the run we know about.
    run: Option<(u32, f64)>,
    /// Started since the last look.
    fresh: bool,
    /// Someone stopped it here, so its end is not a crash.
    asked: bool,
    /// A planned restart is waiting.
    due: bool,
    /// Whether we looked before, and at which minute of the day.
    minute: Option<i32>,
    crashes: Vec<Instant>,
    players: Vec<String>,
    /// When we first saw that players can join this run.
    ready: Option<Instant>,
    /// This run went well, so its mod versions are remembered.
    good: bool,
    /// When to look for a new save to back up.
    saves_next: Option<Instant>,
    /// Shown on the page.
    note: String,
}

/// A logged-in remote admin session (BattlEye RCON protocol over UDP).
struct Rcon {
    socket: UdpSocket,
    seq: u8,
    pid: u32,
    used: Instant,
}

struct Proc {
    pid: u32,
    /// Unix time, in whole seconds.
    started: f64,
    memory: u64,
}

// ---------- system ----------

/// A command that doesn't flash a console window on Windows.
fn tool(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // CREATE_NO_WINDOW
    c
}

fn server_program(dir: &Path) -> PathBuf {
    dir.join(format!("{SERVER}{}", env::consts::EXE_SUFFIX))
}

pub(crate) fn processes() -> System {
    let mut s = System::new().expect("this system can list processes");
    let what = ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always).with_cwd(UpdateKind::Always).with_memory().with_user(UpdateKind::Always).without_tasks();
    #[cfg(unix)]
    let what = what.with_environ(UpdateKind::Always); // for game_profile
    s.refresh_processes_specifics(ProcessesToUpdate::All, true, what);
    s
}

fn is_game(p: &Process) -> bool {
    let program = p.cmd().first().map(|a| a.to_string_lossy()).unwrap_or_default();
    // Under Proton the program can be a Windows path.
    p.name().to_string_lossy().starts_with(GAME) || program.rsplit(['/', '\\']).next().is_some_and(|n| n.starts_with(GAME))
}

/// The folder where the game keeps its logs. On Linux that is inside the Proton folder Steam made for it.
#[cfg(unix)]
fn game_profile(p: &Process) -> Option<PathBuf> {
    let from_steam = p.environ().iter().find_map(|e| e.to_str()?.strip_prefix("STEAM_COMPAT_DATA_PATH=").map(PathBuf::from));
    let proton = from_steam.or_else(|| {
        let library = p.cwd()?.ancestors().find(|a| a.ends_with("steamapps"))?;
        Some(library.join("compatdata/1874880"))
    })?;
    Some(proton.join("pfx/drive_c/users/steamuser/Documents/My Games/ArmaReforger"))
}

#[cfg(windows)]
fn game_profile(_: &Process) -> Option<PathBuf> {
    let documents = match option_env!("COMMANDER_TEST_DOCUMENTS") {
        Some(d) => PathBuf::from(d),
        None => {
            let mut path = [0u16; 260];
            // SAFETY: the buffer has the MAX_PATH size this call asks for. 5 is the Documents folder, wherever the person moved it.
            if unsafe { SHGetFolderPathW(std::ptr::null(), 5, std::ptr::null(), 0, path.as_mut_ptr()) } != 0 {
                return None;
            }
            PathBuf::from(String::from_utf16_lossy(path.split(|c| *c == 0).next()?))
        }
    };
    Some(documents.join("My Games").join("ArmaReforger"))
}

#[cfg(windows)]
#[link(name = "shell32")]
unsafe extern "system" {
    fn SHGetFolderPathW(window: *const u8, folder: i32, token: *const u8, flags: u32, path: *mut u16) -> i32;
}

/// The same as Ctrl+C in the server's window, so it can shut down properly.
#[cfg(unix)]
fn ask_to_stop(p: &Process) -> bool {
    p.kill_with(sysinfo::Signal::Interrupt) == Some(true)
}

/// Windows can only send Ctrl+C from inside the same console, so a short-lived copy of Commander joins it.
#[cfg(windows)]
fn ask_to_stop(p: &Process) -> bool {
    let pid = p.pid().to_string();
    let ok = |mut c: Command| c.stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    let mut ctrl_c = tool(env::current_exe().unwrap_or_default());
    ctrl_c.args(["--ctrl-c", &pid]);
    let mut close = tool("taskkill"); // without /F this asks the server's window to close
    close.args(["/PID", &pid]);
    ok(ctrl_c) || ok(close)
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn FreeConsole() -> i32;
    fn AttachConsole(pid: u32) -> i32;
    fn SetConsoleCtrlHandler(handler: *const u8, add: i32) -> i32;
    fn GenerateConsoleCtrlEvent(event: u32, group: u32) -> i32;
}

#[cfg(windows)]
fn send_ctrl_c(pid: u32) -> bool {
    // SAFETY: plain Win32 calls without pointers to our memory. The null handler makes this process ignore Ctrl+C.
    let sent = unsafe {
        FreeConsole();
        AttachConsole(pid) != 0 && SetConsoleCtrlHandler(std::ptr::null(), 1) != 0 && GenerateConsoleCtrlEvent(0, 0) != 0
    };
    thread::sleep(Duration::from_millis(200)); // the event is delivered in the background
    sent
}

pub fn open_browser(url: &str) {
    let mut c = if cfg!(windows) { tool("rundll32") } else { tool("xdg-open") };
    if cfg!(windows) {
        c.arg("url.dll,FileProtocolHandler");
    }
    let _ = c.arg(url).spawn();
}

/// 20261223-211715, in UTC.
fn stamp(unix: u64) -> String {
    let (days, secs) = ((unix / 86400) as i64, unix % 86400);
    // Days to date: http://howardhinnant.github.io/date_algorithms.html#civil_from_days
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}{month:02}{day:02}-{:02}{:02}{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

/// Minutes since midnight on this computer's clock.
#[cfg(unix)]
fn minute_of_day() -> i32 {
    // Starts with the seconds, minutes and hours, and has room for every system's extra fields.
    #[repr(C, align(8))]
    struct Tm([i32; 32]);
    unsafe extern "C" {
        fn localtime_r(time: *const i64, out: *mut Tm) -> *mut Tm;
    }
    let mut tm = Tm([0; 32]);
    // SAFETY: both pointers are valid for the call, and Tm is larger than the system's struct tm.
    unsafe { localtime_r(&(epoch(SystemTime::now()) as i64), &mut tm) };
    tm.0[2] * 60 + tm.0[1]
}
#[cfg(windows)]
fn minute_of_day() -> i32 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocalTime(out: *mut [u16; 8]);
    }
    let mut t = [0u16; 8]; // year, month, weekday, day, hour, minute, second, millisecond
    // SAFETY: the pointer is valid, and SYSTEMTIME is exactly these 8 numbers.
    unsafe { GetLocalTime(&mut t) };
    i32::from(t[4]) * 60 + i32::from(t[5])
}

/// "6:05" as minutes since midnight.
fn parse_time(text: &str) -> Option<i32> {
    let (h, m) = text.split_once(':')?;
    let (h, m) = (h.parse::<u8>().ok()?, m.parse::<u8>().ok().filter(|_| m.len() == 2)?);
    (h < 24 && m < 60).then_some(i32::from(h) * 60 + i32::from(m))
}

/// Whether one of the times came up after the minute `last`, up to `now`.
/// Longer gaps mean the computer slept or its clock was changed; the restart is skipped then.
fn is_due(times: &Value, last: i32, now: i32) -> bool {
    let gap = (now - last).rem_euclid(1440);
    let mut times = times.as_array().map_or(&[][..], |a| a).iter().filter_map(|t| parse_time(t.as_str()?));
    gap <= 10 && times.any(|t| (now - t).rem_euclid(1440) < gap)
}

/// Check what a server should do by itself. Anything missing is off.
fn automation(v: &Value) -> Res<Value> {
    let mut times = vec![];
    for t in v["times"].as_array().map_or(&[][..], |a| a) {
        let Some(m) = t.as_str().and_then(parse_time) else { return bad(format!("{t} is not a time. Write it like 06:00.")) };
        times.push(format!("{:02}:{:02}", m / 60, m % 60));
    }
    times.sort();
    times.dedup();
    let webhook = v["webhook"].as_str().unwrap_or("").trim();
    if !webhook.is_empty() && webhook_path(webhook).is_none() {
        return bad("That is not a Discord webhook link. It starts with https://discord.com/api/webhooks/");
    }
    let mut rotation: Vec<&str> = vec![];
    for id in v["rotation"].as_array().map_or(&[][..], |a| a) {
        let Some(id) = id.as_str().filter(|id| valid_scenario(id)) else { return bad(format!("{id} is not a scenario.")) };
        if !rotation.iter().any(|known| known.eq_ignore_ascii_case(id)) {
            rotation.push(id);
        }
    }
    if rotation.len() > care::ROTATION_MOST {
        return bad(format!("The rotation can have at most {} scenarios.", care::ROTATION_MOST));
    }
    let on = |key: &str| v[key].as_bool().unwrap_or(false);
    // Desktop alerts. A crash is the one that nobody should miss.
    let crashes = v["notifyCrash"].as_bool().unwrap_or(true);
    Ok(json!({"crash": on("crash"), "times": times, "whenEmpty": on("whenEmpty"), "names": on("names"), "webhook": webhook,
        "safeMods": on("safeMods"), "rotation": rotation, "armaUpdate": on("armaUpdate"), "backupSaves": on("backupSaves"),
        "notifyCrash": crashes, "notifyStartStop": on("notifyStartStop"), "notifyJoin": on("notifyJoin")}))
}

/// The part of a Discord webhook link after the website. Discord's test versions give links with their own names.
fn webhook_path(link: &str) -> Option<&str> {
    let hosts = ["https://discord.com", "https://ptb.discord.com", "https://canary.discord.com", "https://discordapp.com", DISCORD];
    let path = hosts.iter().find_map(|h| link.strip_prefix(h)).filter(|p| p.starts_with("/api/webhooks/"))?;
    path.chars().all(|c| c.is_ascii_alphanumeric() || "/-_".contains(c)).then_some(path)
}

/// Post to a Discord channel. The link is a secret, so curl reads it from its input: other users can see a program's options.
fn post(webhook: &str, text: &str) -> bool {
    let Some(path) = webhook_path(webhook) else { return false };
    let text: String = text.chars().take(1900).collect(); // Discord's limit is 2000
    let body = json!({"content": text, "allowed_mentions": {"parse": []}}).to_string();
    let body = body.replace('\\', "\\\\").replace('"', "\\\"");
    let input = format!("url = \"{DISCORD}{path}\"\nheader = \"Content-Type: application/json\"\ndata-raw = \"{body}\"\n");
    let mut c = tool("curl");
    c.args(["-gsf", "--max-time", "15", "-K", "-"]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
    let Ok(mut child) = c.spawn() else { return false };
    let sent = child.stdin.take().is_some_and(|mut i| i.write_all(input.as_bytes()).is_ok());
    child.wait().is_ok_and(|s| s.success()) && sent
}

/// Text from a config or log, so that Discord shows it as it is.
fn plain(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).flat_map(|c| "\\*_~`|[]()<>#".contains(c).then_some('\\').into_iter().chain([c])).collect()
}

/// Limits, so that a helper can't fill the memory or the disk. Far more than anyone needs.
const MODS_MOST: usize = 500;
const OFF_MOST: usize = 1000;
const PRESETS_MOST: usize = 100;
const SAVE_BACKUPS_MOST: usize = 20;

/// The mods in a shared list: a list of mods, or a whole server config.
fn shared_mods(text: &str) -> Res<Vec<Value>> {
    let text = text.trim().trim_start_matches('\u{feff}').trim_end_matches(',');
    let found = [text.to_string(), format!("{{{text}}}"), format!("[{text}]")].iter().find_map(|t| serde_json::from_str::<Value>(t).ok());
    let Some(v) = found else { return bad("That is not a mod list. Copy all of it, from the first bracket to the last.") };
    let list = [&v["game"]["mods"], &v["mods"], &v].into_iter().find_map(Value::as_array).map_or(&[][..], |a| a);
    if list.len() > MODS_MOST {
        return bad(format!("There are more than {MODS_MOST} mods in that list."));
    }
    let mut out: Vec<Value> = vec![];
    for m in list {
        let id = mod_id(m).to_ascii_uppercase();
        let version = m["version"].as_str().unwrap_or("");
        let name: String = m["name"].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(200).collect();
        if !valid_id(&id) || !valid_version(version) {
            return bad(format!("One mod in the list has a bad ID or version: {}", if name.is_empty() { &id } else { &name }));
        }
        if out.iter().any(|o| mod_id(o) == id) {
            continue;
        }
        let mut entry = json!({"modId": id});
        for (key, value) in [("name", name.as_str()), ("version", version)] {
            if !value.is_empty() {
                entry[key] = json!(value);
            }
        }
        out.push(entry);
    }
    if out.is_empty() { bad("There are no mods in that text.") } else { Ok(out) }
}

// ---------- config ----------

pub(crate) fn mods(config: &Value) -> &[Value] {
    config["game"]["mods"].as_array().map_or(&[], |a| a)
}

pub(crate) fn mod_id(m: &Value) -> &str {
    m["modId"].as_str().unwrap_or("")
}

pub(crate) fn mod_name(m: &Value) -> Value {
    json!(m["name"].as_str().unwrap_or(mod_id(m)))
}

/// Where a setting is in the "game" part of the config.
pub(crate) fn setting<'a>(game: &'a Value, key: &str) -> &'a Value {
    if ["maxPlayers", "visible"].contains(&key) { &game[key] } else { &game["gameProperties"][key] }
}

/// "{16 hex digits}Missions/Name.conf"
pub(crate) fn valid_scenario(id: &str) -> bool {
    let parts = id.strip_prefix('{').and_then(|rest| rest.split_once('}'));
    parts.is_some_and(|(guid, path)| valid_id(guid) && path.ends_with(".conf") && id.len() <= 300 && !id.contains(char::is_control))
}

/// A readable name for a scenario file: "Missions/23_Campaign_Arland.conf" is "Conflict Arland".
pub fn scenario_name(id: &str) -> String {
    let file = match id.rsplit('/').next().unwrap_or(id).trim_end_matches(".conf") {
        "23_Campaign" => "Conflict_Everon", // the game's own names for these two
        "24_CombatOps" => "Combat_Ops_Arland",
        file => file,
    };
    let file = file.trim_start_matches(|c: char| c.is_ascii_digit() || c == '_');
    let mut spaced = String::new();
    for c in file.chars() {
        if c.is_uppercase() && spaced.ends_with(char::is_lowercase) {
            spaced.push(' ');
        }
        spaced.push(if c == '_' { ' ' } else { c });
    }
    let words = spaced.split_whitespace().map(|w| match w {
        "Campaign" => "Conflict",
        "GM" => "Game Master",
        "Eden" => "Everon", // the island's old name
        "CAH" => "Capture and Hold",
        w => w,
    });
    words.collect::<Vec<_>>().join(" ")
}

/// Ids of the scenarios in a mod's list of files (resourceDatabase.rdb).
/// An entry is the length of the path, the path, a zero byte, 6 other bytes and the file's id, lowest byte first.
fn parse_scenarios(rdb: &[u8]) -> Vec<String> {
    const FOLDER: &[u8] = b"Missions/";
    let entry = |at: usize| {
        let length = u32::from_le_bytes(rdb.get(at.checked_sub(4)?..at)?.try_into().ok()?) as usize;
        let path = rdb.get(at..at.checked_add(length)?)?.strip_suffix(b"\0")?;
        let guid = u64::from_le_bytes(rdb.get(at + length + 6..at + length + 14)?.try_into().ok()?);
        Some(format!("{{{guid:016X}}}{}", std::str::from_utf8(path).ok()?)).filter(|id| valid_scenario(id))
    };
    let mut out: Vec<_> = (0..rdb.len()).filter(|i| rdb[*i..].starts_with(FOLDER)).filter_map(entry).collect();
    out.sort_unstable_by_key(|id| scenario_name(id));
    out.dedup();
    out
}

fn ids(config: &Value) -> HashSet<&str> {
    mods(config).iter().map(mod_id).collect()
}

fn hash(text: &str) -> String {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    format!("{:x}", h.finish())
}

pub(crate) fn epoch(t: SystemTime) -> f64 {
    t.duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

pub(crate) fn mtime(p: &Path) -> f64 {
    fs::metadata(p).and_then(|m| m.modified()).map_or(0.0, epoch)
}

pub(crate) fn to_text(v: &Value) -> String {
    let mut out = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    let mut ser = serde_json::Serializer::with_formatter(&mut out, fmt);
    serde::Serialize::serialize(v, &mut ser).expect("JSON values always serialize");
    String::from_utf8(out).expect("JSON is UTF-8")
}

/// Like `write_atomic`, for secrets: only this user can read the file.
pub(crate) fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    let _ = fs::remove_file(&tmp); // an old one could have other permissions
    let mut how = fs::File::options();
    how.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut how, 0o600);
    let mut f = how.open(&tmp)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    drop(f);
    fs::rename(tmp, path)
}

/// This computer's name, as people know it.
pub fn computer_name() -> String {
    System::host_name().unwrap_or_default()
}

/// Write next to the target, then rename, so a crash never leaves half a file.
pub(crate) fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    let mut f = fs::File::create(&tmp)?;
    match fs::metadata(path) {
        Ok(meta) => f.set_permissions(meta.permissions())?,
        // Configs hold passwords.
        #[cfg(unix)]
        Err(_) => f.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600))?,
        #[cfg(windows)]
        Err(_) => {}
    }
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    drop(f);
    fs::rename(tmp, path)
}

fn random_password() -> Res<String> {
    let mut raw = [0u8; 16];
    getrandom::fill(&mut raw).map_err(|e| (500, format!("Can't make a password: {e}")))?;
    Ok(raw.iter().map(|b| format!("{b:02x}")).collect())
}

/// What restoring `target` would change compared with `now`.
fn diff(now: &Value, target: &Value) -> Value {
    let names = |from: &Value, not_in: &Value| -> Vec<Value> {
        let skip = ids(not_in);
        mods(from).iter().filter(|m| !skip.contains(mod_id(m))).map(mod_name).collect()
    };
    let versions: HashMap<_, _> = mods(now).iter().map(|m| (mod_id(m), &m["version"])).collect();
    let changed = mods(target)
        .iter()
        .filter(|m| versions.get(mod_id(m)).is_some_and(|v| **v != m["version"]))
        .count();
    let settings = |c: &Value| {
        let mut c = c.clone();
        if let Some(game) = c["game"].as_object_mut() {
            game.shift_remove("mods");
        }
        c
    };
    json!({
        "on": names(target, now),
        "off": names(now, target),
        "versions": changed,
        "settings": settings(now) != settings(target),
    })
}

/// Absolute path from what a person typed; "~/" is their home folder.
fn typed_path(v: &Value) -> Option<PathBuf> {
    let text = v.as_str()?.trim().trim_matches('"'); // Windows' "Copy as path" adds quotes
    let path = match text.strip_prefix("~/") {
        Some(rest) => home().join(rest),
        None => PathBuf::from(text),
    };
    path.is_absolute().then(|| path.components().collect())
}

pub fn home() -> PathBuf {
    env::home_dir().expect("there is a home folder")
}

impl Panel {
    /// Check a server entry. Empty config and profile mean config.json and profile in the server folder.
    fn new(v: &Value) -> Res<Panel> {
        let or = |key: &str, default: PathBuf| match v[key].as_str().map_or("", str::trim) {
            "" => Ok(default),
            _ => typed_path(&v[key]).ok_or((400, format!("The {key} path must be a full path."))),
        };
        let Some(dir) = typed_path(&v["dir"]) else { return bad("The server folder must be a full path.") };
        let config = or("config", dir.join("config.json"))?;
        let profile = or("profile", dir.join("profile"))?;
        let args = v["args"].as_str().unwrap_or("-maxFPS 60").trim().to_string();
        if args.split_whitespace().any(|a| ["-config", "-profile"].contains(&a)) {
            return bad("Set the config and profile in their own fields, not in the start options.");
        }
        let auto = Mutex::new(automation(&v["auto"])?);
        Ok(Panel { dir, config, profile, args, lan: None, lock: Mutex::new(()), rcon: Mutex::new(None), auto, life: Mutex::default(), told_disk: Mutex::default() })
    }

    fn lan(profile: PathBuf, password: String) -> Panel {
        let (dir, config, args) = Default::default();
        let (lock, rcon, auto, life, told_disk) = Default::default();
        Panel { dir, config, profile, args, lan: Some(password), lock, rcon, auto, life, told_disk }
    }

    fn check_files(&self) -> Res<()> {
        if !server_program(&self.dir).is_file() {
            return bad(format!("There is no {SERVER} in {}.", self.dir.display()));
        }
        if !self.config.is_file() {
            return bad(format!("There is no config file at {}.", self.config.display()));
        }
        match self.read_config()?.0["game"].is_object() {
            true => Ok(()),
            false => bad(format!("{} is not a Reforger server config: it has no \"game\" part.", self.config.display())),
        }
    }

    /// Two entries with the same config are the same server.
    pub(crate) fn id(&self) -> String {
        hash(&self.config.to_string_lossy())
    }

    pub(crate) fn entry(&self) -> Value {
        json!({"dir": self.dir, "config": self.config, "profile": self.profile, "args": self.args})
    }

    /// The name in its config, or nothing if that can't be read.
    pub(crate) fn name(&self) -> String {
        self.read_config().map_or(String::new(), |(c, _)| text(&c["game"], "name").to_string())
    }

    pub(crate) fn is_running(&self) -> bool {
        self.find().is_some()
    }

    fn config_name(&self) -> String {
        self.config.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }

    /// Mods that left the config, so they can be turned back on in the same place.
    pub(crate) fn off_path(&self) -> PathBuf {
        self.beside("panel-mods-off")
    }

    pub(crate) fn presets_path(&self) -> PathBuf {
        self.beside("panel-presets")
    }

    /// A file that Commander keeps next to the config. Servers that share a folder each have their own.
    pub(crate) fn beside(&self, what: &str) -> PathBuf {
        let name = self.config_name();
        self.config.with_file_name(if name == "config.json" { format!("{what}.json") } else { format!("{what}-{name}") })
    }

    pub(crate) fn backup_prefix(&self) -> String {
        format!("{}.bak-", self.config_name())
    }

    pub(crate) fn read_config(&self) -> Res<(Value, String)> {
        let text = fs::read_to_string(&self.config).map_err(fail("Can't read the server config"))?;
        match serde_json::from_str(text.trim_start_matches('\u{feff}')) {
            Ok(v) => Ok((v, hash(&text))),
            Err(e) => Err((500, format!("{} is not valid JSON (line {})", self.config_name(), e.line()))),
        }
    }

    fn off_mods(&self) -> Res<Vec<Value>> {
        Self::read_list(&self.off_path())
    }

    /// One of the lists that Commander keeps next to the config. It is empty before the first save.
    pub(crate) fn read_list(path: &Path) -> Res<Vec<Value>> {
        if !path.exists() {
            return Ok(vec![]);
        }
        let text = fs::read_to_string(path).map_err(fail(&format!("Can't read {}", path.display())))?;
        serde_json::from_str(&text).map_err(|_| (500, format!("{} is not valid JSON", path.display())))
    }

    /// Back up the config, remember mods that are about to leave it, then replace it.
    pub(crate) fn save_config(&self, old: &Value, new: &Value) -> Res<()> {
        if old == new {
            return bad("Nothing to change.");
        }
        let keep = ids(new);
        let mut off = self.off_mods()?;
        for (i, m) in mods(old).iter().enumerate().filter(|(_, m)| !keep.contains(mod_id(m))) {
            off.retain(|o| mod_id(&o["mod"]) != mod_id(m));
            let next: Vec<_> = mods(old)[i + 1..].iter().take(20).map(mod_id).collect();
            off.push(json!({"mod": m, "next": next}));
        }
        off.drain(..off.len().saturating_sub(OFF_MOST));
        let stem = format!("{}panel-{}", self.backup_prefix(), stamp(epoch(SystemTime::now()) as u64));
        let mut backup = self.config.with_file_name(&stem);
        let mut n = 2;
        while backup.exists() {
            backup = self.config.with_file_name(format!("{stem}-{n}"));
            n += 1;
        }
        // Windows copies the old file's date too, but the list needs the time of the backup.
        let copy = |to: &Path| {
            fs::copy(&self.config, to)?;
            fs::File::options().write(true).open(to)?.set_modified(SystemTime::now())
        };
        copy(&backup).map_err(fail("Can't make a backup, so nothing was changed"))?;
        write_atomic(&self.off_path(), &to_text(&json!(off))).map_err(fail("Can't save the turned-off mods"))?;
        write_atomic(&self.config, &to_text(new)).map_err(fail("Can't write the server config"))?;
        self.drop_old_backups();
        Ok(())
    }

    fn check_rev(&self, body: &Value) -> Res<Value> {
        let (config, rev) = self.read_config()?;
        if body["rev"].as_str() != Some(&rev) {
            return Err((409, "The server config changed since this page loaded it. Reload and try again.".into()));
        }
        Ok(config)
    }

    fn list_mods(&self) -> Res<Value> {
        let (config, rev) = self.read_config()?;
        let active = ids(&config);
        let deps = self.dependencies();
        let names: HashMap<_, _> = mods(&config).iter().map(|m| (mod_id(m), mod_name(m))).collect();
        let row = |m: &Value, on: bool| {
            let needed: Vec<_> = deps
                .iter()
                .filter(|(_, needs)| needs.contains(mod_id(m)))
                .filter_map(|(id, _)| names.get(id.as_str()))
                .collect();
            json!({"modId": mod_id(m), "name": mod_name(m), "version": m["version"], "on": on, "neededBy": needed})
        };
        let off = self.off_mods()?;
        let rows: Vec<_> = mods(&config)
            .iter()
            .map(|m| row(m, true))
            .chain(off.iter().map(|o| &o["mod"]).filter(|m| !active.contains(mod_id(m))).map(|m| row(m, false)))
            .collect();
        Ok(json!({"rev": rev, "mods": rows}))
    }

    /// Mod id -> ids it depends on, read from the downloaded mods.
    fn dependencies(&self) -> BTreeMap<String, HashSet<String>> {
        let mut out = BTreeMap::new();
        for dir in fs::read_dir(self.profile.join("addons")).into_iter().flatten().flatten() {
            let name = dir.file_name().to_string_lossy().into_owned();
            let Some((_, id)) = name.rsplit_once('_') else { continue };
            for f in fs::read_dir(dir.path()).into_iter().flatten().flatten() {
                if f.path().extension().is_some_and(|e| e == "gproj") {
                    let text = fs::read(f.path()).unwrap_or_default();
                    out.insert(id.to_string(), parse_dependencies(&String::from_utf8_lossy(&text)));
                }
            }
        }
        out
    }

    fn change_mods(&self, body: &Value) -> Res<Value> {
        let _guard = self.lock.lock().unwrap();
        let old = self.check_rev(body)?;
        let off = self.off_mods()?;
        let mut new = old.clone();
        let mut deleted = vec![];
        let Some(list) = new["game"]["mods"].as_array_mut() else { return bad("The server config has no mod list.") };
        for c in body["changes"].as_array().map_or(&[][..], |a| a) {
            let (Some(id), Some(on)) = (c["modId"].as_str(), c["on"].as_bool()) else { return bad("Bad change.") };
            let version = c["version"].as_str().unwrap_or("").trim();
            if !valid_version(version) {
                return bad(format!("\"{version}\" is not a version. Use numbers and dots, or leave it empty for the newest."));
            }
            let mut at = list.iter().position(|m| mod_id(m) == id);
            if c["delete"] == true {
                deleted.push(id);
            }
            if !on || c["delete"] == true {
                if let Some(i) = at {
                    list.remove(i);
                }
                continue;
            }
            if at.is_none() {
                let Some(o) = off.iter().find(|o| mod_id(&o["mod"]) == id) else { return bad("Unknown mod.") };
                let next = o["next"].as_array().map_or(&[][..], |a| a);
                let i = next
                    .iter()
                    .find_map(|n| list.iter().position(|m| m["modId"] == *n))
                    .unwrap_or(list.len());
                list.insert(i, o["mod"].clone());
                at = Some(i);
            }
            let Some(m) = at.and_then(|i| list[i].as_object_mut()) else { return bad("Bad mod entry.") };
            if version.is_empty() {
                m.shift_remove("version");
            } else {
                m.insert("version".into(), json!(version));
            }
        }
        // Deleting a mod that is off leaves the config as it is.
        if new != old || deleted.is_empty() {
            self.save_config(&old, &new)?;
        }
        if !deleted.is_empty() {
            let mut off = self.off_mods()?;
            off.retain(|o| !deleted.contains(&mod_id(&o["mod"])));
            write_atomic(&self.off_path(), &to_text(&json!(off))).map_err(fail("Can't save the turned-off mods"))?;
        }
        Ok(json!({"ok": true}))
    }

    /// Use a shared mod list instead of the current one. Only says what would change, unless `apply` is set.
    fn import_mods(&self, body: &Value) -> Res<Value> {
        let shared = shared_mods(body["text"].as_str().unwrap_or(""))?;
        let _guard = self.lock.lock().unwrap();
        let old = self.check_rev(body)?;
        if !old["game"].is_object() {
            return bad("The server config has no \"game\" part.");
        }
        let off = self.off_mods()?;
        // Mods we already have keep their own settings and only take the version.
        let list: Vec<_> = shared
            .into_iter()
            .map(|m| {
                let mut known = mods(&old).iter().chain(off.iter().map(|o| &o["mod"]));
                let Some(mut mine) = known.find(|k| mod_id(k).eq_ignore_ascii_case(mod_id(&m))).cloned() else { return m };
                match (m.get("version"), mine.as_object_mut()) {
                    (Some(v), Some(mine)) => drop(mine.insert("version".into(), v.clone())),
                    (None, Some(mine)) => drop(mine.shift_remove("version")),
                    _ => {}
                }
                mine
            })
            .collect();
        let mut new = old.clone();
        new["game"]["mods"] = json!(list);
        if body["apply"] == true {
            self.save_config(&old, &new)?;
        }
        Ok(json!({"changes": diff(&old, &new), "same": old == new}))
    }

    /// Add a Workshop mod and the mods it needs, all at once.
    fn add_mod(&self, body: &Value) -> Res<Value> {
        let Some(id) = body["id"].as_str().filter(|id| valid_id(id)) else { return bad("Bad mod ID.") };
        let page = workshop(&[format!("{WORKSHOP}/{id}")]).pop().unwrap_or_default();
        let Some((id, version)) = newest(&page) else {
            return Err((502, "Couldn't get that mod from the Arma Workshop. Try again later.".into()));
        };
        let mut wanted = vec![];
        needed_mods(&page["asset"]["dependencies"], &mut wanted);
        wanted.push(json!({"modId": id, "name": page["asset"]["name"], "version": version}));

        let _guard = self.lock.lock().unwrap();
        let old = self.check_rev(body)?;
        let present = ids(&old);
        if present.contains(id.as_str()) {
            return bad("That mod is already on.");
        }
        wanted.retain(|m| !present.contains(mod_id(m)));
        let added: Vec<_> = wanted.iter().map(mod_name).collect();
        let mut new = old.clone();
        if new["game"]["mods"].is_null() {
            new["game"]["mods"] = json!([]);
        }
        let Some(list) = new["game"]["mods"].as_array_mut() else { return bad("The server config has no mod list.") };
        list.extend(wanted);
        self.save_config(&old, &new)?;
        Ok(json!({"added": added}))
    }

    // ---------- settings ----------

    /// The settings a person can change. Passwords stay here: the page only learns whether there is one.
    fn settings(&self) -> Res<Value> {
        let (config, rev) = self.read_config()?;
        let game = &config["game"];
        let has = |key: &str| game[key].as_str().is_some_and(|p| !p.is_empty());
        let mut out = json!({"rev": rev, "name": game["name"], "scenarioId": game["scenarioId"], "scenario": scenario_name(game["scenarioId"].as_str().unwrap_or("")),
            "password": has("password"), "passwordAdmin": has("passwordAdmin")});
        for (key, low, high, usual) in NUMBERS {
            out[key] = setting(game, key).clone();
            out["limits"][key] = json!([low, high, usual]);
        }
        for (key, usual) in SWITCHES {
            out[key] = json!(setting(game, key).as_bool().unwrap_or(usual));
        }
        Ok(out)
    }

    /// Change only the settings that are in `body["set"]`. An empty password or number removes it.
    fn change_settings(&self, body: &Value) -> Res<Value> {
        let _guard = self.lock.lock().unwrap();
        let old = self.check_rev(body)?;
        let Some(set) = body["set"].as_object() else { return bad("Bad settings.") };
        let mut new = old.clone();
        let properties = &old["game"]["gameProperties"];
        if !old["game"].is_object() || !(properties.is_object() || properties.is_null()) {
            return bad("The server config has no proper \"game\" part.");
        }
        let game = &mut new["game"];
        for (key, value) in set {
            let text = value.as_str().unwrap_or("").trim();
            let number = NUMBERS.iter().find(|n| n.0 == key);
            let value = match key.as_str() {
                "name" if text.is_empty() || text.chars().count() > 100 || text.contains(char::is_control) => {
                    return bad("The server name must have 1 to 100 letters.");
                }
                "name" => json!(text),
                "scenarioId" if !valid_scenario(text) => return bad("That is not a scenario ID. It looks like {ECC61978EDCC2B5A}Missions/23_Campaign.conf"),
                "scenarioId" => json!(text),
                "password" | "passwordAdmin" if text.is_empty() => Value::Null,
                "password" | "passwordAdmin" if text.chars().count() < 3 || text.contains(|c: char| c.is_whitespace() || c.is_control()) => {
                    return bad("Passwords need at least 3 letters and can't have spaces.");
                }
                "password" | "passwordAdmin" => json!(text),
                _ if number.is_some() && value.is_null() => Value::Null,
                _ if let Some((_, low, high, _)) = number => match value.as_u64().filter(|v| (low..=high).contains(&v)) {
                    Some(v) => json!(v),
                    None => return bad(format!("{key} must be a whole number from {low} to {high}.")),
                },
                _ if SWITCHES.iter().any(|s| s.0 == key) && value.is_boolean() => value.clone(),
                _ => return bad("Unknown setting."),
            };
            let in_game = ["name", "scenarioId", "password", "passwordAdmin", "maxPlayers", "visible"].contains(&key.as_str());
            let place = if in_game { &mut *game } else { &mut game["gameProperties"] };
            if !value.is_null() {
                place[key] = value;
            } else if let Some(place) = place.as_object_mut() {
                place.shift_remove(key);
            }
        }
        self.save_config(&old, &new)?;
        Ok(json!({"ok": true}))
    }

    /// Scenarios of the server itself and of every mod that is on, in groups.
    /// Mods that were never downloaded are looked up on the Workshop.
    fn scenarios(&self) -> Res<Value> {
        let (config, _) = self.read_config()?;
        let folders = |dir: PathBuf| fs::read_dir(dir).into_iter().flatten().flatten().map(|d| d.path());
        let read = |folder: &Path| fs::read(folder.join("resourceDatabase.rdb")).ok().map(|b| parse_scenarios(&b));
        let row = |id: String| json!({"name": scenario_name(&id), "id": id});
        let alone = ["Scenario0", "SP0", "Tutorial", "MpTest"]; // for one player or for testing
        let own: Vec<_> = folders(self.dir.join("addons"))
            .filter_map(|d| read(&d))
            .flatten()
            .filter(|id| !alone.iter().any(|a| id.contains(&format!("Missions/{a}"))))
            .map(row)
            .collect();
        let mut groups = vec![json!({"name": "Arma Reforger", "scenarios": own})];
        let downloaded: HashMap<String, PathBuf> = folders(self.profile.join("addons"))
            .filter_map(|d| Some((d.file_name()?.to_str()?.rsplit_once('_')?.1.to_ascii_uppercase(), d)))
            .collect();
        let mut missing = vec![];
        for m in mods(&config) {
            match downloaded.get(&mod_id(m).to_ascii_uppercase()).and_then(|d| read(d)) {
                Some(found) => groups.push(json!({"name": mod_name(m), "scenarios": found.into_iter().map(row).collect::<Vec<_>>()})),
                None if valid_id(mod_id(m)) => missing.push(mod_id(m)),
                None => {}
            }
        }
        for page in workshop_mods(&missing) {
            let list = page["asset"]["scenarios"].as_array().map_or(&[][..], |a| a).iter();
            let list: Vec<_> = list
                .filter(|s| s["gameId"].as_str().is_some_and(valid_scenario))
                .map(|s| json!({"name": s["name"], "id": s["gameId"]}))
                .collect();
            groups.push(json!({"name": page["asset"]["name"], "scenarios": list}));
        }
        groups.retain(|g| g["scenarios"].as_array().is_some_and(|s| !s.is_empty()));
        Ok(json!(groups))
    }

    // ---------- presets ----------

    /// The config with a preset's mods and scenario. Mods we know keep their current version, so an old preset doesn't bring back old mods.
    fn with_preset(config: &Value, off: &[Value], preset: &Value) -> Value {
        let ours = |m: &Value| mods(config).iter().chain(off.iter().map(|o| &o["mod"])).find(|k| mod_id(k) == mod_id(m)).cloned();
        let list: Vec<_> = preset["mods"].as_array().map_or(&[][..], |a| a).iter().map(|m| ours(m).unwrap_or(m.clone())).collect();
        let mut new = config.clone();
        new["game"]["mods"] = json!(list);
        if preset["scenarioId"].is_string() {
            new["game"]["scenarioId"] = preset["scenarioId"].clone();
        }
        new
    }

    fn all_presets(&self) -> Res<Vec<Value>> {
        let mut list = Self::read_list(&self.presets_path())?;
        list.push(json!({"name": NO_MODS, "scenarioId": NO_MODS_SCENARIO, "mods": []}));
        Ok(list)
    }

    fn list_presets(&self) -> Res<Value> {
        let (config, rev) = self.read_config()?;
        let off = self.off_mods()?;
        let row = |p: &Value| {
            let new = Self::with_preset(&config, &off, p);
            json!({"name": p["name"], "scenario": scenario_name(p["scenarioId"].as_str().unwrap_or("")), "mods": mods(&new).len(),
                "changes": diff(&config, &new), "same": config == new, "fixed": p["name"] == NO_MODS})
        };
        Ok(json!({"rev": rev, "presets": self.all_presets()?.iter().map(row).collect::<Vec<_>>()}))
    }

    /// Save the current mods and scenario under a name, or use or delete a saved one.
    fn change_presets(&self, body: &Value) -> Res<Value> {
        let name = body["name"].as_str().unwrap_or("").trim();
        if name.is_empty() || name.chars().count() > 60 || name.contains(char::is_control) {
            return bad("Give the preset a name of at most 60 letters.");
        }
        let _guard = self.lock.lock().unwrap();
        let config = self.check_rev(body)?;
        if !config["game"].is_object() {
            return bad("The server config has no \"game\" part.");
        }
        let action = body["action"].as_str().unwrap_or("");
        if action == "use" {
            let all = self.all_presets()?;
            let Some(preset) = all.iter().find(|p| p["name"] == name) else { return bad("That preset is gone.") };
            self.save_config(&config, &Self::with_preset(&config, &self.off_mods()?, preset))?;
            return Ok(json!({"ok": true}));
        }
        if name.eq_ignore_ascii_case(NO_MODS) {
            return bad("That preset is always there. Pick another name.");
        }
        let mut list = Self::read_list(&self.presets_path())?;
        let at = list.iter().position(|p| p["name"] == name);
        match (action, at) {
            ("save", at) => {
                let new = json!({"name": name, "scenarioId": config["game"]["scenarioId"], "mods": mods(&config)});
                match at {
                    Some(i) => list[i] = new,
                    None if list.len() >= PRESETS_MOST => return bad("There are too many presets. Delete one first."),
                    None => list.push(new),
                }
            }
            ("delete", Some(i)) => drop(list.remove(i)),
            ("delete", None) => return bad("That preset is gone."),
            _ => return bad("Unknown action."),
        }
        write_atomic(&self.presets_path(), &to_text(&json!(list))).map_err(fail("Can't save the presets"))?;
        Ok(json!({"ok": true}))
    }

    /// Newest Workshop version of every mod that has a fixed version.
    fn updates(&self) -> Res<Value> {
        let list = self.list_mods()?;
        let wanted: Vec<&str> = list["mods"]
            .as_array()
            .map_or(&[][..], |a| a)
            .iter()
            .filter(|m| m["version"].is_string())
            .map(mod_id)
            .filter(|id| valid_id(id))
            .collect();
        let latest: BTreeMap<String, String> = workshop_mods(&wanted).iter().filter_map(newest).collect();
        if latest.is_empty() && !wanted.is_empty() {
            return Err((502, "Couldn't get versions from the Arma Workshop. Try again later.".into()));
        }
        let missing: Vec<_> = list["mods"]
            .as_array()
            .map_or(&[][..], |a| a)
            .iter()
            .filter(|m| m["version"].is_string() && !latest.contains_key(mod_id(m)))
            .map(|m| &m["name"])
            .collect();
        Ok(json!({"latest": latest, "missing": missing}))
    }

    /// Backup files, newest first.
    pub(crate) fn backup_files(&self) -> Vec<(String, f64)> {
        let prefix = self.backup_prefix();
        let mut out: Vec<_> = fs::read_dir(self.config.with_file_name(""))
            .into_iter()
            .flatten()
            .flatten()
            .map(|f| (f.file_name().to_string_lossy().into_owned(), mtime(&f.path())))
            .filter(|(name, _)| name.starts_with(&prefix))
            .collect();
        out.sort_by(|a, b| b.1.total_cmp(&a.1));
        out
    }

    fn read_backup(&self, name: &str) -> Option<Value> {
        let v: Value = serde_json::from_str(&fs::read_to_string(self.config.with_file_name(name)).ok()?).ok()?;
        v["game"].is_object().then_some(v)
    }

    fn list_backups(&self) -> Res<Value> {
        let (config, rev) = self.read_config()?;
        let list: Vec<_> = self
            .backup_files()
            .into_iter()
            .map(|(name, time)| {
                let changes = self.read_backup(&name).map(|b| diff(&config, &b));
                json!({"name": name, "time": time, "changes": changes})
            })
            .collect();
        Ok(json!({"rev": rev, "backups": list}))
    }

    /// Whether a helper may go back to a backup. It holds the whole config, so it could change what they may not touch.
    /// `restore` checks "rev", so the config can't become another one in between.
    pub(crate) fn helper_may_restore(&self, name: &str, settings: bool) -> Res<()> {
        let known = self.backup_files().iter().any(|(n, _)| n == name);
        let Some(target) = known.then(|| self.read_backup(name)).flatten() else { return bad("No such backup.") };
        let rest = |config: &Value| {
            let mut c = config.clone();
            match c["game"].as_object_mut() {
                // Presets, which belong to the mods, bring their scenario.
                Some(game) if !settings => ["mods", "scenarioId"].iter().for_each(|k| drop(game.shift_remove(*k))),
                _ => c["game"] = Value::Null,
            }
            c
        };
        if rest(&self.read_config()?.0) != rest(&target) {
            return Err((403, "That backup would also change settings that you may not change. Ask the owner.".into()));
        }
        Ok(())
    }

    fn restore(&self, body: &Value) -> Res<Value> {
        let _guard = self.lock.lock().unwrap();
        let old = self.check_rev(body)?;
        let name = body["name"].as_str().unwrap_or("");
        // Only names we listed ourselves, so a path can't escape the folder.
        if !self.backup_files().iter().any(|(n, _)| n == name) {
            return bad("No such backup.");
        }
        let Some(new) = self.read_backup(name) else { return bad("That backup is not a valid server config.") };
        self.save_config(&old, &new)?;
        Ok(json!({"ok": true}))
    }

    // ---------- process ----------

    /// A running server that uses our config. Matching the config keeps apart servers that share one folder.
    fn find_in<'a>(&self, all: &'a System) -> Option<&'a Process> {
        let config = fs::canonicalize(&self.config).ok()?;
        all.processes().values().find(|p| {
            let args = p.cmd();
            let name = args.first().and_then(|a| Path::new(a).file_name());
            if !name.is_some_and(|n| n.to_string_lossy().starts_with(SERVER)) || !care::may_be_server(all, p, &[&self.config, &server_program(&self.dir)]) {
                return false;
            }
            // The path may be relative to the folder it was started in, which other users' processes don't reveal.
            let cwd = p.cwd().unwrap_or(&self.dir);
            let used = args.iter().position(|a| a.eq_ignore_ascii_case("-config")).and_then(|i| args.get(i + 1));
            used.is_some_and(|u| fs::canonicalize(cwd.join(u)).is_ok_and(|u| u == config))
        })
    }

    /// The game that uses our profile folder, if it is hosting, and its log since hosting began.
    fn hosted(&self) -> Option<(Proc, String)> {
        let all = processes();
        let ours = |p: &&Process| is_game(p) && game_profile(p).as_ref() == Some(&self.profile);
        let p = all.processes().values().filter(ours).max_by_key(|p| p.memory())?;
        let path = self.log_path(self.runs().first()?);
        let started = p.start_time() as f64;
        if mtime(&path) < started {
            return None; // still the previous run's log
        }
        let log = read_lossy(&path);
        let part = hosting(&log)?;
        // Log lines only have a time of day, so count from the log's first line.
        let wait = (clock(part)? - log.lines().find_map(clock)?).rem_euclid(86400.0);
        Some((Proc { pid: p.pid().as_u32(), started: started + wait, memory: p.memory() }, part.to_string()))
    }

    fn find(&self) -> Option<Proc> {
        if self.lan.is_some() {
            return self.hosted().map(|h| h.0);
        }
        let all = processes();
        self.find_in(&all).map(|p| Proc { pid: p.pid().as_u32(), started: p.start_time() as f64, memory: p.memory() })
    }

    fn start(&self) -> Res<Value> {
        let _guard = self.lock.lock().unwrap();
        self.life.lock().unwrap().crashes.clear();
        self.spawn(None)
    }

    /// `save` is the id of a save to load, for this start only. Restarts by Commander don't have it.
    fn spawn(&self, save: Option<&str>) -> Res<Value> {
        let busy = BUSY_FOLDER.lock().unwrap(); // held until the end, so an update can't begin while we start
        if busy.as_ref() == Some(&self.dir) {
            return Err((409, "The server is being updated. Start it when that is done.".into()));
        }
        if self.find().is_some() {
            return Err((409, "The server is already running.".into()));
        }
        self.read_config()?;
        let mut command = tool(server_program(&self.dir));
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0); // closing Commander must not stop the server
        let mut child = command
            .arg("-config")
            .arg(&self.config)
            .arg("-profile")
            .arg(&self.profile)
            .args(launch_args(&self.args, save))
            // A line with FPS, memory and players every 10 s, for the speed graphs, unless their own options ask already.
            .args((!self.args.split_whitespace().any(|a| a.eq_ignore_ascii_case("-logStats"))).then_some(["-logStats", "10000"]).into_iter().flatten())
            .current_dir(&self.dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(fail("Can't start the server"))?;
        let mut life = self.life.lock().unwrap();
        (life.run, life.fresh, life.asked, life.due) = (Some((child.id(), epoch(SystemTime::now()).floor())), true, false, false);
        (life.ready, life.good) = (None, false); // this run has to prove its mods again
        life.note.clear();
        thread::spawn(move || child.wait());
        Ok(json!({"ok": true}))
    }

    fn stop(&self, force: bool) -> Res<Value> {
        let all = processes();
        let Some(p) = self.find_in(&all) else { return Err((409, "The server is not running.".into())) };
        self.life.lock().unwrap().asked = true;
        match if force { p.kill() } else { ask_to_stop(p) } {
            true => Ok(json!({"ok": true})),
            false => {
                self.life.lock().unwrap().asked = false;
                Err((500, "Couldn't stop the server. It may belong to another user.".into()))
            }
        }
    }

    fn restart(&self) -> Res<Value> {
        let _guard = self.lock.lock().unwrap();
        self.stop_and_start()
    }

    fn stop_and_start(&self) -> Res<Value> {
        self.stop_and_wait()?;
        self.spawn(None)
    }

    fn stop_and_wait(&self) -> Res<()> {
        self.stop(false)?;
        let begin = Instant::now();
        while self.find().is_some() {
            if begin.elapsed() > Duration::from_secs(60) {
                return Err((500, "The server didn't stop within 60 seconds, so it wasn't restarted.".into()));
            }
            thread::sleep(Duration::from_millis(250));
        }
        Ok(())
    }

    /// The planned restart, with what the automation wants done in between. The server starts again even if that fails.
    /// Says what was done and what went wrong. An update can take long, so nobody has to wait for the lock meanwhile.
    fn planned_restart<'a>(&'a self, app: &Arc<App>, auto: &Value, guard: MutexGuard<'a, ()>) -> (MutexGuard<'a, ()>, Res<Value>, Vec<String>) {
        let (mut guard, mut more) = (guard, vec![]);
        if let Err(e) = self.stop_and_wait() {
            return (guard, Err(e), more);
        }
        if auto["armaUpdate"] == true {
            let mut life = self.life.lock().unwrap();
            // The run is over and that is no crash; `watch` must not think about it while the lock is free.
            (life.run, life.asked, life.note) = (None, false, "Updating the Arma server, it starts again after that".into());
            drop(life);
            drop(guard);
            match app.update_and_wait(self) {
                Ok(text) if text.contains("already") => {}
                Ok(_) => more.push("The Arma server was updated.".into()),
                Err((_, e)) => more.push(format!("The Arma server could not be updated: {e}")),
            }
            guard = self.lock.lock().unwrap();
        }
        match self.next_scenario(&auto["rotation"]) {
            Ok(Some(name)) => more.push(format!("Now playing: {name}.")),
            Ok(None) => {}
            Err((_, e)) => more.push(format!("The scenario stays the same: {e}")),
        }
        let result = match self.find() {
            Some(_) => Ok(json!({"ok": true})), // someone was faster
            None => self.spawn(None),
        };
        if let Err((_, e)) = &result {
            self.life.lock().unwrap().note = e.clone();
        }
        (guard, result, more)
    }

    /// The log of a run that began at `started`. The newest log can still be the previous run's.
    pub(crate) fn log_since(&self, started: f64) -> Option<PathBuf> {
        self.runs().first().map(|r| self.log_path(r)).filter(|l| mtime(l) >= started)
    }

    fn players_since(&self, started: f64) -> Vec<String> {
        self.log_since(started).map(|l| players(&read_lossy(&l))).unwrap_or_default()
    }

    /// Notice starts, stops and crashes, then do what this server's automation says. Called every few seconds.
    fn watch(&self, app: &Arc<App>, now: i32) {
        let auto = self.auto.lock().unwrap().clone();
        let (webhook, times) = (auto["webhook"].as_str().unwrap_or(""), &auto["times"]);
        let names = auto["names"] == true && !webhook.is_empty();
        let desktop = DESKTOP.get();
        let wants = |key: &str| desktop.is_some() && auto[key] == true;
        let join = wants("notifyJoin");
        let alerting = join || wants("notifyCrash") || wants("notifyStartStop");
        if auto["crash"] != true && webhook.is_empty() && times.as_array().is_none_or(|t| t.is_empty()) && !alerting && auto["safeMods"] != true && auto["backupSaves"] != true {
            return;
        }
        // Busy means the config is being saved, or the server is being started or restarted.
        let Ok(mut guard) = self.lock.try_lock() else { return };
        let mut news: Vec<String> = vec![];
        // The same news for the desktop: the switch it belongs to, and a short text.
        let mut alerts: Vec<(&str, String)> = vec![];
        let found = self.find();
        let mut life = self.life.lock().unwrap();
        let last = life.minute.replace(now);
        let first = last.is_none();
        life.due |= last.is_some_and(|last| is_due(times, last, now));
        match (found, life.run) {
            (Some(p), known) => {
                if known.is_none_or(|k| k.0 != p.pid) {
                    let crashes = std::mem::take(&mut life.crashes);
                    *life = Life { run: Some((p.pid, p.started)), fresh: !first, minute: Some(now), crashes, saves_next: life.saves_next, ..Life::default() };
                    if (names || join) && first {
                        life.players = self.players_since(p.started);
                    }
                }
                if std::mem::take(&mut life.fresh) {
                    life.players.clear();
                    news.push("started.".into());
                    alerts.push(("notifyStartStop", "Started.".into()));
                }
                if auto["safeMods"] == true && !life.good && self.proved(p.started, &mut life.ready) {
                    life.good = true;
                    if let Err((_, e)) = self.remember_good_mods() {
                        life.note = e;
                    }
                }
                // shortcut: reads the whole log each time, read only the new part if one session's log passes ~50 MB
                let online = if names || join || life.due { self.players_since(p.started) } else { vec![] };
                if join {
                    let came: Vec<_> = online.iter().filter(|n| !life.players.contains(n)).map(String::as_str).collect();
                    if !came.is_empty() {
                        alerts.push(("notifyJoin", format!("Joined: {}. {} online.", came.join(", "), online.len())));
                    }
                }
                if names {
                    let missing = |a: &[String], b: &[String]| a.iter().filter(|n| !b.contains(n)).map(|n| plain(n)).collect::<Vec<_>>().join(", ");
                    let (came, left) = (missing(&online, &life.players), missing(&life.players, &online));
                    let parts = [("joined", came), ("left", left)].into_iter().filter(|p| !p.1.is_empty());
                    news.extend(parts.map(|(what, who)| format!("{what}: {who}. {} online.", online.len())));
                }
                if names || join {
                    life.players = online.clone();
                }
                if life.due && (auto["whenEmpty"] != true && auto["armaUpdate"] != true || online.is_empty()) {
                    life.due = false;
                    drop(life);
                    let (again, result, more) = self.planned_restart(app, &auto, guard);
                    guard = again;
                    self.life.lock().unwrap().fresh = false;
                    let more: String = more.iter().map(|m| format!(" {m}")).collect();
                    alerts.push(match &result {
                        Ok(_) => ("notifyStartStop", format!("Restarted as planned.{more}")),
                        Err((_, e)) => ("notifyCrash", format!("Could not do its planned restart: {e}{more}")),
                    });
                    news.push(match result {
                        Ok(_) => format!("restarted as planned.{}", plain(&more)),
                        Err((_, e)) => format!("could not do its planned restart: {}{}", plain(&e), plain(&more)),
                    });
                    life = self.life.lock().unwrap();
                }
            }
            (None, None) => life.due = false,
            (None, Some((pid, started))) => {
                if processes().process(sysinfo::Pid::from_u32(pid)).is_some() {
                    return; // still closing, or its config file can't be found right now
                }
                (life.run, life.due, life.fresh, life.ready) = (None, false, false, None);
                let unproved = !std::mem::take(&mut life.good);
                let log = self.log_since(started);
                if std::mem::take(&mut life.asked) || log.as_ref().is_some_and(|l| ended_well(&read_lossy(l))) {
                    news.push("stopped.".into());
                    alerts.push(("notifyStartStop", "Stopped.".into()));
                } else {
                    life.crashes.retain(|c| c.elapsed() < CRASH_WINDOW);
                    life.crashes.push(Instant::now());
                    let often = life.crashes.len() >= MAX_CRASHES;
                    drop(life);
                    let mut text = "crashed.".to_string();
                    let mut short = "Crashed.".to_string();
                    let back = if auto["safeMods"] == true && unproved { self.go_back_to_good_mods() } else { Ok(vec![]) };
                    if let Err((_, e)) = &back {
                        text += &format!(" Could not go back to its older mods: {}", plain(e));
                        short += &format!(" Could not go back to its older mods: {e}");
                    }
                    let back = back.unwrap_or_default().join(", ");
                    if !back.is_empty() {
                        let what = format!("It crashed after mod changes, so it went back to the versions that worked: {back}.");
                        let result = self.spawn(None);
                        let mut life = self.life.lock().unwrap();
                        life.fresh = false;
                        life.note = match result {
                            Ok(_) => what,
                            Err((_, e)) => format!("{what} {e}"),
                        };
                        text += &format!(" {}", plain(&life.note));
                        short += &format!(" {}", life.note);
                    } else if auto["crash"] == true {
                        let result = if often { bad(format!("Crashed {MAX_CRASHES} times in 10 minutes, so it stays off.")) } else { self.spawn(None) };
                        let mut life = self.life.lock().unwrap();
                        life.fresh = false;
                        match result {
                            Ok(_) => {
                                text += " Starting it again.";
                                short += " Starting it again.";
                            }
                            Err((_, e)) => {
                                text += &format!(" {}", plain(&e));
                                short += &format!(" {e}");
                                life.note = e;
                            }
                        }
                    }
                    let why = log.map(|l| last_crash(&read_lossy(&l.with_file_name("crash.log")))).unwrap_or_default();
                    if !why.is_empty() {
                        text += &format!("\nLast entry in its crash log:\n```\n{why}\n```");
                    }
                    news.push(text);
                    alerts.push(("notifyCrash", short));
                    life = self.life.lock().unwrap();
                }
            }
        }
        let look_at_saves = auto["backupSaves"] == true && life.saves_next.is_none_or(|t| t <= Instant::now());
        drop(life); // copying a save can take a moment, and the window asks for the state meanwhile
        if look_at_saves {
            let (wait, result) = self.back_up_by_itself();
            self.life.lock().unwrap().saves_next = Some(Instant::now() + wait);
            if let Err((_, e)) = result {
                news.push(format!("could not back up its save games: {}", plain(&e)));
                alerts.push(("notifyCrash", format!("Could not back up the save games: {e}")));
            }
        }
        if (alerting || !webhook.is_empty())
            && let Some(free) = self.low_disk_news()
        {
            let text = format!("The disk is almost full: {} left.", care::gigabytes(free));
            news.push(format!("has a problem. {text}"));
            alerts.push(("notifyCrash", text));
        }
        drop(guard);
        if !webhook.is_empty() && !news.is_empty() {
            let name = self.read_config().map_or(Value::Null, |c| c.0["game"]["name"].clone());
            let name = plain(name.as_str().unwrap_or("Arma server"));
            post(webhook, &news.iter().map(|n| format!("**{name}** {n}")).collect::<Vec<_>>().join("\n"));
        }
        if let (Some(desktop), Some(text)) = (desktop, chosen(&auto, &alerts)) {
            let name = self.read_config().map_or(Value::Null, |c| c.0["game"]["name"].clone());
            (desktop.notify)(name.as_str().unwrap_or("Arma server"), &text);
        }
    }

    pub(crate) fn is_starting(&self) -> bool {
        self.find().is_some_and(|p| self.log_since(p.started).is_none_or(|l| starting(&read_lossy(&l)).is_some()))
    }

    fn lan_state(&self) -> Value {
        let mut out = json!({"name": "LAN game", "running": false, "admin": true});
        if let Some((p, log)) = self.hosted() {
            out["running"] = json!(true);
            out["uptime"] = json!((epoch(SystemTime::now()) - p.started).max(0.0));
            out["memoryMb"] = json!(p.memory >> 20);
            out["players"] = json!(players(&log));
            let address = log.lines().next().and_then(|l| l.split_once("address ")?.1.split(',').next());
            out["port"] = json!(address.and_then(|a| a.rsplit_once(':')?.1.parse::<u16>().ok()));
        }
        out
    }

    pub(crate) fn state(&self) -> Res<Value> {
        if self.lan.is_some() {
            return Ok(self.lan_state());
        }
        let (config, _) = self.read_config()?;
        let game = &config["game"];
        let mut out = json!({
            "name": game["name"], "scenario": scenario_name(game["scenarioId"].as_str().unwrap_or("")), "maxPlayers": game["maxPlayers"],
            "port": config["bindPort"].as_u64().unwrap_or(2001), "running": false, "admin": config["rcon"]["password"].is_string(),
            "note": self.life.lock().unwrap().note, "lowDisk": self.low_disk(),
        });
        if let Some(p) = self.find() {
            out["running"] = json!(true);
            out["uptime"] = json!((epoch(SystemTime::now()) - p.started).max(0.0));
            out["memoryMb"] = json!(p.memory >> 20);
            out["players"] = json!(self.players_since(p.started));
            out["needsRestart"] = json!(mtime(&self.config) > p.started + 1.0);
        }
        Ok(out)
    }

    // ---------- admin ----------

    /// Add a remote admin block that only this PC can reach.
    fn enable_admin(&self, port: u64) -> Res<Value> {
        let _guard = self.lock.lock().unwrap();
        let (old, _) = self.read_config()?;
        if old.get("rcon").is_some() {
            return bad("Admin controls are already on.");
        }
        let mut new = old.clone();
        new["rcon"] = json!({"address": "127.0.0.1", "port": port, "password": random_password()?, "permission": "admin", "maxClients": 4});
        self.save_config(&old, &new)?;
        Ok(json!({"ok": true}))
    }

    /// Run one admin command and return the server's answer.
    fn command(&self, cmd: &str) -> Res<String> {
        let Some(p) = self.find() else { return Err((409, "The server is not running.".into())) };
        if let Some(password) = &self.lan {
            let c = json!({"password": password, "port": LAN_PORT});
            return self.command_at(&c, p.pid, cmd).map_err(|(code, e)| (code, if code == 502 { LAN_NO_ANSWER.into() } else { e }));
        }
        self.command_at(&self.read_config()?.0["rcon"], p.pid, cmd)
    }

    fn command_at(&self, c: &Value, pid: u32, cmd: &str) -> Res<String> {
        let Some(password) = c["password"].as_str() else { return Err((409, "Admin controls are off.".into())) };
        let (host, port) = (c["address"].as_str().unwrap_or("127.0.0.1"), c["port"].as_u64().unwrap_or(FIRST_RCON_PORT));
        let host = if host == "0.0.0.0" { "127.0.0.1" } else { host };
        let mut slot = self.rcon.lock().unwrap();
        // The server forgets quiet clients after about 45 seconds. Reuse the session until then, because it allows few.
        let mut session = match slot.take().filter(|r| r.pid == pid && r.used.elapsed() < Duration::from_secs(20)) {
            Some(r) => r,
            None => Rcon::login(&format!("{host}:{port}"), password, pid)?,
        };
        let answer = session.run(cmd)?;
        *slot = Some(session);
        Ok(answer)
    }

    fn online(&self) -> Res<Vec<(u32, String, String)>> {
        Ok(parse_players(&self.command("players")?))
    }

    /// The name of a player for the list of who did what, or the id if they aren't online.
    pub(crate) fn player_name(&self, uid: &str) -> String {
        if uid.is_empty() {
            return String::new();
        }
        let found = self.online().ok().and_then(|all| all.into_iter().find(|p| p.1 == uid)).map(|p| p.2);
        found.unwrap_or_else(|| uid.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(36).collect())
    }

    fn admin(&self, body: &Value) -> Res<Value> {
        let uid = body["uid"].as_str().unwrap_or("");
        let uid_ok = uid.len() == 36 && uid.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
        let answer = match body["action"].as_str().unwrap_or("") {
            "players" => {
                let list: Vec<_> = self.online()?.into_iter().map(|(_, uid, name)| json!({"uid": uid, "name": name})).collect();
                return Ok(json!({"players": list}));
            }
            "bans" => self.command("ban list")?,
            _ if !uid_ok => return bad("Bad player ID."),
            "kick" => {
                // Player numbers get reused, so look the number up right before the kick.
                let Some((number, ..)) = self.online()?.into_iter().find(|p| p.1 == uid) else {
                    return bad("That player already left.");
                };
                self.command(&format!("kick {number}"))?
            }
            "ban" => {
                let Some(seconds) = body["seconds"].as_u64() else { return bad("Bad ban length.") };
                let reason: String = body["reason"].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(100).collect();
                self.command(format!("ban create {uid} {seconds} {reason}").trim_end())?
            }
            "unban" => self.command(&format!("ban remove {uid}"))?,
            _ => return bad("Unknown action."),
        };
        Ok(json!({"answer": answer}))
    }

    // ---------- logs ----------

    /// Log folders, newest first (their names sort by date).
    fn runs(&self) -> Vec<String> {
        let mut out: Vec<_> = fs::read_dir(self.profile.join("logs"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|f| f.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("logs_"))
            .collect();
        out.sort_unstable_by(|a, b| b.cmp(a));
        out
    }

    /// Everyone who played in the last runs, newest first, from the logs. Times are this computer's own.
    fn history(&self) -> Res<Value> {
        let running = self.find();
        let mut people: HashMap<String, Value> = HashMap::new();
        for (i, run) in self.runs().iter().take(HISTORY_RUNS).enumerate() {
            let Some(start) = run_start(run) else { continue };
            let path = self.log_path(run);
            let live = i == 0 && running.as_ref().is_some_and(|p| mtime(&path) >= p.started);
            let (visits, end) = visits(&read_lossy(&path), start);
            for v in visits.into_iter().rev() {
                let key = if v.uid.is_empty() { v.name.clone() } else { v.uid.clone() };
                let online = live && v.to.is_none();
                let seconds = v.to.unwrap_or(end) - v.from;
                let day = stamp(v.from.max(0) as u64);
                let from = format!("{}-{}-{} {}:{}", &day[..4], &day[4..6], &day[6..8], &day[9..11], &day[11..13]);
                let known = people.entry(key).or_insert_with(|| {
                    json!({"uid": v.uid, "name": v.name, "last": from, "order": v.from, "online": false, "seconds": 0, "count": 0, "visits": []})
                });
                known["seconds"] = json!(known["seconds"].as_i64().unwrap_or(0) + seconds);
                known["count"] = json!(known["count"].as_u64().unwrap_or(0) + 1);
                if online {
                    known["online"] = json!(true);
                }
                if let Some(list) = known["visits"].as_array_mut().filter(|l| l.len() < 20) {
                    list.push(json!({"from": from, "seconds": seconds}));
                }
            }
        }
        let mut list: Vec<_> = people.into_values().collect();
        list.sort_by_key(|p| std::cmp::Reverse((p["online"].as_bool(), p["order"].as_i64())));
        Ok(json!({"players": list, "runs": self.runs().len().min(HISTORY_RUNS)}))
    }

    /// Server FPS, memory (MB) and players over one run, as [time, fps, memory, players], oldest first.
    fn stats(&self, wanted: &str) -> Res<Value> {
        let runs = self.runs();
        let run = if wanted.is_empty() { runs.first() } else { runs.iter().find(|r| *r == wanted) };
        let Some(run) = run else {
            return if wanted.is_empty() { Ok(json!({"points": []})) } else { bad("No such log.") };
        };
        let mut points = vec![];
        if let Some(mut now) = run_start(run) {
            for line in read_lossy(&self.log_path(run)).lines() {
                now = later(now, line);
                if let Some((fps, memory, players)) = stat(line) {
                    points.push((now, fps, memory, players));
                }
            }
        }
        // Merged points keep the worst of their group, so that short dips stay visible.
        let points: Vec<_> = points
            .chunks(points.len().div_ceil(STATS_POINTS).max(1))
            .filter_map(|group| group.iter().copied().reduce(|a, b| (a.0, a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))))
            .collect();
        Ok(json!({"run": run, "points": points}))
    }

    fn log_path(&self, run: &str) -> PathBuf {
        self.profile.join("logs").join(run).join("console.log")
    }

    fn log(&self, wanted: &str) -> Res<Value> {
        let runs = self.runs();
        let i = if wanted.is_empty() { Some(0) } else { runs.iter().position(|r| r == wanted) };
        let Some(run) = i.and_then(|i| runs.get(i)) else {
            return if wanted.is_empty() { Ok(json!({"runs": []})) } else { bad("No such log.") };
        };
        // shortcut: reads whole logs each time, read only the new part if one session's log passes ~50 MB
        let text = read_lossy(&self.log_path(run));
        let older: Vec<_> = runs.iter().skip(i.unwrap_or(0) + 1).take(5).collect();
        let usual: HashSet<String> = older.iter().flat_map(|r| errors(&read_lossy(&self.log_path(r)))).map(|e| e.0).collect();
        let list: Vec<_> = errors(&text)
            .into_iter()
            .map(|(text, count)| json!({"new": !usual.contains(&text), "text": text, "count": count}))
            .collect();
        Ok(json!({
            "runs": runs, "run": run, "compared": older.len(), "errors": list,
            "crash": crash_cause(&read_lossy(&self.log_path(run).with_file_name("crash.log"))),
            "crashed": !ended_well(&text),
            // A game that hosts a LAN game logs other things.
            "starting": if self.lan.is_none() && !ended_well(&text) { starting(&text) } else { None },
        }))
    }

    /// The full log lines of a run from byte `from` on, at most about 1 MB at a time.
    fn lines(&self, run: &str, from: &str) -> Res<Value> {
        if !self.runs().iter().any(|r| r == run) {
            return bad("No such log.");
        }
        let from: u64 = from.parse().unwrap_or(0);
        let mut new = vec![];
        let read = |out: &mut Vec<u8>| {
            let mut f = fs::File::open(self.log_path(run))?;
            f.seek(SeekFrom::Start(from))?;
            f.take(1 << 20).read_to_end(out)
        };
        read(&mut new).map_err(fail("Can't read the log"))?;
        // Leave a half-written line for the next time, unless it fills everything.
        let end = match new.iter().rposition(|b| *b == b'\n') {
            Some(i) => i + 1,
            None if new.len() == 1 << 20 => new.len(),
            None => 0,
        };
        let mut text = String::from_utf8_lossy(&new[..end]).into_owned();
        if let Some(password) = &self.lan {
            text = text.replace(password, "***"); // the game logs its start options
        }
        Ok(json!({"text": text, "next": from + end as u64, "more": new.len() == 1 << 20}))
    }
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0, |crc, b| (0..8).fold(crc ^ *b as u32, |c, _| (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg())))
}

fn packet(payload: &[u8]) -> Vec<u8> {
    let body = [&[0xFF], payload].concat();
    [b"BE", &crc32(&body).to_le_bytes()[..], &body].concat()
}

const NO_ANSWER: &str = "The server isn't answering admin commands. If you just turned them on, restart the server. If it's still loading, wait a moment.";
const LAN_NO_ANSWER: &str = "The game isn't answering admin commands. Under Servers, open LAN games and add the line there to Steam, then start the game again.";

impl Rcon {
    fn login(address: &str, password: &str, pid: u32) -> Res<Rcon> {
        let no_answer = |_| (502, NO_ANSWER.to_string());
        let socket = UdpSocket::bind("0.0.0.0:0").and_then(|s| s.connect(address).map(|_| s)).map_err(no_answer)?;
        socket.send(&packet(&[&[0], password.as_bytes()].concat())).map_err(no_answer)?;
        let mut r = Rcon { socket, seq: 0, pid, used: Instant::now() };
        match r.receive(Duration::from_secs(3)).as_deref() {
            Some([0, 1]) => Ok(r),
            Some([0, ..]) => Err((502, "The server refused the admin password. Restart the server to use the saved config.".into())),
            _ => Err((502, NO_ANSWER.into())),
        }
    }

    /// Next packet's type and data. Server messages (type 2) must be acknowledged or they are sent again.
    fn receive(&mut self, wait: Duration) -> Option<Vec<u8>> {
        let mut buf = [0u8; 65536];
        self.socket.set_read_timeout(Some(wait.max(Duration::from_millis(1)))).ok()?;
        let n = self.socket.recv(&mut buf).ok()?;
        let data = buf[..n].strip_prefix(b"BE").and_then(|d| d.get(5..))?;
        if let [2, seq, ..] = data {
            self.socket.send(&packet(&[2, *seq])).ok()?;
        }
        Some(data.to_vec())
    }

    /// Reforger answers with server messages: first "Processing Command: x", then the result.
    fn run(&mut self, cmd: &str) -> Res<String> {
        self.socket.send(&packet(&[&[1, self.seq], cmd.as_bytes()].concat())).map_err(|_| (502, NO_ANSWER.to_string()))?;
        self.seq = self.seq.wrapping_add(1);
        let echo = format!("Processing Command: {cmd}");
        let end = Instant::now() + Duration::from_secs(8);
        let (mut started, mut seen, mut lines) = (false, vec![], Vec::<String>::new());
        while Instant::now() < end {
            let left = end.saturating_duration_since(Instant::now());
            let wait = if lines.is_empty() { left } else { Duration::from_millis(200) };
            let Some(data) = self.receive(wait) else { break };
            let [2, seq, text @ ..] = &data[..] else { continue };
            let text = String::from_utf8_lossy(text).into_owned();
            if text == echo {
                started = true;
            } else if started && !seen.contains(seq) {
                lines.push(text);
            }
            seen.push(*seq);
        }
        self.used = Instant::now();
        match (started, lines.is_empty()) {
            (false, _) => Err((502, NO_ANSWER.into())),
            (true, true) => Err((504, "The server got the command but didn't confirm it. Check whether it worked.".into())),
            _ => Ok(lines.join("\n")),
        }
    }
}

/// Rows of "number ; player ID ; name" under the header line.
fn parse_players(text: &str) -> Vec<(u32, String, String)> {
    text.lines()
        .filter_map(|l| {
            let mut parts = l.splitn(3, " ; ");
            Some((parts.next()?.trim().parse().ok()?, parts.next()?.trim().to_string(), parts.next()?.trim().to_string()))
        })
        .collect()
}

pub(crate) fn valid_version(v: &str) -> bool {
    v.len() <= 32 && v.chars().all(|c| c.is_ascii_digit() || c == '.')
}

/// Download with curl, so the panel needs no TLS library of its own.
pub(crate) fn curl(args: &[&str], urls: &[String]) -> Option<Vec<u8>> {
    let mut c = tool("curl");
    if cfg!(not(windows)) {
        c.arg("--compressed"); // the curl that comes with Windows can't do this
    }
    let protocol = if TEST_GITHUB.is_some() { "=http,https" } else { "=https" };
    let out = c.args(["-gsL", "--proto", protocol]).args(args).arg("--").args(urls).output().ok()?;
    (!out.stdout.is_empty() || out.status.success()).then_some(out.stdout)
}

/// The data inside Workshop pages. One curl call per batch, so its connection is reused.
fn workshop(urls: &[String]) -> Vec<Value> {
    curl(&["--max-time", "20"], urls).map_or(vec![], |out| parse_workshop(&String::from_utf8_lossy(&out)))
}

/// The Workshop pages of many mods, a few at the same time.
fn workshop_mods(ids: &[&str]) -> Vec<Value> {
    thread::scope(|s| {
        let jobs: Vec<_> = ids
            .chunks(ids.len().div_ceil(6).max(1))
            .map(|ids| s.spawn(|| workshop(&ids.iter().map(|id| format!("{WORKSHOP}/{id}")).collect::<Vec<_>>())))
            .collect();
        jobs.into_iter().flat_map(|j| j.join().unwrap_or_default()).collect()
    })
}

/// The JSON that Workshop pages embed; several pages may follow each other.
fn parse_workshop(pages: &str) -> Vec<Value> {
    pages
        .split("<script id=\"__NEXT_DATA__\"")
        .skip(1)
        .filter_map(|part| {
            let mut data: Value = serde_json::from_str(part.split_once('>')?.1.split_once("</script>")?.0).ok()?;
            Some(data["props"]["pageProps"].take())
        })
        .collect()
}

fn valid_id(id: &str) -> bool {
    id.len() == 16 && id.chars().all(|c| c.is_ascii_hexdigit())
}

/// Id and newest version of the mod on a Workshop page.
fn newest(page: &Value) -> Option<(String, String)> {
    let asset = &page["asset"];
    let version = asset["currentVersionNumber"].as_str().filter(|v| !v.is_empty() && valid_version(v))?;
    Some((asset["id"].as_str().filter(|id| valid_id(id))?.to_string(), version.to_string()))
}

/// Config entries for everything a mod needs, deepest first, without repeats.
fn needed_mods(dependencies: &Value, out: &mut Vec<Value>) {
    for d in dependencies.as_array().map_or(&[][..], |a| a) {
        needed_mods(&d["dependencies"], out);
        let (Some(id), Some(version)) = (d["asset"]["id"].as_str(), d["version"].as_str()) else { continue };
        if valid_id(id) && valid_version(version) && !out.iter().any(|m| mod_id(m) == id) {
            out.push(json!({"modId": id, "name": d["asset"]["name"], "version": version}));
        }
    }
}

/// Search the Workshop. `query` is still URL-encoded.
fn search(query: &str, page: &str) -> Res<Value> {
    let ok = |c: char| c.is_ascii_alphanumeric() || "%-_.!~*'()".contains(c);
    if !query.chars().all(ok) || query.len() > 300 || !page.chars().all(|c| c.is_ascii_digit()) {
        return bad("Bad search.");
    }
    let Some(mut found) = workshop(&[format!("{WORKSHOP}?search={query}&page={page}")]).pop().filter(|p| p["assets"].is_object()) else {
        return Err((502, "Couldn't search the Arma Workshop. Try again later.".into()));
    };
    let rows: Vec<_> = found["assets"]["rows"]
        .as_array_mut()
        .map(std::mem::take)
        .unwrap_or_default()
        .into_iter()
        .filter(|a| a["id"].as_str().is_some_and(valid_id))
        .map(|a| {
            let summary: String = a["summary"].as_str().unwrap_or("").chars().take(220).collect();
            json!({"id": a["id"], "name": a["name"], "author": a["author"]["username"], "version": a["currentVersionNumber"],
                "summary": summary, "size": a["currentVersionSize"], "rating": a["averageRating"], "ratings": a["ratingCount"]})
        })
        .collect();
    Ok(json!({"count": found["assets"]["count"], "mods": rows}))
}

pub(crate) fn read_lossy(p: &Path) -> String {
    String::from_utf8_lossy(&fs::read(p).unwrap_or_default()).into_owned()
}

fn parse_dependencies(gproj: &str) -> HashSet<String> {
    let block = gproj.split_once("Dependencies {").and_then(|(_, rest)| rest.split_once('}')).map_or("", |b| b.0);
    block.split('"').skip(1).step_by(2).map(str::to_string).collect()
}

/// Error lines without their timestamp, in order of first appearance, with counts.
fn errors(log: &str) -> Vec<(String, u32)> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<(String, u32)> = Vec::new();
    for line in log.lines() {
        let mut words = line.split_whitespace().skip(1); // timestamp
        let (Some(category), Some(level)) = (words.next(), words.next()) else { continue };
        if level != "(E):" && level != "(F):" {
            continue;
        }
        let text = format!("{category}: {}", words.collect::<Vec<_>>().join(" "));
        match seen.get(&text) {
            Some(&i) => out[i].1 += 1,
            None => {
                seen.insert(text.clone(), out.len());
                out.push((text, 1));
            }
        }
    }
    out
}

/// The useful lines of crash.log, without its header, date and command line.
fn crash_cause(log: &str) -> String {
    let noise = ["---", "Log ", "Runtime mode", "CLI params"];
    log.lines()
        .map(str::trim)
        .filter(|l| !noise.iter().any(|n| l.starts_with(n)))
        .filter(|l| l.contains(|c: char| !c.is_ascii_digit() && !" .:".contains(c)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The newest entry of crash.log, short enough for a chat message, without this user's folder name.
/// Most entries are script errors that the server survives, so an entry alone doesn't mean that it crashed.
fn last_crash(log: &str) -> String {
    let entry = crash_cause(log.rsplit("\n----").next().unwrap_or(""));
    entry.replace(&*home().to_string_lossy(), "~").replace("```", "").chars().take(700).collect()
}

/// Whether a server's log ends like one that was closed normally. One that can't start closes too, but never gets this far.
fn ended_well(log: &str) -> bool {
    log.lines().rev().take(30).any(|l| l.contains("RPL ") && l.contains(": Replication finished."))
}

/// The part of a game log since hosting began, if the game is still hosting at the end of it.
fn hosting(log: &str) -> Option<&str> {
    let (mut found, mut at) = (None, 0);
    for line in log.split_inclusive('\n') {
        let (head, message) = line.split_once(": ").unwrap_or_default();
        // The category keeps out chat messages with the same words.
        match head.split_whitespace().nth(1) {
            Some("NETWORK") if message.starts_with("Starting RPL server") => found = Some(at),
            Some("NETWORK") if message.starts_with("Starting RPL client") => found = None, // joined someone else
            Some("ENGINE") if message.starts_with("Game destroyed") => found = None,
            _ => {}
        }
        at += line.len();
    }
    found.map(|at| &log[at..])
}

/// Seconds since midnight from the start of a log line.
fn clock(line: &str) -> Option<f64> {
    let mut parts = line.split_whitespace().next()?.splitn(3, ':').map(|p| p.parse::<f64>().ok());
    Some(parts.next()?? * 3600.0 + parts.next()?? * 60.0 + parts.next()??)
}

/// The time of a log line that follows one written at `now`, or `now` if the line has none.
fn later(now: i64, line: &str) -> i64 {
    let Some(clock) = clock(line) else { return now };
    // Lines only have a time of day. A big step back is midnight; small ones are lines out of order.
    let mut then = now - now.rem_euclid(86400) + clock as i64;
    if then + 43200 < now {
        then += 86400;
    }
    now.max(then)
}

/// FPS, memory in MB and players from a line that the server writes because of -logStats.
/// How far a server is with starting, from its log. None once players can join.
pub(crate) fn starting(log: &str) -> Option<Value> {
    let mut now = json!({"stage": "engine"});
    let mut count = 0;
    for line in log.lines() {
        if stat(line).is_some() {
            return None;
        }
        let Some((before, message)) = line.split_once(": ") else { continue };
        let message = message.trim();
        match before.split_whitespace().nth(1) {
            Some("DEFAULT") if message == "Entered online game state." => return None,
            Some("BACKEND") => {}
            _ => continue,
        }
        if message == "Required addons are ready to use." {
            now = json!({"stage": "scenario"});
        } else if let Some((_, name)) = message.strip_prefix("Addon Download started ").and_then(|m| m.split_once(" - ")) {
            count += 1;
            now = json!({"stage": "mods", "mod": name, "count": count});
        } else if now["stage"] != "mods" {
            continue;
        } else if let Some((_, to)) = message.strip_prefix("Updating ").and_then(|m| m.rsplit_once(" to ")) {
            now["to"] = json!(to);
        } else if let Some(speed) = message.strip_prefix("Download speed ").and_then(|m| m.strip_suffix(" KB/s")?.parse::<f64>().ok()) {
            now["speed"] = json!(speed);
        } else if let Some((name, bar)) = message.rsplit_once(": [")
            && let Some((percent, size)) = bar.split_once("] ").and_then(|b| b.1.split_once("% "))
            && let (Ok(percent), Some((have, all))) = (percent.parse::<u64>(), size.trim_end_matches(" MB").split_once('/'))
        {
            // "Name: [====>____] 17% 0/2 MB"
            now["mod"] = json!(name);
            (now["percent"], now["mb"], now["ofMb"]) = (json!(percent.min(100)), json!(have.parse::<u64>().ok()), json!(all.parse::<u64>().ok()));
        }
    }
    Some(now)
}

fn stat(line: &str) -> Option<(f64, u64, u64)> {
    // The message has to begin this way, which keeps out chat messages with the same words.
    let message = line.split_once(": ")?.1.strip_prefix("FPS: ")?;
    let number = |key: &str| message.split_once(key)?.1.split([' ', ',']).next()?.parse::<u64>().ok();
    let fps = message.split(',').next()?.parse::<f64>().ok().filter(|f| f.is_finite())?;
    Some((fps, number(", Mem: ")? / 1024, number(", Player: ")?))
}

/// One stay of a player on the server, in seconds of this computer's own time.
#[derive(Debug, PartialEq)]
struct Visit {
    id: u32,
    uid: String,
    name: String,
    from: i64,
    /// None if the log ends before they left.
    to: Option<i64>,
}

/// When a run began, from its folder name: logs_2026-11-28_20-39-32
fn run_start(run: &str) -> Option<i64> {
    let n: Vec<i64> = run.strip_prefix("logs_")?.split(['_', '-']).map(|p| p.parse().ok()).collect::<Option<_>>()?;
    let [y, m, d, hour, minute, second] = n[..] else { return None };
    // Date to days: http://howardhinnant.github.io/date_algorithms.html#days_from_civil
    let y = if m <= 2 { y - 1 } else { y };
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some(days * 86400 + hour * 3600 + minute * 60 + second)
}

/// All stays in a log that begins at `start`, in the order they began, and the time of its last line.
fn visits(log: &str, start: i64) -> (Vec<Visit>, i64) {
    let mut people: HashMap<u32, (&str, &str)> = HashMap::new(); // connection -> player id, name
    let mut out: Vec<Visit> = vec![];
    let mut now = start;
    for line in log.lines() {
        now = later(now, line);
        let begin = |id: u32, out: &mut Vec<Visit>| {
            if !out.iter().any(|v| v.id == id && v.to.is_none()) {
                out.push(Visit { id, uid: String::new(), name: String::new(), from: now, to: None });
            }
        };
        if let Some((_, rest)) = line.split_once(": Authenticated player: rplIdentity=0x") {
            let id = rest.split(' ').next().and_then(|h| u32::from_str_radix(h, 16).ok());
            if let (Some(id), Some((head, name))) = (id, rest.split_once(" name=")) {
                people.insert(id, (head.split_once("identityId=").map_or("", |u| u.1), name));
            }
        } else if let Some((_, rest)) = line.split_once(": ### Connecting player: connectionID=") {
            if let Some((id, name)) = rest.split_once(", Name=")
                && let Ok(id) = id.parse::<u32>()
            {
                begin(id, &mut out);
                if !name.is_empty() {
                    people.entry(id).or_default().1 = name;
                }
            }
        } else if let Some((_, id)) = line.split_once(": Player connected: connectionID=") {
            if let Ok(id) = id.trim().parse() {
                begin(id, &mut out);
            }
        } else if let Some((_, id)) = line.split_once(": Player disconnected: connectionID=")
            && let Ok(id) = id.trim().parse::<u32>()
        {
            let who = people.remove(&id); // the next player can get the same number
            if let Some(v) = out.iter_mut().find(|v| v.id == id && v.to.is_none()) {
                v.to = Some(now);
                (v.uid, v.name) = who.map_or(("".into(), "".into()), |(uid, name)| (uid.into(), name.into()));
            }
        }
    }
    for v in &mut out {
        if v.to.is_none()
            && let Some((uid, name)) = people.get(&v.id)
        {
            (v.uid, v.name) = (uid.to_string(), name.to_string());
        }
        if v.name.is_empty() {
            v.name = "Unknown player".into();
        }
    }
    (out, now)
}

/// Names of the players who are online at the end of a log.
fn players(log: &str) -> Vec<String> {
    let mut online = visits(log, 0).0;
    online.retain(|v| v.to.is_none());
    online.sort_by_key(|v| v.id);
    online.into_iter().map(|v| v.name).collect()
}

// ---------- server list ----------

pub struct App {
    pub port: u16,
    /// "commander", or "commander-server" without a window on a cloud machine. Also the start of its release files' names.
    pub program: &'static str,
    /// Who may connect from other PCs.
    pub access: Access,
    /// Other computers whose servers we control.
    machines: Mutex<Vec<Arc<Machine>>>,
    /// Set when the list of them can't be read. It isn't overwritten then.
    machines_broken: Option<String>,
    /// A server that is being copied to a cloud machine.
    pub(crate) moving: Mutex<Value>,
    file: PathBuf,
    servers: Mutex<Vec<Arc<Panel>>>,
    /// The last LAN game, kept after it ends so its log and crash reason can still be read.
    lan: Mutex<Option<Arc<Panel>>>,
    /// Set when the saved list can't be read. Saving is refused then, so it isn't overwritten.
    broken: Option<String>,
    /// When we last looked for a new panel version, and what we found.
    update: Mutex<Option<(Instant, Value)>>,
    job: Mutex<Job>,
}

/// The installation or update of an Arma server that runs now or ran last.
#[derive(Default)]
struct Job {
    running: bool,
    cancelled: bool,
    text: String,
    percent: Option<f64>,
    error: String,
    /// Id of the server, once it is done.
    server: String,
    pid: Option<u32>,
}

impl App {
    pub fn load(port: u16, file: PathBuf, usual_places: &[PathBuf]) -> App {
        let (machines, machines_broken) = match Self::load_machines(&file.with_file_name("machines.json")) {
            Ok(list) => (list, None),
            Err(e) => (vec![], Some(e)),
        };
        let mut app = App {
            port, program: "commander", access: Access::load(&file.with_file_name("")), machines: Mutex::new(machines), machines_broken, moving: Mutex::default(), file,
            servers: Mutex::new(vec![]), lan: Mutex::new(None), broken: None, update: Mutex::new(None), job: Mutex::default(),
        };
        let list: Res<Vec<Panel>> = match fs::read_to_string(&app.file) {
            Ok(text) => match serde_json::from_str::<Vec<Value>>(&text) {
                Ok(entries) => entries.iter().map(Panel::new).collect(),
                Err(e) => Err((500, e.to_string())),
            },
            // First start: use a server from one of the usual folders.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(usual_places
                .iter()
                .filter_map(|dir| Panel::new(&json!({"dir": dir})).ok())
                .filter(|p| p.check_files().is_ok())
                .collect()),
            Err(e) => Err((500, e.to_string())),
        };
        match list {
            Ok(list) => app.servers = Mutex::new(list.into_iter().map(Arc::new).collect()),
            Err((_, e)) => app.broken = Some(format!("Can't read your server list, {}: {e}", app.file.display())),
        }
        app
    }

    fn save(&self, list: &[Arc<Panel>]) -> Res<()> {
        let dir = self.file.with_file_name("");
        let entry = |p: &Arc<Panel>| {
            let mut entry = p.entry();
            entry["auto"] = p.auto.lock().unwrap().clone();
            entry
        };
        let text = to_text(&list.iter().map(entry).collect());
        fs::create_dir_all(dir).and_then(|_| write_private(&self.file, &text)).map_err(fail("Can't save the server list"))
    }

    pub(crate) fn readable(&self) -> Res<()> {
        self.broken.as_ref().map_or(Ok(()), |e| Err((500, e.clone())))
    }

    pub(crate) fn panels(&self) -> Vec<Arc<Panel>> {
        self.servers.lock().unwrap().clone()
    }

    fn list(&self) -> Res<Value> {
        self.readable()?;
        let servers = self.panels();
        let rows = servers.iter().map(|p| {
            let mut row = p.entry();
            row["id"] = json!(p.id());
            row["name"] = p.read_config().map_or(Value::Null, |(c, _)| c["game"]["name"].clone());
            row["running"] = json!(p.find().is_some());
            row
        });
        let lan = self.find_lan().map(|_| json!({"id": LAN, "name": "LAN game", "running": true}));
        let mine: Vec<Value> = rows.chain(lan).collect();
        Ok(mine.into_iter().chain(self.cloud_rows()).collect())
    }

    // ---------- other computers ----------

    fn load_machines(file: &Path) -> Result<Vec<Arc<Machine>>, String> {
        let trouble = |why: String| format!("Can't read the list of cloud machines, {}: {why}", file.display());
        match fs::read_to_string(file) {
            Ok(text) => {
                let list: Vec<Value> = serde_json::from_str(&text).map_err(|e| trouble(e.to_string()))?;
                list.iter().map(|v| Machine::load(v).map(Arc::new).ok_or_else(|| trouble("an entry is damaged".into()))).collect()
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
            Err(e) => Err(trouble(e.to_string())),
        }
    }

    fn save_machines(&self, list: &[Arc<Machine>]) -> Res<()> {
        if let Some(e) = &self.machines_broken {
            return Err((500, e.clone()));
        }
        let text = to_text(&list.iter().map(|m| m.save()).collect());
        fs::create_dir_all(self.file.with_file_name("")).and_then(|_| write_private(&self.file.with_file_name("machines.json"), &text)).map_err(fail("Can't save the list of cloud machines"))
    }

    fn machine(&self, id: &str) -> Res<Arc<Machine>> {
        self.machines.lock().unwrap().iter().find(|m| m.id == id).cloned().ok_or((404, "That computer is not in the list.".into()))
    }

    /// The servers on other computers, from their last answers. New answers come in the background,
    /// so a computer that is off doesn't hold up the others. Only the very first ones are waited for, shortly.
    fn cloud_rows(&self) -> Vec<Value> {
        let machines = self.machines.lock().unwrap().clone();
        machines.iter().for_each(|m| m.refresh());
        let begin = Instant::now();
        while machines.iter().any(|m| !m.known()) && begin.elapsed() < Duration::from_secs(3) {
            thread::sleep(Duration::from_millis(20));
        }
        let mut out = vec![];
        for m in machines {
            let seen = m.seen.lock().unwrap();
            for row in seen.last["servers"].as_array().map_or(&[][..], |a| a) {
                let id = text(row, "id");
                // It becomes part of our own requests.
                if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric()) {
                    continue;
                }
                let away = seen.trouble.is_some();
                let mut row = row.clone();
                (row["id"], row["machine"], row["machineName"]) = (json!(format!("{}@{id}", m.id)), json!(m.id), json!(m.name));
                (row["owner"], row["rights"], row["away"]) = (seen.last["owner"].clone(), seen.last["rights"].clone(), json!(away));
                if away {
                    row["running"] = json!(false);
                }
                out.push(row);
            }
        }
        out
    }

    /// The computers themselves, for the server list.
    fn list_machines(&self) -> Res<Value> {
        if let Some(e) = &self.machines_broken {
            return Err((500, e.clone()));
        }
        let machines = self.machines.lock().unwrap().clone();
        let row = |m: &Arc<Machine>| {
            let seen = m.seen.lock().unwrap();
            json!({"id": m.id, "name": m.name, "host": m.host, "port": m.port, "owner": seen.last["owner"], "version": seen.last["version"], "program": seen.last["program"],
                "rights": seen.last["rights"], "known": !seen.last.is_null(), "refused": seen.refused, "old": seen.old && seen.trouble.is_some(), "trouble": seen.trouble.as_ref().map(|t| &t.1)})
        };
        Ok(json!({"machines": machines.iter().map(row).collect::<Vec<_>>(), "moving": *self.moving.lock().unwrap()}))
    }

    fn change_machines(&self, body: &Value) -> Res<Value> {
        let id = text(body, "id");
        let replace = |new: Arc<Machine>| {
            let mut machines = self.machines.lock().unwrap();
            let mut list = machines.clone();
            match list.iter().position(|m| m.id == new.id) {
                Some(i) => list[i] = new.clone(),
                None => list.push(new.clone()),
            }
            self.save_machines(&list)?;
            *machines = list;
            Ok(json!({"id": new.id, "name": new.name}))
        };
        match text(body, "action") {
            "pair" => {
                let Some(code) = Code::parse(text(body, "code")) else { return bad("That is not a whole code. It starts with CMDR- and is one long word. Copy all of it.") };
                self.save_machines(&self.machines.lock().unwrap())?; // the code works once, so find out first whether its key can be kept
                replace(Arc::new(Machine::pair(&code)?))
            }
            "address" => {
                let typed = text(body, "address").trim();
                let (host, port) = match typed.rsplit_once(':').filter(|(h, _)| !h.contains(':')) {
                    Some((host, port)) => (host, port.parse::<u16>().ok()),
                    None => (typed, None),
                };
                let old = self.machine(id)?;
                let mut saved = old.save();
                (saved["host"], saved["port"]) = (json!(host), json!(port.unwrap_or(old.port)));
                let Some(new) = Machine::load(&saved) else { return bad("That is not an address. It looks like 203.0.113.7 or arma.example.com, maybe with :8792 behind it.") };
                replace(Arc::new(new))
            }
            "retry" => {
                let m = self.machine(id)?;
                m.retry();
                m.refresh();
                Ok(json!({"ok": true}))
            }
            "forget" => {
                let mut machines = self.machines.lock().unwrap();
                let list: Vec<_> = machines.iter().filter(|m| m.id != id).cloned().collect();
                self.save_machines(&list)?;
                *machines = list;
                Ok(json!({"ok": true}))
            }
            _ => bad("Unknown action."),
        }
    }

    /// The game this PC hosts right now. Commander never starts one.
    fn find_lan(&self) -> Option<Arc<Panel>> {
        let profile = processes().processes().values().filter(|p| is_game(p)).find_map(game_profile)?;
        let mut last = self.lan.lock().unwrap();
        let game = match last.clone().filter(|p| p.profile == profile) {
            Some(p) => p,
            None => Arc::new(Panel::lan(profile, self.lan_password(&last).ok()?)),
        };
        game.hosted()?;
        *last = Some(game.clone());
        Some(game)
    }

    /// Made once and kept, because it also goes into the game's launch options. The guard stops two requests from making two.
    fn lan_password(&self, _guard: &MutexGuard<Option<Arc<Panel>>>) -> Res<String> {
        let file = self.file.with_file_name("lan-password.txt");
        if let Ok(saved) = fs::read_to_string(&file)
            && !saved.trim().is_empty()
        {
            return Ok(saved.trim().to_string());
        }
        let password = random_password()?;
        let folder = self.file.with_file_name("");
        fs::create_dir_all(folder).and_then(|_| write_private(&file, &password)).map_err(fail("Can't save the LAN password"))?;
        Ok(password)
    }

    /// Steam launch options that turn on remote admin in the game, for this PC only. "Adress" is the game's own spelling.
    fn lan_options(&self) -> Res<Value> {
        let password = self.lan_password(&self.lan.lock().unwrap())?;
        Ok(json!({"options": format!("-rconIpAdress 127.0.0.1 -rconPort {LAN_PORT} -rconPassword {password} -logStats 10000")}))
    }

    /// Add a server, or replace the one whose id is given. Never touches the server's own files.
    fn put(&self, body: &Value) -> Res<Value> {
        self.readable()?;
        let new = Panel::new(body)?;
        new.check_files()?;
        let id = new.id();
        let mut servers = self.servers.lock().unwrap();
        let mut list = servers.clone();
        let old = list.iter().position(|p| body["id"] == p.id());
        if list.iter().enumerate().any(|(i, p)| p.id() == id && Some(i) != old) {
            return bad("That server is already in the list.");
        }
        match old {
            Some(i) => {
                *new.auto.lock().unwrap() = list[i].auto.lock().unwrap().clone();
                list[i] = Arc::new(new);
            }
            None => list.push(Arc::new(new)),
        }
        self.save(&list)?;
        *servers = list;
        drop(servers);
        if let Some(old) = body["id"].as_str().filter(|old| !old.is_empty() && *old != id) {
            self.access.server_changed(old, Some(&id));
        }
        Ok(json!({"id": id}))
    }

    fn forget(&self, body: &Value) -> Res<Value> {
        self.readable()?;
        let mut servers = self.servers.lock().unwrap();
        let list: Vec<_> = servers.iter().filter(|p| body["id"] != p.id()).cloned().collect();
        self.save(&list)?;
        *servers = list;
        drop(servers);
        self.access.server_changed(text(body, "id"), None);
        Ok(json!({"ok": true}))
    }

    /// What a server does by itself. The page only learns whether there is a Discord link, because the link is a secret.
    fn automation(&self, panel: &Panel) -> Value {
        let mut out = panel.auto.lock().unwrap().clone();
        let webhook = out["webhook"].take();
        out["webhook"] = json!(webhook != "");
        // commander-server always starts with its machine; its installer takes care of that.
        if self.program == "commander" {
            out["startup"] = json!(startup_is_on());
        }
        out
    }

    /// A missing "webhook" keeps the saved link. A new link must work, which a first message shows.
    fn set_automation(&self, panel: &Panel, body: &Value) -> Res<Value> {
        self.readable()?;
        let old = panel.auto.lock().unwrap().clone();
        let mut wanted = body.clone();
        if wanted["webhook"].is_null() {
            wanted["webhook"] = old["webhook"].clone();
        }
        // An older Commander doesn't know all of these, so missing ones stay as they are.
        for key in ["notifyCrash", "notifyStartStop", "notifyJoin", "safeMods", "rotation", "armaUpdate", "backupSaves"] {
            if wanted[key].is_null() {
                wanted[key] = old[key].clone();
            }
        }
        let new = automation(&wanted)?;
        let some = |key: &str| new[key].as_array().is_some_and(|a| !a.is_empty());
        if (some("rotation") || new["armaUpdate"] == true) && !some("times") {
            return bad("The scenario rotation and Arma updates happen at a planned restart. Add a time for one, or turn them off.");
        }
        if new["armaUpdate"] == true && in_steam_library(&panel.dir) {
            return bad("This server is in your Steam library, so Steam updates it. Turn off the Arma updates here.");
        }
        let webhook = new["webhook"].as_str().unwrap_or("");
        if !webhook.is_empty() && new["webhook"] != old["webhook"] && !post(webhook, "Commander will post here when the server starts, stops or crashes.") {
            return Err((502, "Discord didn't accept that link, so nothing was saved. Check the link and your internet connection.".into()));
        }
        if let Some(on) = body["startup"].as_bool().filter(|on| self.program == "commander" && *on != startup_is_on()) {
            set_startup(on, self.port)?;
        }
        let servers = self.servers.lock().unwrap();
        *panel.auto.lock().unwrap() = new;
        if let Err(e) = self.save(&servers) {
            *panel.auto.lock().unwrap() = old;
            return Err(e);
        }
        *panel.life.lock().unwrap() = Life::default();
        Ok(json!({"ok": true}))
    }

    fn get(&self, id: &str) -> Res<Arc<Panel>> {
        self.servers.lock().unwrap().iter().find(|p| p.id() == id).cloned().ok_or((404, "That server is not in the list.".into()))
    }

    /// An admin port that no listed server uses and nothing listens on.
    fn free_rcon_port(&self) -> u64 {
        let servers = self.servers.lock().unwrap();
        let used: Vec<_> = servers.iter().filter_map(|p| p.read_config().ok()?.0["rcon"]["port"].as_u64()).collect();
        (FIRST_RCON_PORT..FIRST_RCON_PORT + 1000)
            .find(|p| !used.contains(p) && UdpSocket::bind(("127.0.0.1", *p as u16)).is_ok())
            .unwrap_or(FIRST_RCON_PORT)
    }
}

// ---------- save games ----------

/// The launch option that loads one certain save, by the id in its meta-info.json.
const LOAD_SAVE: &str = "-loadSessionSave";

/// One savepoint folder. The game keeps everything about a save in it.
pub(crate) struct Save {
    /// "scenario/playthroughNNN/savepointNNN".
    pub(crate) id: String,
    pub(crate) path: PathBuf,
    meta: Value,
    pub(crate) time: u64,
    size: u64,
}

impl Save {
    fn row(&self) -> Value {
        let mut parts = self.id.split('/').skip(1);
        let mut number = |prefix: &str| parts.next().and_then(|p| p.strip_prefix(prefix)?.parse::<u32>().ok());
        let (playthrough, number) = (number("playthrough"), number("savepoint"));
        let mission = self.meta["m_sMissionResource"].as_str().unwrap_or("");
        let scenario = if mission.is_empty() { self.id.split('/').next().unwrap_or("").into() } else { scenario_name(mission) };
        json!({"id": self.id, "scenario": scenario, "playthrough": playthrough, "number": number, "time": self.time, "size": self.size})
    }
}

/// The real folders in `dir` whose names start with `prefix`. Links are left out, so nothing outside is ever reached.
fn folders_in(dir: &Path, prefix: &str) -> Vec<(String, PathBuf)> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path())))
        .filter(|(name, _)| name.starts_with(prefix) && !name.starts_with('.'))
        .collect()
}

fn folder_size(dir: &Path) -> u64 {
    let size = |e: fs::DirEntry| match e.metadata() {
        Ok(m) if m.is_dir() => folder_size(&e.path()),
        Ok(m) if m.is_file() => m.len(),
        _ => 0,
    };
    fs::read_dir(dir).into_iter().flatten().flatten().map(size).sum()
}

/// Every save under a ".save/game" folder, or a copy of it, newest first.
fn savepoints(root: &Path) -> Vec<Save> {
    let mut out = vec![];
    for (scenario, dir) in folders_in(root, "") {
        for (playthrough, dir) in folders_in(&dir, "playthrough") {
            for (savepoint, path) in folders_in(&dir, "savepoint") {
                let file = path.join("meta-info.json");
                if !fs::symlink_metadata(&file).is_ok_and(|m| m.is_file()) {
                    continue; // not written completely
                }
                let Ok(meta) = serde_json::from_str::<Value>(read_lossy(&file).trim_start_matches('\u{feff}')) else { continue };
                let time = meta["m_iSavedAtUnix"].as_u64().unwrap_or(mtime(&file) as u64);
                out.push(Save { id: format!("{scenario}/{playthrough}/{savepoint}"), size: folder_size(&path), path, meta, time });
            }
        }
    }
    out.sort_by(|a, b| b.time.cmp(&a.time).then_with(|| b.id.cmp(&a.id)));
    out
}

pub(crate) fn copy_folder(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let (kind, target) = (entry.file_type()?, to.join(entry.file_name()));
        if kind.is_dir() {
            copy_folder(&entry.path(), &target)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), target)?;
        } else {
            return Err(std::io::Error::other("there is a link in the save folder"));
        }
    }
    Ok(())
}

/// The person's start options, with the save to load for this one start in place of their own.
fn launch_args<'a>(own: &'a str, save: Option<&'a str>) -> Vec<&'a str> {
    let mut out = vec![];
    let mut words = own.split_whitespace().peekable();
    while let Some(word) = words.next() {
        if save.is_some() && word.eq_ignore_ascii_case(LOAD_SAVE) {
            words.next_if(|w| !w.starts_with('-'));
        } else {
            out.push(word);
        }
    }
    if let Some(id) = save {
        out.extend([LOAD_SAVE, id]);
    }
    out
}

impl Panel {
    pub(crate) fn saves(&self) -> Vec<Save> {
        savepoints(&self.save_root())
    }

    fn save_root(&self) -> PathBuf {
        self.profile.join("profile").join(".save").join("game")
    }

    /// Commander's own copies, where the game never looks and never deletes.
    pub(crate) fn save_backups(&self) -> PathBuf {
        self.profile.join("commander-saves")
    }

    /// Backups by their folder name, newest first. Each holds one save.
    pub(crate) fn backed_up(&self) -> Vec<(String, f64, Save)> {
        let found = folders_in(&self.save_backups(), "").into_iter();
        let mut out: Vec<_> = found.filter_map(|(name, dir)| Some((name, mtime(&dir), savepoints(&dir).pop()?))).collect();
        out.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
        out
    }

    fn list_saves(&self) -> Res<Value> {
        let config = self.read_config()?.0;
        let now = config["game"]["scenarioId"].as_str().unwrap_or("");
        let row = |s: &Save| {
            let mut row = s.row();
            row["current"] = json!(s.meta["m_sMissionResource"].as_str().is_some_and(|m| m.eq_ignore_ascii_case(now)));
            row
        };
        let saves: Vec<_> = savepoints(&self.save_root()).iter().map(row).collect();
        let backups: Vec<_> = self
            .backed_up()
            .into_iter()
            .map(|(name, made, save)| {
                let mut out = row(&save);
                (out["auto"], out["save"], out["id"], out["made"]) = (json!(name.starts_with(care::AUTOMATIC)), out["id"].take(), json!(name), json!(made));
                out
            })
            .collect();
        Ok(json!({"saves": saves, "backups": backups}))
    }

    /// Save games are big, and only the owner can delete backups.
    pub fn helper_may_back_up(&self) -> Res<()> {
        // The automatic ones have their own limit.
        if self.backed_up().iter().filter(|b| !b.0.starts_with(care::AUTOMATIC)).count() >= SAVE_BACKUPS_MOST {
            return Err((409, format!("There are {SAVE_BACKUPS_MOST} backups already. Ask the owner to delete old ones first.")));
        }
        Ok(())
    }

    /// Copy a save into a new backup and give the backup's name. It only gets that name when it is complete.
    /// `kind` goes in front of the name.
    pub(crate) fn back_up(&self, save: &Save, kind: &str) -> Res<String> {
        let all = self.save_backups();
        let stem = format!("{kind}{}", stamp(epoch(SystemTime::now()) as u64));
        let mut name = stem.clone();
        let mut n = 2;
        while all.join(&name).exists() {
            name = format!("{stem}-{n}");
            n += 1;
        }
        let half = all.join(format!(".{name}"));
        let _ = fs::remove_dir_all(&half);
        let target = half.join(&save.id);
        let copied = fs::create_dir_all(target.parent().expect("a save id has folders"))
            .and_then(|_| copy_folder(&save.path, &target))
            .and_then(|_| fs::rename(&half, all.join(&name)));
        if let Err(e) = copied {
            let _ = fs::remove_dir_all(&half);
            return Err(fail("Can't back up the save, so nothing was changed")(e));
        }
        Ok(name)
    }

    /// Put a backup back where it came from. Gives the name of the backup of what was there.
    fn restore_save(&self, backup: &Save) -> Res<Option<String>> {
        let root = self.save_root();
        let mut target = root.clone();
        for part in backup.id.split('/') {
            target.push(part);
            if fs::symlink_metadata(&target).is_ok_and(|m| !m.is_dir()) {
                return bad("The save folder has a link or a file where a folder belongs.");
            }
        }
        let replaced = match savepoints(&root).into_iter().find(|s| s.id == backup.id) {
            Some(there) => Some(self.back_up(&there, "")?),
            // A folder without a readable meta-info.json is not a save we can back up.
            None if target.exists() => return bad(format!("{} is damaged or still being written. Move it away first.", backup.id)),
            None => None,
        };
        let parent = target.parent().expect("a save id has folders");
        let (new, old) = (parent.join(".commander-new"), parent.join(".commander-old"));
        let swap = || {
            fs::create_dir_all(parent)?;
            for left in [&new, &old] {
                if left.exists() {
                    fs::remove_dir_all(left)?;
                }
            }
            copy_folder(&backup.path, &new)?;
            if target.exists() {
                fs::rename(&target, &old)?;
            }
            fs::rename(&new, &target).inspect_err(|_| drop(fs::rename(&old, &target)))
        };
        let done = swap();
        let _ = fs::remove_dir_all(&new);
        done.map_err(fail("Can't restore the save"))?;
        let _ = fs::remove_dir_all(&old);
        Ok(replaced)
    }

    /// Whether any server writes into our profile folder, also one with another config or one that is not listed.
    fn profile_in_use(&self) -> bool {
        let Ok(profile) = fs::canonicalize(&self.profile) else { return false };
        let all = processes();
        all.processes().values().any(|p| {
            let args = p.cmd();
            let name = args.first().and_then(|a| Path::new(a).file_name());
            let used = args.iter().position(|a| a.eq_ignore_ascii_case("-profile")).and_then(|i| args.get(i + 1));
            name.is_some_and(|n| n.to_string_lossy().starts_with(SERVER))
                && care::may_be_server(&all, p, &[&self.config, &server_program(&self.dir)])
                && used.is_some_and(|u| fs::canonicalize(p.cwd().unwrap_or(&self.dir).join(u)).is_ok_and(|u| u == profile))
        })
    }

    fn change_saves(&self, body: &Value) -> Res<Value> {
        let _guard = self.lock.lock().unwrap();
        let action = body["action"].as_str().unwrap_or("");
        // Only ids we listed ourselves are used, so a path can't escape the folder.
        let id = body["id"].as_str().unwrap_or("");
        let save = || savepoints(&self.save_root()).into_iter().find(|s| s.id == id).ok_or((400, "No such save.".to_string()));
        let backup = || self.backed_up().into_iter().find(|b| b.0 == id).ok_or((400, "No such backup.".to_string()));
        match action {
            "backup" => Ok(json!({"backup": self.back_up(&save()?, "")?})),
            "restore" => {
                let (_, _, save) = backup()?;
                if self.find().is_some() || self.profile_in_use() {
                    return Err((409, "Stop the server first.".into()));
                }
                Ok(json!({"ok": true, "replaced": self.restore_save(&save)?}))
            }
            "delete" => {
                let (name, ..) = backup()?;
                fs::remove_dir_all(self.save_backups().join(name)).map_err(fail("Can't delete the backup"))?;
                Ok(json!({"ok": true}))
            }
            "start" => {
                let save = save()?;
                let uid = save.meta["m_Id"].as_str().unwrap_or("");
                if uid.len() != 36 || !uid.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
                    return bad("That save has no ID, so the server can't be told to load it.");
                }
                let config = self.read_config()?.0;
                let mission = save.meta["m_sMissionResource"].as_str().unwrap_or("");
                if !config["game"]["scenarioId"].as_str().is_some_and(|s| s.eq_ignore_ascii_case(mission)) {
                    return bad(format!("That save is from {}. Pick that scenario in Settings first.", scenario_name(mission)));
                }
                self.life.lock().unwrap().crashes.clear();
                self.spawn(Some(uid))
            }
            _ => bad("Unknown action."),
        }
    }
}

// ---------- install and update Arma servers ----------

/// What a line of SteamCMD's output means for the person waiting: a text, and how far it is.
fn steam_progress(line: &str) -> Option<(String, Option<f64>)> {
    if let Some((_, rest)) = line.split_once("Update state (") {
        let (what, rest) = rest.split_once(") ")?.1.split_once(", progress: ")?;
        let (percent, bytes) = rest.split_once(" (")?;
        let (done, all) = bytes.trim_end_matches(')').split_once(" / ")?;
        let gb = |b: &str| b.trim().parse::<f64>().ok().map(|b| b / 1e9);
        let mut text = what.get(..1)?.to_uppercase() + what.get(1..)?;
        if let (Some(done), Some(all)) = (gb(done), gb(all).filter(|a| *a > 0.0)) {
            text += &format!(", {done:.1} of {all:.1} GB");
        }
        return Some((text, percent.parse().ok()));
    }
    let prepares = line.contains("Downloading update") || line.contains("Extracting") || line.contains("Loading Steam API");
    prepares.then(|| ("Getting Steam's server tool ready".into(), None))
}

/// Whether any Arma server runs from this folder, listed in Commander or not.
fn runs_from(dir: &Path) -> bool {
    let Ok(dir) = fs::canonicalize(dir) else { return false };
    let all = processes();
    all.processes().values().any(|p| {
        let Some(program) = p.cmd().first().map(Path::new) else { return false };
        let program = p.cwd().unwrap_or(&dir).join(program);
        program.file_name().is_some_and(|n| n.to_string_lossy().starts_with(SERVER))
            && care::may_be_server(&all, p, &[&server_program(&dir)])
            && fs::canonicalize(&program).is_ok_and(|p| p.parent() == Some(&dir))
    })
}

impl App {
    fn job(&self) -> Value {
        let j = self.job.lock().unwrap();
        // The first one that has no server yet.
        let names = std::iter::once("arma-reforger-server".to_string()).chain((2..100).map(|n| format!("arma-reforger-server-{n}")));
        let folder = names.map(|n| home().join(n)).find(|f| !f.join("config.json").exists());
        json!({"running": j.running, "text": j.text, "percent": j.percent, "error": j.error, "server": j.server, "folder": folder})
    }

    fn no_job(&self) -> Res<()> {
        match self.job.lock().unwrap().running {
            true => Err((409, "An Arma server is being installed or updated. Wait for it, or cancel it first.".into())),
            false => Ok(()),
        }
    }

    /// Install a server into an empty folder, give it a config and add it to the list.
    /// With "from", it gets the config and saves that another computer sent; see moving.rs.
    fn install_server(self: &Arc<Self>, body: &Value) -> Res<Value> {
        self.readable()?;
        let Some(dir) = typed_path(&body["dir"]) else { return bad("The server folder must be a full path.") };
        let moved = body["from"].as_str().map(String::from);
        let name = match &moved {
            Some(token) => self.moved_name(token)?,
            None => text(body, "name").trim().to_string(),
        };
        if moved.is_none() && name.is_empty() || name.chars().count() > 100 || name.contains(char::is_control) {
            return bad("The server name must have 1 to 100 letters.");
        }
        if dir.join("config.json").exists() {
            return bad("There is already a server in that folder. Use \"Add a server\" for it.");
        }
        // A cancelled installation leaves its "steamapps" folder, and can go on from there.
        if fs::read_dir(&dir).is_ok_and(|mut files| files.next().is_some()) && !dir.join("steamapps").is_dir() {
            return bad("There are other files in that folder. Pick an empty or new one.");
        }
        if in_steam_library(&dir) {
            return bad("Pick a folder outside your Steam library.");
        }
        self.no_job()?;
        self.clear_moves(moved.as_deref().unwrap_or(""));
        fs::create_dir_all(&dir).map_err(fail("Can't make that folder"))?;
        let folder = dir.clone();
        self.start_job(dir, move |app| {
            let used: Vec<_> = app.servers.lock().unwrap().iter().filter_map(|p| p.read_config().ok()).map(|(c, _)| c["bindPort"].as_u64().unwrap_or(2001)).collect();
            let port = (2001..3000).find(|p| !used.contains(p)).unwrap_or(2001);
            let config = json!({"bindAddress": "", "bindPort": port, "publicAddress": "", "publicPort": port,
                "game": {"name": name, "password": "", "scenarioId": NO_MODS_SCENARIO, "maxPlayers": 32, "visible": true,
                    "gameProperties": {"battlEye": true}, "mods": []}});
            let path = folder.join("config.json");
            if let Some(token) = moved.filter(|_| !path.exists()) {
                app.unpack(&token, &folder, port, app.free_rcon_port())?;
            } else if !path.exists() {
                write_atomic(&path, &to_text(&config)).map_err(fail("Can't write the server config"))?;
            }
            Ok(app.put(&json!({"dir": folder}))?["id"].as_str().unwrap_or("").to_string())
        })
    }

    fn update_server(self: &Arc<Self>, panel: &Panel) -> Res<Value> {
        if in_steam_library(&panel.dir) {
            return bad("This server is in your Steam library, so Steam updates it. Look for Arma Reforger Server there.");
        }
        let id = panel.id();
        self.start_job(panel.dir.clone(), move |_| Ok(id))
    }

    /// The same for the automation, which goes on when it is done. Gives what Steam said.
    fn update_and_wait(self: &Arc<Self>, panel: &Panel) -> Res<String> {
        self.update_server(panel)?;
        loop {
            thread::sleep(Duration::from_millis(500));
            let job = self.job.lock().unwrap();
            if !job.running {
                return if job.error.is_empty() { Ok(job.text.clone()) } else { Err((502, job.error.clone())) };
            }
        }
    }

    /// Let Steam bring the folder up to date in the background, then call `done`, which gives the server's id.
    fn start_job(self: &Arc<Self>, dir: PathBuf, done: impl FnOnce(&App) -> Res<String> + Send + 'static) -> Res<Value> {
        self.no_job()?;
        let mut busy = BUSY_FOLDER.lock().unwrap();
        if busy.is_some() {
            return Err((409, "Another installation is still running.".into()));
        }
        if runs_from(&dir) {
            return Err((409, "Stop the server first.".into()));
        }
        *busy = Some(dir.clone());
        *self.job.lock().unwrap() = Job { running: true, text: "Getting Steam's server tool ready".into(), ..Job::default() };
        let app = self.clone();
        thread::spawn(move || {
            let result = app.steam(&dir);
            *BUSY_FOLDER.lock().unwrap() = None;
            let result = result.and_then(|text| Ok((text, done(&app)?)));
            let mut job = app.job.lock().unwrap();
            (job.running, job.pid, job.percent) = (false, None, None);
            match result {
                Ok((text, server)) => (job.text, job.server) = (text, server),
                Err(_) if job.cancelled => job.text = "Cancelled. What was downloaded is kept, so it can go on later.".into(),
                Err((_, e)) => (job.text, job.error) = (String::new(), e),
            }
        });
        Ok(json!({"ok": true}))
    }

    fn cancel_job(&self) -> Res<Value> {
        let mut job = self.job.lock().unwrap();
        if !job.running {
            return bad("Nothing is being installed.");
        }
        job.cancelled = true;
        if let Some(pid) = job.pid {
            stop_tree(pid);
        }
        Ok(json!({"ok": true}))
    }

    /// Install or update the Arma server in `dir` with SteamCMD. Commander keeps its own copy, apart from the person's Steam.
    fn steam(&self, dir: &Path) -> Res<String> {
        let folder = self.file.with_file_name("steamcmd");
        let program = folder.join(if cfg!(windows) { "steamcmd.exe" } else { "steamcmd.sh" });
        if !program.is_file() {
            let archive = if cfg!(windows) { "steamcmd.zip" } else { "steamcmd_linux.tar.gz" };
            fs::create_dir_all(&folder).map_err(fail("Can't make a folder for Steam's server tool"))?;
            let file = folder.join(archive);
            let to = file.to_string_lossy();
            let _ = fs::remove_file(&file);
            curl(&["-f", "--max-time", "120", "-o", &to], &[format!("{STEAM}/client/installer/{archive}")]);
            // Windows has its own tar, which can also open zip files. Another one may come first in the path.
            let tar = env::var_os("SystemRoot").map_or("tar".into(), |w| PathBuf::from(w).join("System32").join("tar.exe"));
            let unpacked = file.is_file() && tool(tar).arg("-xf").arg(&file).arg("-C").arg(&folder).output().is_ok_and(|o| o.status.success());
            let _ = fs::remove_file(&file);
            if !unpacked || !program.is_file() {
                let _ = fs::remove_file(&program);
                return Err((502, "Couldn't get Steam's server tool. Check your internet connection and try again.".into()));
            }
        }
        // The first run updates the tool itself, and can end there.
        for first in [true, false] {
            let mut c = tool(&program);
            #[cfg(unix)]
            {
                std::os::unix::process::CommandExt::process_group(&mut c, 0); // so that cancelling ends all of it
                c.env("HOME", &folder);
            }
            c.args(["+@ShutdownOnFailedCommand", "1", "+@NoPromptForPassword", "1", "+force_install_dir"]).arg(dir);
            c.args(["+login", "anonymous", "+app_update", SERVER_APP, "+quit"]);
            c.current_dir(&folder).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
            let mut child = {
                let mut job = self.job.lock().unwrap();
                if job.cancelled {
                    return bad("Cancelled.");
                }
                let child = c.spawn().map_err(fail("Can't start Steam's server tool"))?;
                job.pid = Some(child.id());
                child
            };
            let (mut worked, mut said) = (false, String::new());
            let output = child.stdout.take().expect("stdout is piped");
            for line in std::io::BufReader::new(output).split(b'\n').map_while(Result::ok) {
                let line = String::from_utf8_lossy(&line);
                let line = line.rsplit('\r').find(|l| !l.trim().is_empty()).unwrap_or("").replace("\x1b[0m", ""); // it resets the text colour a lot
                let line = line.trim();
                if let Some((text, percent)) = steam_progress(line) {
                    worked |= percent.is_some();
                    let mut job = self.job.lock().unwrap();
                    (job.text, job.percent) = (text, percent);
                }
                if line.starts_with("Success!") && line.contains(SERVER_APP) || line.to_lowercase().contains("error!") {
                    said = line.to_string();
                }
            }
            let _ = child.wait();
            self.job.lock().unwrap().pid = None;
            if said.starts_with("Success!") {
                if !server_program(dir).is_file() {
                    return Err((500, format!("Steam says it is done, but there is no {SERVER} in the folder.")));
                }
                return Ok(if said.contains("already up to date") { "The server is already up to date." } else { "The server is up to date now." }.into());
            }
            if said.is_empty() && !worked && first {
                continue;
            }
            let why = match said.as_str() {
                e if e.contains("0x202") => "There is not enough space on the disk. It needs about 12 GB.".into(),
                "" if worked => "Steam's server tool stopped before it was done. Try again, it goes on where it was.".into(),
                "" if cfg!(windows) => "Steam's server tool didn't work. Try again later.".into(),
                "" => "Steam's server tool couldn't start. It needs 32-bit libraries: lib32gcc-s1 on Debian and Ubuntu, lib32-gcc-libs on Arch.".into(),
                e => format!("Steam says: {e}"),
            };
            return Err((502, why));
        }
        unreachable!("the second try always returns")
    }
}

/// Steam takes care of servers in its own library.
fn in_steam_library(dir: &Path) -> bool {
    dir.parent().is_some_and(|p| p.ends_with("steamapps/common"))
}

/// End a program that we started, and everything it started.
fn stop_tree(pid: u32) {
    let _ = if cfg!(windows) {
        tool("taskkill").args(["/T", "/F", "/PID", &pid.to_string()]).output()
    } else {
        tool("kill").args(["-TERM", "--", &format!("-{pid}")]).output()
    };
}

// ---------- start with the computer ----------

#[cfg(not(windows))]
fn startup_file() -> PathBuf {
    env::var_os("XDG_CONFIG_HOME").map_or_else(|| home().join(".config"), PathBuf::from).join("autostart/commander.desktop")
}

#[cfg(not(windows))]
fn startup_is_on() -> bool {
    startup_file().exists()
}

#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

#[cfg(windows)]
fn startup_is_on() -> bool {
    tool("reg").args(["query", RUN_KEY, "/v", "Commander"]).output().is_ok_and(|o| o.status.success())
}

/// Start Commander in the background when this user logs in.
fn set_startup(on: bool, port: u16) -> Res<()> {
    let program = env::current_exe().map_err(fail("Can't find Commander's own file"))?;
    let path = program.to_string_lossy();
    if on && (!program.is_file() || path.contains(['"', '`', '$', '\n', '%']) || (cfg!(not(windows)) && path.contains('\\'))) {
        return Err((500, "Commander can't start with the computer from the folder it is in. If you just reinstalled it, open it again first.".into()));
    }
    let command = format!("\"{path}\" --background --port {port}");
    #[cfg(windows)]
    {
        let mut c = tool("reg");
        match on {
            true => c.args(["add", RUN_KEY, "/v", "Commander", "/t", "REG_SZ", "/f", "/d"]).arg(&command),
            false => c.args(["delete", RUN_KEY, "/v", "Commander", "/f"]),
        };
        match c.output().is_ok_and(|o| o.status.success()) {
            true => Ok(()),
            false => Err((500, "Windows didn't let Commander change what starts with the computer.".into())),
        }
    }
    #[cfg(not(windows))]
    {
        let file = startup_file();
        let text = format!("[Desktop Entry]\nType=Application\nName=Commander\nExec={command}\nTerminal=false\n");
        let done = if on { fs::create_dir_all(file.with_file_name("")).and_then(|_| fs::write(&file, text)) } else { fs::remove_file(&file) };
        done.map_err(fail("Can't change what starts with the computer"))
    }
}

// ---------- panel updates ----------

struct Update {
    version: String,
    notes: String,
    /// The signature is next to it, with ".sig" at the end.
    url: String,
    sha256: String,
}

/// Whether `signature` was made with our key for exactly this file of this version, so an old one can't be sent out as new.
fn is_signed(key: &str, file: &str, version: &str, sha256: &str, signature: &str) -> bool {
    use aws_lc_rs::signature::{ED25519, UnparsedPublicKey};
    use base64::{Engine, engine::general_purpose::STANDARD};
    let (Ok(key), Ok(signature)) = (STANDARD.decode(key), STANDARD.decode(signature.trim())) else { return false };
    let signed = format!("commander update\n{file}\n{version}\n{sha256}\n");
    UnparsedPublicKey::new(&ED25519, key).verify(signed.as_bytes(), &signature).is_ok()
}

fn version_key(v: &str) -> Option<[u32; 3]> {
    let parts: Vec<u32> = v.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    parts.try_into().ok()
}

fn release_file(program: &str) -> String {
    format!("{program}-{}-{}{}", env::consts::OS, env::consts::ARCH, env::consts::EXE_SUFFIX)
}

/// Put the new program in place of the running one.
fn swap(new: &Path, program: &Path, old: &Path) -> std::io::Result<()> {
    if cfg!(unix) {
        return fs::rename(new, program);
    }
    // Windows doesn't let us replace a running program, but it can be moved aside.
    let _ = fs::remove_file(old);
    fs::rename(program, old)?;
    fs::rename(new, program).inspect_err(|_| {
        let _ = fs::rename(old, program);
    })
}

/// Where an update on Windows puts the old program. `name` is "commander" or "commander-server".
pub fn old_program(program: &Path, name: &str) -> PathBuf {
    program.with_file_name(format!("{name}-old{}", env::consts::EXE_SUFFIX))
}

/// Start `program` in place of this process. Only returns if that fails.
fn become_program(program: &Path, args: Vec<String>) -> std::io::Error {
    let mut c = Command::new(program);
    c.args(args);
    #[cfg(unix)]
    return std::os::unix::process::CommandExt::exec(&mut c);
    #[cfg(windows)]
    match c.arg("--restarted").spawn() {
        Ok(_) => std::process::exit(0),
        Err(e) => e,
    }
}

/// The newest release that is newer than `current` and has a program we can verify.
fn newest_release(releases: &Value, current: &str, program: &str) -> Option<Update> {
    let file = release_file(program);
    let from = format!("{GITHUB}/{REPO}/releases/download/");
    releases
        .as_array()?
        .iter()
        .filter(|r| r["draft"] == false && r["prerelease"] == false)
        .filter_map(|r| {
            let version = r["tag_name"].as_str()?.trim_start_matches('v');
            let asset = r["assets"].as_array()?.iter().find(|a| a["name"] == file.as_str())?;
            let _signed = r["assets"].as_array()?.iter().find(|a| a["name"] == format!("{file}.sig"))?;
            let url = asset["browser_download_url"].as_str().filter(|u| u.starts_with(&from))?;
            let sha256 = asset["digest"].as_str()?.strip_prefix("sha256:")?;
            (sha256.len() == 64 && version_key(version)? > version_key(current)?).then(|| Update {
                version: version.into(),
                notes: r["body"].as_str().unwrap_or("").into(),
                url: url.into(),
                sha256: sha256.to_lowercase(),
            })
        })
        .max_by_key(|u| version_key(&u.version))
}

fn find_update(program: &str) -> Option<Update> {
    let url = format!("{GITHUB_API}/repos/{REPO}/releases?per_page=10");
    let out = curl(&["-f", "--max-time", "10", "-A", "commander"], &[url])?;
    newest_release(&serde_json::from_slice(&out).ok()?, VERSION, program)
}

impl App {
    /// Looks at most once an hour, because GitHub limits anonymous requests.
    fn update_info(&self) -> Res<Value> {
        let mut seen = self.update.lock().unwrap();
        if seen.as_ref().is_none_or(|(when, _)| when.elapsed() > Duration::from_secs(3600)) {
            let found = find_update(self.program).map(|u| json!({"version": u.version, "notes": u.notes}));
            *seen = Some((Instant::now(), json!(found)));
        }
        Ok(json!({"current": VERSION, "update": seen.as_ref().map(|s| &s.1)}))
    }

    /// Download, verify and swap in the new program, then restart into it.
    fn install_update(self: &Arc<Self>) -> Res<Value> {
        self.no_job()?;
        let _one = self.update.lock().unwrap();
        let Some(u) = find_update(self.program) else { return Err((502, "Couldn't find the update on GitHub. Try again later.".into())) };
        let program = env::current_exe().map_err(fail("Can't find Commander's own file"))?;
        let new = program.with_file_name(format!("{}-new{}", self.program, env::consts::EXE_SUFFIX));
        let result = Self::download(&u, &release_file(self.program), &new).and_then(|_| swap(&new, &program, &old_program(&program, self.program)).map_err(fail("Can't replace Commander")));
        if let Err(e) = result {
            let _ = fs::remove_file(&new);
            return Err(e);
        }
        let app = self.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(500)); // let the page get its answer
            // Wait for config saves and server restarts to finish. Arma servers are separate programs and keep running.
            let servers = app.servers.lock().unwrap();
            let _busy: Vec<_> = servers.iter().map(|p| p.lock.lock()).collect();
            if let Some(desktop) = DESKTOP.get() {
                (desktop.remove)();
            }
            let error = become_program(&program, env::args().skip(1).filter(|a| a != "--open" && a != "--restarted").collect());
            eprintln!("Can't restart Commander: {error}");
            std::process::exit(1);
        });
        Ok(json!({"version": u.version}))
    }

    /// End Commander once config saves and server restarts are done. Arma servers keep running.
    fn quit(self: &Arc<Self>) -> Res<Value> {
        self.no_job()?;
        let app = self.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(300)); // let the page get its answer
            let servers = app.servers.lock().unwrap();
            let _busy: Vec<_> = servers.iter().map(|p| p.lock.lock()).collect();
            if let Some(desktop) = DESKTOP.get() {
                (desktop.remove)();
            }
            std::process::exit(0);
        });
        Ok(json!({"ok": true}))
    }

    fn download(u: &Update, file: &str, to: &Path) -> Res<()> {
        let failed = |why: &str| Err((502, format!("The update was not installed: {why}")));
        // Creating the file first shows whether the folder is writable.
        fs::File::create(to).map_err(fail("Can't write next to Commander's own file"))?;
        let target = to.to_string_lossy();
        if curl(&["-f", "--max-time", "300", "-o", &target], std::slice::from_ref(&u.url)).is_none() {
            return failed("the download failed. Try again later.");
        }
        let sum = Sha256::digest(fs::read(to).map_err(fail("Can't read the update"))?);
        if sum.iter().map(|b| format!("{b:02x}")).collect::<String>() != u.sha256 {
            return failed("the download is damaged.");
        }
        let signature = curl(&["-f", "--max-time", "30"], &[format!("{}.sig", u.url)]).unwrap_or_default();
        if !is_signed(SIGNED_BY, file, &u.version, &u.sha256, &String::from_utf8_lossy(&signature)) {
            return failed("it isn't signed by Commander's maker, so it may be a fake. Your Commander stays as it is.");
        }
        #[cfg(unix)]
        fs::set_permissions(to, std::os::unix::fs::PermissionsExt::from_mode(0o755)).map_err(fail("Can't make the update runnable"))?;
        // Try it before replacing a panel that works.
        match tool(to).arg("--version").output() {
            Ok(o) if String::from_utf8_lossy(&o.stdout).trim() == u.version => Ok(()),
            _ => failed("the new version doesn't run on this system."),
        }
    }
}

// ---------- requests ----------

/// Everything the window can ask for: `url` like "state?server=ID", with a body to change something.
/// A server on another computer has an id like "COMPUTER@ID". Requests about a whole computer name it with "machine=COMPUTER".
pub fn call(app: &Arc<App>, url: &str, body: Option<&Value>) -> Res<Value> {
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    let param = |name: &str| query.split('&').filter_map(|p| p.split_once('=')).find(|p| p.0 == name).map_or("", |p| p.1);
    let id = param("server");
    let (machine, there) = if access::about_a_server(path) { id.split_once('@').unwrap_or(("", id)) } else { (param("machine"), "") };
    if path == "move" {
        let to = body.map_or("", |b| text(b, "machine"));
        return app.move_to(app.get(id)?, app.machine(to)?);
    }
    if !machine.is_empty() {
        let mut request = json!({"path": path, "server": there, "run": param("run"), "from": param("from")});
        if let Some(body) = body {
            request["body"] = body.clone();
        }
        let machine = app.machine(machine)?;
        let answer = machine.ask(&request)?;
        if body.is_some() {
            machine.refresh(); // it may have changed the list
        }
        return Ok(answer);
    }
    let panel = || if id == LAN { Err((403, "That only works on dedicated servers, not on a LAN game.".into())) } else { app.get(id) };
    // The few things that also work on a LAN game.
    let any = || match id {
        LAN => app.lan.lock().unwrap().clone().ok_or((404, "No LAN game is being hosted.".into())),
        _ => app.get(id),
    };
    let Some(body) = body else {
        return match path {
            "servers" => app.list(),
            "update" => app.update_info(),
            "job" => Ok(app.job()),
            "history" => any()?.history(),
            "search" => search(param("q"), param("page")),
            "lan" => app.lan_options(),
            "machines" => app.list_machines(),
            "helpers" => app.call_helpers(None),
            "state" => any()?.state(),
            "mods" => panel()?.list_mods(),
            "backups" => panel()?.list_backups(),
            "saves" => panel()?.list_saves(),
            "log" => any()?.log(param("run")),
            "stats" => any()?.stats(param("run")),
            "lines" => any()?.lines(param("run"), param("from")),
            "settings" => panel()?.settings(),
            "scenarios" => panel()?.scenarios(),
            "presets" => panel()?.list_presets(),
            "auto" => Ok(app.automation(&*panel()?)),
            "join" => panel()?.join_check(),
            _ => Err((404, "Not found".into())),
        };
    };
    match path {
        "servers" => app.put(body),
        "update" => app.install_update(),
        "quit" => app.quit(),
        "machines" => app.change_machines(body),
        "helpers" => app.call_helpers(Some(body)),
        "move/file" => app.take_piece(body),
        "job/install" => app.install_server(body),
        "job/update" => app.update_server(&*panel()?),
        "job/cancel" => app.cancel_job(),
        "auto" => app.set_automation(&*panel()?, body),
        "settings" => panel()?.change_settings(body),
        "presets" => panel()?.change_presets(body),
        "mods/add" => panel()?.add_mod(body),
        "mods/import" => panel()?.import_mods(body),
        "servers/forget" => app.forget(body),
        "mods" => panel()?.change_mods(body),
        "updates" => panel()?.updates(),
        "restore" => panel()?.restore(body),
        "saves" => panel()?.change_saves(body),
        "admin/enable" => panel()?.enable_admin(app.free_rcon_port()),
        "admin" => any()?.admin(body),
        "start" => panel()?.start(),
        "stop" => panel()?.stop(false),
        "kill" => panel()?.stop(true),
        "restart" => panel()?.restart(),
        _ => Err((404, "Not found".into())),
    }
}

// ---------- starting ----------

/// The folder where a program keeps its settings.
pub fn settings_folder(program: &str) -> PathBuf {
    env::var_os(if cfg!(windows) { "APPDATA" } else { "XDG_CONFIG_HOME" }).map_or_else(|| home().join(".config"), PathBuf::from).join(program)
}

/// Where people usually have an Arma server.
pub fn usual_places() -> Vec<PathBuf> {
    let mut places = vec![home().join("reforger-server"), home().join("arma-reforger-server")];
    let steam = "steamapps/common/Arma Reforger Server";
    match env::var_os("ProgramFiles(x86)") {
        Some(programs) => places.push(Path::new(&programs).join("Steam").join(steam)),
        None => places.push(home().join(".local/share/Steam").join(steam)),
    }
    places
}

/// What both programs do first. Says whether this start was only for one small thing, which is done then.
pub fn small_start(args: &[String]) -> bool {
    if args.iter().any(|a| a == "--version") {
        println!("{VERSION}");
        return true;
    }
    #[cfg(windows)]
    if let [flag, pid] = args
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
    false
}

/// "--port 9000". None if there is none, an error if it isn't a number.
pub fn port_option(args: &[String]) -> Result<Option<u16>, ()> {
    match args.iter().position(|a| a == "--port") {
        None => Ok(None),
        Some(i) => args.get(i + 1).and_then(|p| p.parse().ok()).map(Some).ok_or(()),
    }
}

/// Let the automation look at every server every few seconds.
pub fn watch_all(app: &Arc<App>) {
    // A thread per look, so a slow restart or Discord doesn't hold up the other servers. `watch` never overlaps itself.
    let watched = app.clone();
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_secs(5));
            let (servers, now) = (watched.servers.lock().unwrap().clone(), minute_of_day());
            for p in servers {
                let app = watched.clone();
                thread::spawn(move || p.watch(&app, now));
            }
        }
    });
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn panel(name: &str) -> Panel {
        let dir = env::temp_dir().join(format!("commander-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let m = |id: &str| json!({"modId": id, "name": format!("Mod {id}"), "version": "1.0"});
        let config = json!({"bindPort": 2001, "game": {"password": "pw", "mods": [m("A"), m("B"), m("C"), m("D")]}});
        fs::write(dir.join("config.json"), to_text(&config)).unwrap();
        fs::write(server_program(&dir), "").unwrap();
        Panel::new(&json!({"dir": dir})).unwrap()
    }

    fn change(p: &Panel, changes: Value) -> Res<Value> {
        let rev = p.read_config().unwrap().1;
        p.change_mods(&json!({"rev": rev, "changes": changes}))
    }

    fn order(p: &Panel) -> String {
        mods(&p.read_config().unwrap().0).iter().map(mod_id).collect()
    }

    #[test]
    fn huge_mod_lists_are_refused_and_little_is_kept() {
        let list = |from: usize, n: usize| json!((from..from + n).map(|i| json!({"modId": format!("{i:016X}")})).collect::<Vec<_>>());
        assert!(shared_mods(&list(0, MODS_MOST + 1).to_string()).is_err());
        assert_eq!(shared_mods(&list(0, MODS_MOST).to_string()).unwrap().len(), MODS_MOST);
        let dir = std::env::temp_dir().join(format!("commander-huge-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let config = |n: usize| json!({"game": {"mods": list(n * MODS_MOST, MODS_MOST)}});
        let p = Panel::new(&json!({"dir": dir})).unwrap();
        for n in 0..4 {
            fs::write(dir.join("config.json"), config(n).to_string()).unwrap();
            p.save_config(&config(n), &config(n + 1)).unwrap();
        }
        let off = p.off_mods().unwrap();
        assert_eq!((off.len(), off[0]["next"].as_array().unwrap().len()), (OFF_MOST, 20));
        assert!(fs::metadata(p.off_path()).unwrap().len() < 2_000_000);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn mods_come_back_in_place_and_undo_works() {
        let p = panel("mods");
        let original = fs::read_to_string(&p.config).unwrap();
        change(&p, json!([{"modId": "B", "on": false}])).unwrap();
        change(&p, json!([{"modId": "C", "on": false}])).unwrap();
        assert_eq!(order(&p), "AD");
        assert_eq!(p.list_mods().unwrap()["mods"].as_array().unwrap().len(), 4);
        change(&p, json!([{"modId": "B", "on": true, "version": "1.0"}])).unwrap();
        change(&p, json!([{"modId": "C", "on": true, "version": "1.0"}])).unwrap();
        assert_eq!(fs::read_to_string(&p.config).unwrap(), original);

        change(&p, json!([{"modId": "A", "on": true, "version": ""}])).unwrap();
        assert!(mods(&p.read_config().unwrap().0)[0].get("version").is_none());
        let newest = p.backup_files()[0].0.clone();
        p.restore(&json!({"rev": p.read_config().unwrap().1, "name": newest})).unwrap();
        assert_eq!(fs::read_to_string(&p.config).unwrap(), original);
        assert_eq!(p.backup_files().len(), 6);
        fs::remove_dir_all(&p.dir).unwrap();
    }

    /// Lines from the real server (1.9).
    #[test]
    fn follows_a_start() {
        let mut log = "11:53:34.366 ENGINE       : Game successfully created.\n".to_string();
        assert_eq!(starting(&log).unwrap(), json!({"stage": "engine"}));
        log += "11:53:35.952 BACKEND      : Addon Download started 629B2BA37EFFD577 - WCS_Armaments\n\
                11:54:05.424 BACKEND      : Addon Download started 6AB6AD2668C51E10 - Syria - Murek\n\
                11:54:05.424 BACKEND      : Updating 6AB6AD2668C51E10 from 1.0.11 to 1.0.14\n";
        assert_eq!(starting(&log).unwrap(), json!({"stage": "mods", "mod": "Syria - Murek", "count": 2, "to": "1.0.14"}));
        log += "11:54:45.096 BACKEND      : Download\n\
                11:54:45.096  BACKEND      : Downloading 1 addons:\n\
                11:54:45.096  BACKEND      : Syria - Murek: [===============>____] 72% 49/69 MB\n\
                11:54:45.096  BACKEND      : Download speed 4974.23 KB/s\n";
        let now = starting(&log).unwrap();
        assert_eq!((&now["mod"], &now["percent"], &now["mb"], &now["ofMb"], &now["speed"]), (&json!("Syria - Murek"), &json!(72), &json!(49), &json!(69), &json!(4974.23)));
        log += "11:55:37.431 BACKEND      : Required addons are ready to use.\n";
        assert_eq!(starting(&log).unwrap(), json!({"stage": "scenario"}));
        assert!(starting(&format!("{log}11:55:49.573 DEFAULT      : Entered online game state.\n")).is_none());
        assert!(starting(&format!("{log}11:55:49.573 DEFAULT      : FPS: 60.0, frame time (avg: 16.7 ms), Mem: 2048 kB, Player: 0, AI: 0\n")).is_none());
    }

    #[test]
    fn deleted_mods_leave_both_lists() {
        let p = panel("delete");
        let original = fs::read_to_string(&p.config).unwrap();
        change(&p, json!([{"modId": "B", "on": false, "delete": true}, {"modId": "C", "on": false}])).unwrap();
        let listed = || p.list_mods().unwrap()["mods"].as_array().unwrap().iter().map(|m| mod_id(m).to_string()).collect::<String>();
        assert_eq!((order(&p).as_str(), listed().as_str()), ("AD", "ADC"));
        let backups = p.backup_files().len();
        change(&p, json!([{"modId": "C", "on": false, "delete": true}])).unwrap(); // it was off already
        assert_eq!((order(&p).as_str(), listed().as_str(), p.backup_files().len()), ("AD", "AD", backups));
        let oldest = p.backup_files().last().unwrap().0.clone();
        p.restore(&json!({"rev": p.read_config().unwrap().1, "name": oldest})).unwrap();
        assert_eq!(fs::read_to_string(&p.config).unwrap(), original);
        fs::remove_dir_all(&p.dir).unwrap();
    }

    #[test]
    fn bad_input_changes_nothing() {
        let p = panel("bad");
        let original = fs::read_to_string(&p.config).unwrap();
        assert_eq!(p.change_mods(&json!({"rev": "old", "changes": []})).unwrap_err().0, 409);
        assert!(change(&p, json!([{"modId": "Z", "on": true}])).is_err());
        assert!(change(&p, json!([{"modId": "A", "on": true, "version": "1.0; rm"}])).is_err());
        assert!(change(&p, json!([])).is_err());
        let rev = p.read_config().unwrap().1;
        assert!(p.restore(&json!({"rev": rev, "name": "../config.json"})).is_err());
        assert!(p.log("../..").is_err());
        assert_eq!(fs::read_to_string(&p.config).unwrap(), original);
        assert!(p.backup_files().is_empty());
        fs::remove_dir_all(&p.dir).unwrap();
    }

    /// Bytes recorded from the real server (1.9).
    #[test]
    fn makes_date_stamps() {
        assert_eq!(stamp(0), "19700101-000000");
        assert_eq!(stamp(951_827_696), "20000229-123456");
        assert_eq!(stamp(1_798_761_599), "20261231-235959");
    }

    #[test]
    fn talks_rcon() {
        assert_eq!(packet(&[0, 1]), b"BEi\xdd\xde6\xff\x00\x01");
        assert_eq!(packet(b"\x02\x08Player not found"), b"BE4\xf8\x026\xff\x02\x08Player not found");

        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap().to_string();
        let fake = thread::spawn(move || {
            let mut buf = [0; 999];
            let (n, to) = server.recv_from(&mut buf).unwrap();
            assert_eq!(&buf[7..n], b"\x00pw");
            let send = |p: &[u8]| server.send_to(&packet(p), to).unwrap();
            send(b"\x00\x01");
            send(b"\x02\x00Logged In! Client ID: #0");
            let n = loop {
                let n = server.recv(&mut buf).unwrap();
                if buf[7] == 1 {
                    break n;
                }
            };
            assert_eq!(&buf[7..n], b"\x01\x00players");
            send(b"\x01\x00");
            send(b"\x02\x01Processing Command: players");
            let list = b"\x02\x02Players on server: [Player#] ; [Player UID] ; [Player Name]\n1 ; ab-1 ; Greg\n12 ; ab-2 ; A ; B";
            send(list);
            send(list); // a repeated message must not count twice
            server // stays open until the client is done
        });
        let answer = Rcon::login(&address, "pw", 1).unwrap().run("players").unwrap();
        fake.join().unwrap();
        let want = [(1, "ab-1", "Greg"), (12, "ab-2", "A ; B")].map(|(n, u, p)| (n, u.to_string(), p.to_string()));
        assert_eq!(parse_players(&answer), want);
    }

    #[test]
    fn admin_setup_is_local_and_undoable() {
        let p = panel("admin");
        p.enable_admin(20001).unwrap();
        let rcon = p.read_config().unwrap().0["rcon"].clone();
        assert_eq!(rcon["address"], "127.0.0.1");
        assert_eq!(rcon["password"].as_str().unwrap().len(), 32);
        assert!(!p.state().unwrap().to_string().contains(rcon["password"].as_str().unwrap()));
        assert_eq!(rcon["port"], 20001);
        assert!(p.enable_admin(20001).is_err());
        assert_eq!(p.backup_files().len(), 1);
        let bad_uid = json!({"action": "ban", "uid": "x 0 y", "seconds": 0});
        assert_eq!(p.admin(&bad_uid).unwrap_err().0, 400);
        fs::remove_dir_all(&p.dir).unwrap();
    }

    #[test]
    fn keeps_a_list_of_servers() {
        let (a, b) = (panel("list-a"), panel("list-b"));
        let file = a.dir.join("settings/servers.json");
        let load = || App::load(1, file.clone(), &[a.dir.clone(), "/nowhere".into()]);
        let dirs = |app: &App| -> Vec<PathBuf> { app.servers.lock().unwrap().iter().map(|p| p.dir.clone()).collect() };
        let app = load();
        assert_eq!(dirs(&app), [a.dir.clone()]); // found by itself on the first start

        // A second config in the same folder is its own server, with its own backups.
        let second = a.dir.join("event.json");
        fs::copy(&a.config, &second).unwrap();
        let id = app.put(&json!({"dir": a.dir, "config": second, "args": "-maxFPS 30"})).unwrap()["id"].clone();
        let event = app.get(id.as_str().unwrap()).unwrap();
        change(&event, json!([{"modId": "A", "on": false}])).unwrap();
        assert_eq!((order(&event), order(&a)), ("BCD".into(), "ABCD".into()));
        assert_eq!((event.backup_files().len(), a.backup_files().len()), (1, 0));
        assert!(a.off_mods().unwrap().is_empty());

        assert!(app.put(&json!({"dir": a.dir})).is_err()); // already listed
        assert!(app.put(&json!({"dir": "relative"})).is_err());
        assert!(app.put(&json!({"dir": "/nowhere"})).is_err());
        assert!(app.put(&json!({"dir": b.dir, "args": "-config /x"})).is_err());
        app.put(&json!({"id": id, "dir": b.dir})).unwrap(); // edit
        assert_eq!(dirs(&load()), [a.dir.clone(), b.dir.clone()]);
        app.forget(&json!({"id": a.id()})).unwrap();
        assert_eq!(dirs(&load()), [b.dir.clone()]);
        assert!(a.config.exists());

        fs::write(&file, "oops").unwrap();
        assert!(load().put(&json!({"dir": a.dir})).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "oops");
        fs::remove_dir_all(&a.dir).unwrap();
        fs::remove_dir_all(&b.dir).unwrap();
    }

    #[test]
    fn reads_workshop_pages() {
        let (a, b, c) = ("A".repeat(16), "B".repeat(16), "C".repeat(16));
        let page = |id: &str, v: &str| {
            let data = json!({"props": {"pageProps": {"asset": {"id": id, "currentVersionNumber": v}}}});
            format!("<html><script id=\"__NEXT_DATA__\" type=\"application/json\">{data}</script></html>")
        };
        let pages = page(&a, "1.2.10") + "<html>Not found</html>" + &page(&b, "<b>") + &page("../x", "1.0") + &page(&c, "3.0");
        let found: Vec<_> = parse_workshop(&pages).iter().filter_map(newest).collect();
        assert_eq!(found, [(a.clone(), "1.2.10".into()), (c.clone(), "3.0".into())]);

        let dep = |id: &str, deps: Value| json!({"asset": {"id": id, "name": "x"}, "version": "1.0", "dependencies": deps});
        let mut out = vec![];
        needed_mods(&json!([dep(&a, json!([dep(&b, json!([]))])), dep(&b, json!([])), dep("bad", json!([]))]), &mut out);
        assert_eq!(out.iter().map(mod_id).collect::<Vec<_>>(), [&b, &a]);
        assert!(search("a&b=[1]", "1").is_err());
    }

    #[test]
    fn picks_only_safe_newer_releases() {
        let release = |tag: &str, url: &str, digest: Value| {
            let name = release_file("commander");
            json!({"tag_name": tag, "draft": false, "prerelease": false, "body": "Notes",
                "assets": [{"name": name, "browser_download_url": url, "digest": digest}, {"name": format!("{name}.sig")}]})
        };
        let good = format!("{GITHUB}/{REPO}/releases/download/x");
        let sha = json!(format!("sha256:{}", "a".repeat(64)));
        let pick = |list: Value| newest_release(&list, "1.9.0", "commander").map(|u| u.version);
        assert_eq!(pick(json!([release("v1.9.1", &good, sha.clone()), release("v1.10.0", &good, sha.clone())])), Some("1.10.0".into()));
        assert_eq!(pick(json!([release("v1.9.0", &good, sha.clone()), release("v1.8.9", &good, sha.clone())])), None);
        assert_eq!(pick(json!([release("v2.0.0", "https://evil.example/x", sha.clone())])), None);
        assert_eq!(pick(json!([release("v2.0.0", &good, Value::Null), release("v2.0.0-beta", &good, sha.clone())])), None);
        let mut draft = release("v2.0.0", &good, sha);
        draft["draft"] = json!(true);
        assert_eq!(pick(json!([draft])), None);
        assert_eq!(pick(json!({"message": "Not Found"})), None);
    }

    #[test]
    fn only_our_signature_counts() {
        use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
        use base64::{Engine, engine::general_purpose::STANDARD};
        let pair = Ed25519KeyPair::generate().unwrap();
        let (key, sha) = (STANDARD.encode(pair.public_key()), "ab".repeat(32));
        let signature = STANDARD.encode(pair.sign(format!("commander update\ncommander-x\n1.2.0\n{sha}\n").as_bytes()));
        assert!(is_signed(&key, "commander-x", "1.2.0", &sha, &format!("{signature}\n")));
        assert!(!is_signed(&key, "commander-server-x", "1.2.0", &sha, &signature), "another program");
        assert!(!is_signed(&key, "commander-x", "1.3.0", &sha, &signature), "an old one as a new version");
        assert!(!is_signed(&key, "commander-x", "1.2.0", &"cd".repeat(32), &signature));
        assert!(!is_signed(SIGNED_BY, "commander-x", "1.2.0", &sha, &signature), "someone else's key");
        for wrong in ["", "no base64!", "YWJj"] {
            assert!(!is_signed(&key, "commander-x", "1.2.0", &sha, wrong));
        }
        assert_eq!(STANDARD.decode(SIGNED_BY).unwrap().len(), 32);
    }

    #[test]
    fn a_new_run_has_to_prove_its_mods() {
        let p = panel("proof");
        let log = p.profile.join("logs/logs_2026-01-01_10-00-00/console.log");
        fs::create_dir_all(log.parent().unwrap()).unwrap();
        fs::write(&log, "10:00:00.000 BACKEND      : Required addons are ready to use.\n").unwrap();
        let now = epoch(SystemTime::now());
        let mut ready = None;
        assert!(!p.proved(now - 60.0, &mut ready) && ready.is_none(), "it is still loading");
        fs::write(&log, "10:00:00.000 DEFAULT      : Entered online game state.\n").unwrap();
        assert!(!p.proved(now - 60.0, &mut ready) && ready.is_some(), "players can join, but it is young");
        ready = Some(Instant::now() - Duration::from_secs(121));
        assert!(p.proved(now - 60.0, &mut ready));
        assert!(p.proved(now - 7200.0, &mut None), "it was on long before Commander");
        fs::remove_dir_all(&p.dir).unwrap();
    }

    #[test]
    fn older_programs_keep_the_new_automation() {
        let dir = env::temp_dir().join(format!("commander-test-{}-auto", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(server_program(&dir), "").unwrap();
        fs::write(dir.join("config.json"), r#"{"game": {}}"#).unwrap();
        let app = App::load(0, dir.join("servers.json"), &[dir.clone()]);
        let p = app.panels()[0].clone();
        let id = "{0000000000000001}Missions/A.conf";
        assert!(app.set_automation(&p, &json!({"rotation": [id]})).unwrap_err().1.contains("Add a time"));
        assert!(app.set_automation(&p, &json!({"armaUpdate": true})).is_err());
        app.set_automation(&p, &json!({"rotation": [id], "armaUpdate": true, "safeMods": true, "backupSaves": true, "times": ["06:00"]})).unwrap();
        app.set_automation(&p, &json!({"crash": true, "times": ["07:00"]})).unwrap(); // what 1.1.0 sends
        // As it is after a restart of Commander.
        let app = App::load(0, dir.join("servers.json"), &[]);
        let auto = app.automation(&app.panels()[0]);
        for key in ["armaUpdate", "safeMods", "backupSaves", "crash"] {
            assert_eq!(auto[key], true, "{key}");
        }
        assert_eq!((&auto["rotation"], &auto["times"]), (&json!([id]), &json!(["07:00"])));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn plans_and_reads_automation() {
        let times = json!(["00:01", "06:00"]);
        assert!(is_due(&times, 359, 360) && is_due(&times, 358, 361) && is_due(&times, 1439, 1));
        assert!(!is_due(&times, 360, 360) && !is_due(&times, 360, 361) && !is_due(&times, 358, 359));
        assert!(!is_due(&times, 300, 480)); // the computer slept
        assert!((0..1440).contains(&minute_of_day()));

        let auto = automation(&json!({"times": ["6:05", "06:05", "0:00"], "crash": true})).unwrap();
        assert_eq!((&auto["times"], &auto["crash"], &auto["names"]), (&json!(["00:00", "06:05"]), &json!(true), &json!(false)));
        assert_eq!((&auto["notifyCrash"], &auto["notifyStartStop"], &auto["notifyJoin"]), (&json!(true), &json!(false), &json!(false)));
        assert_eq!(automation(&json!({"notifyCrash": false})).unwrap()["notifyCrash"], false);
        let (a, b) = ("{0000000000000001}Missions/A.conf", "{0000000000000002}Missions/B.conf");
        assert_eq!(automation(&json!({"rotation": [a, b, a.to_lowercase().replace("missions", "Missions")]})).unwrap()["rotation"], json!([a, b]));
        assert!(automation(&json!({"rotation": ["../x"]})).is_err() && automation(&json!({"rotation": [1]})).is_err());
        let many: Vec<_> = (0..care::ROTATION_MOST + 1).map(|i| format!("{{{i:016X}}}Missions/A.conf")).collect();
        assert!(automation(&json!({"rotation": many})).is_err());
        assert!(["24:00", "6", "6:5", "-1:00"].iter().all(|t| automation(&json!({"times": [t]})).is_err()));
        assert_eq!(webhook_path("https://ptb.discord.com/api/webhooks/1/a-B_c"), Some("/api/webhooks/1/a-B_c"));
        let wrong = ["https://discord.com.evil.example/api/webhooks/1/a", "https://discord.com/api/webhooks/1/a\"\nurl", "https://discord.com/x"];
        assert!(wrong.iter().all(|w| webhook_path(w).is_none()));
        assert_eq!(plain("a_b\n[c]"), "a\\_b\\[c\\]");

        assert!(ended_well("1 RPL          : Replication finished.\n2 RESOURCES (E): ==== Resource leaks ====\n"));
        assert!(!ended_well("1 ENGINE       : Game destroyed.\n"));
        assert!(shared_mods("[]").is_err() && shared_mods(r#"[{"modId": "../x"}]"#).is_err());
        assert_eq!(shared_mods(r#"{"game": {"mods": [{"modId": "aaaaaaaaaaaaaaaa", "x": 1}]}}"#).unwrap(), [json!({"modId": "A".repeat(16)})]);
    }

    #[test]
    fn changes_settings_and_uses_presets() {
        let p = panel("settings");
        let rev = || p.read_config().unwrap().1;
        let set = |v: Value| p.change_settings(&json!({"rev": rev(), "set": v}));
        let original = fs::read_to_string(&p.config).unwrap();
        let wrong = [json!({"maxPlayers": 129}), json!({"maxPlayers": "9"}), json!({"serverMaxViewDistance": 499}), json!({"name": " "}), json!({"password": "a b c"}),
            json!({"passwordAdmin": "ab"}), json!({"scenarioId": "Missions/x.conf"}), json!({"visible": 1}), json!({"rcon": {}}), json!({})];
        assert!(wrong.iter().all(|w| set(w.clone()).is_err()));
        assert_eq!(fs::read_to_string(&p.config).unwrap(), original);
        let scenario = "{ECC61978EDCC2B5A}Missions/23_Campaign.conf";
        set(json!({"name": " New ", "maxPlayers": 32, "networkViewDistance": 1000, "battlEye": false, "passwordAdmin": "secret1", "password": "", "scenarioId": scenario})).unwrap();
        let config = p.read_config().unwrap().0;
        let game = &config["game"];
        assert_eq!((&game["name"], &game["maxPlayers"], &game["gameProperties"]), (&json!("New"), &json!(32), &json!({"networkViewDistance": 1000, "battlEye": false})));
        assert!(game.get("password").is_none() && game["passwordAdmin"] == "secret1" && config["bindPort"] == 2001);
        let shown = p.settings().unwrap();
        assert!(shown["passwordAdmin"] == true && shown["password"] == false && shown["visible"] == true && !shown.to_string().contains("secret1"));
        set(json!({"maxPlayers": null})).unwrap();
        assert!(p.read_config().unwrap().0["game"].get("maxPlayers").is_none());

        let preset = |action: &str, name: &str| p.change_presets(&json!({"rev": rev(), "action": action, "name": name}));
        preset("save", "All").unwrap();
        assert!(!fs::read_to_string(p.presets_path()).unwrap().contains("secret1"));
        change(&p, json!([{"modId": "B", "on": true, "version": "2.0"}, {"modId": "C", "on": false}])).unwrap();
        preset("use", NO_MODS).unwrap();
        assert_eq!((order(&p), p.settings().unwrap()["scenario"].clone()), ("".into(), json!("Game Master Everon")));
        preset("use", "All").unwrap();
        let config = p.read_config().unwrap().0;
        assert_eq!((order(&p), &mods(&config)[1]["version"], &config["game"]["scenarioId"]), ("ABCD".into(), &json!("2.0"), &json!(scenario)));
        assert!(p.list_presets().unwrap()["presets"][0]["same"] == true);
        assert!(preset("save", "no mods").is_err() && preset("use", "x").is_err() && preset("save", "").is_err());
        preset("delete", "All").unwrap();
        assert_eq!(p.list_presets().unwrap()["presets"].as_array().unwrap().len(), 1);
        fs::remove_dir_all(&p.dir).unwrap();
    }

    #[test]
    fn remembers_players() {
        assert_eq!(run_start("logs_1970-01-02_00-00-01"), Some(86401));
        assert_eq!(stamp(run_start("logs_2026-02-28_23-59-00").unwrap() as u64), "20260228-235900");
        assert!(run_start("logs_x").is_none() && run_start("logs_2026-02-28").is_none());

        let start = run_start("logs_2026-02-28_23-50-00").unwrap();
        let log = "23:50:01.000 BACKEND      : Authenticated player: rplIdentity=0x00000001 identityId=u1 name=Greg\n\
                   23:50:10.000 NETWORK      : Player connected: connectionID=1\n\
                   23:50:09.900  RPL          : a line out of order\n\
                   00:10:10.000 NETWORK      : Player disconnected: connectionID=1\n\
                   00:20:00.000 BACKEND      : Authenticated player: rplIdentity=0x00000001 identityId=u2 name=Two Words\n\
                   00:20:00.000 NETWORK      : ### Connecting player: connectionID=1, Name=Two Words\n\
                   00:20:05.000 NETWORK      : Player connected: connectionID=1\n\
                   01:00:00.000  RPL          : x\n";
        let (list, end) = visits(log, start);
        let visit = |uid: &str, name: &str, from: i64, to: Option<i64>| Visit { id: 1, uid: uid.into(), name: name.into(), from: start + from, to: to.map(|t| start + t) };
        assert_eq!(list, [visit("u1", "Greg", 10, Some(1210)), visit("u2", "Two Words", 1800, None)]);
        assert_eq!((end - start, players(log)), (4200, vec!["Two Words".to_string()]));

        let p = panel("history");
        for (run, text) in [("logs_2026-02-28_23-50-00", log), ("logs_2026-03-02_10-00-00", &log.replace("23:5", "10:0").replace("00:", "11:"))] {
            fs::create_dir_all(p.profile.join("logs").join(run)).unwrap();
            fs::write(p.log_path(run), text).unwrap();
        }
        let list = p.history().unwrap()["players"].clone();
        assert_eq!((&list[0]["name"], &list[0]["count"], &list[0]["online"], &list[1]["uid"]), (&json!("Two Words"), &json!(2), &json!(false), &json!("u1")));
        assert_eq!(list[1]["visits"][1], json!({"from": "2026-02-28 23:50", "seconds": 1200}));
        fs::remove_dir_all(&p.dir).unwrap();
    }

    #[test]
    fn reads_speed_stats() {
        let line = |time: &str, fps: &str, kb: u64, players: u64| {
            format!("{time} DEFAULT      : FPS: {fps}, frame time (avg: 16.7 ms, min: 1.0 ms, max: 30.0 ms, mean: 16.0 ms, median: 16.0 ms), Mem: {kb} kB, Player: {players}, AI: 9, AIChar: 9, Veh: 1 (2), Proj (S: 0, M: 0)\n")
        };
        let p = panel("stats");
        assert_eq!(p.stats("").unwrap(), json!({"points": []}));
        assert!(p.stats("logs_x").is_err());
        let run = "logs_2026-02-28_23-59-50";
        fs::create_dir_all(p.profile.join("logs").join(run)).unwrap();
        let start = run_start(run).unwrap();
        let log = line("23:59:55.000", "60.0", 2048, 1)
            + "00:00:05.000 DEFAULT      : FPS: broken, Mem: 1 kB, Player: 1, AI\n00:00:05.000 DEFAULT      : FPS: 1.0, Mem: \n"
            + "00:00:05.000 CHAT         : Greg: FPS: 1.0, Mem: 1 kB, Player: 1, AI\n"
            + &line("00:00:05.000", "12.5", 4096, 3);
        fs::write(p.log_path(run), &log).unwrap();
        assert_eq!(p.stats(run).unwrap(), json!({"run": run, "points": [[start + 5, 60.0, 2, 1], [start + 15, 12.5, 4, 3]]}));
        assert!(errors(&log).is_empty() && players(&log).is_empty() && visits(&log, start).0.is_empty());

        // 721 lines become groups of 3, which keep the lowest FPS and the highest memory and players.
        let long: String = (0..721)
            .map(|i| {
                let (fps, kb, players) = if i == 4 { ("5.0", 9216, 7) } else { ("60.0", 1024, 1) };
                line(&format!("{:02}:{:02}:{:02}.000", i / 360, i / 6 % 60, i % 6 * 10), fps, kb, players)
            })
            .collect();
        fs::write(p.log_path(run), long).unwrap();
        let points = p.stats("").unwrap()["points"].as_array().unwrap().clone();
        assert_eq!((points.len(), &points[1][1], &points[1][2], &points[1][3]), (241, &json!(5.0), &json!(9), &json!(7)));
        fs::remove_dir_all(&p.dir).unwrap();
    }

    #[test]
    fn reads_steam_progress() {
        let line = " Update state (0x61) downloading, progress: 28.22 (3385664062 / 11998286200)";
        assert_eq!(steam_progress(line), Some(("Downloading, 3.4 of 12.0 GB".into(), Some(28.22))));
        assert_eq!(steam_progress(" Update state (0x3) reconfiguring, progress: 0.00 (0 / 0)"), Some(("Reconfiguring".into(), Some(0.0))));
        assert!(steam_progress("[  0%] Downloading update (0 of 41,429 KB)...").unwrap().1.is_none());
        assert!(steam_progress("Update state (").is_none() && steam_progress("OK").is_none());
        assert!(in_steam_library(Path::new("/x/steamapps/common/Arma Reforger Server")) && !in_steam_library(Path::new("/x/server")));
    }

    #[test]
    fn finds_scenarios() {
        let entry = |path: &str, guid: u64| [&(path.len() as u32 + 1).to_le_bytes()[..], path.as_bytes(), &[0, 6, 0, 0, 0, 0, 0], &guid.to_le_bytes()].concat();
        let rdb = [b"FORM".to_vec(), entry("Missions/GM_Anizay.conf", 0x1A07351573BDF963), entry("Missions/x.et", 1), b"Missions/".to_vec()].concat();
        assert_eq!(parse_scenarios(&rdb), ["{1A07351573BDF963}Missions/GM_Anizay.conf"]);
        assert!(parse_scenarios(b"Missions/").is_empty() && parse_scenarios(b"\xff\xff\xff\xffMissions/a.conf\0").is_empty());
        let names = ["Missions/23_Campaign_Arland.conf", "Missions/CombatOpsEveron.conf", "Missions/GM_Anizay.conf"].map(scenario_name);
        assert_eq!(names, ["Conflict Arland", "Combat Ops Everon", "Game Master Anizay"]);
    }

    #[test]
    fn knows_when_the_game_hosts() {
        let host = "23:59:50.000 NETWORK      : Starting RPL server, listening on address 0.0.0.0:2001, fastValidation=true\n\
                    23:59:55.000   NETWORK      : ### Connecting player: connectionID=0, Name=Two Words\n\
                    23:59:56.000 CHAT         : Greg: Game destroyed.\n";
        let menu = "--------\nLog C:\\x started\n23:50:00.500 ENGINE       : CLI Params: x\n23:58:00.000 ENGINE       : Game destroyed.\n";
        assert_eq!(hosting(menu), None);
        assert_eq!(hosting(&format!("{menu}{host}")), Some(host));
        assert_eq!(players(host), ["Two Words"]);
        assert_eq!(hosting(&format!("{menu}{host}00:10:00.000 ENGINE       : Game destroyed.\n")), None);
        assert_eq!(hosting(&format!("{host}00:10:00.000 NETWORK      : Starting RPL client, number of addresses\n")), None);
        assert_eq!(menu.lines().find_map(clock), Some(85800.5));
    }

    #[test]
    fn saves_are_listed_backed_up_and_restored() {
        let p = panel("saves");
        let mission = "{59AD59368755F41A}Missions/21_GM_Eden.conf";
        let save = |number: u32, world: &str| {
            let dir = p.save_root().join(format!("Eden/playthrough000/savepoint{number:03}"));
            fs::create_dir_all(dir.join("WorldState")).unwrap();
            fs::write(dir.join("WorldState/a.blob"), world).unwrap();
            let meta = json!({"m_Id": format!("{number:036}"), "m_iSavedAtUnix": 1000 + number, "m_sMissionResource": mission});
            fs::write(dir.join("meta-info.json"), to_text(&meta)).unwrap();
            dir
        };
        let (old, _) = (save(1, "old world"), save(2, "newer"));
        fs::create_dir_all(p.save_root().join("Eden/playthrough000/savepoint003")).unwrap(); // half written
        let list = p.list_saves().unwrap();
        let id = "Eden/playthrough000/savepoint001";
        assert_eq!((&list["saves"][1]["id"], &list["saves"][1]["number"], &list["saves"][1]["time"]), (&json!(id), &json!(1), &json!(1001)));
        assert_eq!((list["saves"].as_array().unwrap().len(), &list["saves"][0]["current"]), (2, &json!(false)));
        let act = |action: &str, id: &str| p.change_saves(&json!({"action": action, "id": id}));
        for bad_id in ["", "..", "../..", "Eden/playthrough000/../playthrough000/savepoint001", "Eden/playthrough000/savepoint003", p.dir.to_str().unwrap()] {
            for action in ["backup", "restore", "delete", "start"] {
                assert!(act(action, bad_id).is_err(), "{action} {bad_id}");
            }
        }
        assert!(act("delete", id).is_err(), "the server's own saves stay");
        assert!(act("start", id).unwrap_err().1.contains("Pick that scenario"));

        let backup = act("backup", id).unwrap()["backup"].as_str().unwrap().to_string();
        fs::write(old.join("WorldState/a.blob"), "changed").unwrap();
        let replaced = act("restore", &backup).unwrap()["replaced"].as_str().unwrap().to_string();
        assert_eq!(fs::read_to_string(old.join("WorldState/a.blob")).unwrap(), "old world");
        let kept = p.save_backups().join(&replaced).join(id);
        assert_eq!(fs::read_to_string(kept.join("WorldState/a.blob")).unwrap(), "changed");
        assert_eq!(folders_in(&p.save_root().join("Eden/playthrough000"), "").len(), 3, "no temporary folder stays");
        fs::remove_dir_all(&old).unwrap();
        assert!(act("restore", &backup).unwrap()["replaced"].is_null() && old.is_dir());

        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            std::os::unix::fs::symlink(&p.dir, p.save_root().join("Link")).unwrap();
            assert_eq!(p.list_saves().unwrap()["saves"].as_array().unwrap().len(), 2);
            // A process that looks like the server.
            let mut fake = Command::new("sh");
            fake.arg0(SERVER).args(["-c", "sleep 30; :", "-config"]).arg(&p.config);
            let mut running = fake.spawn().unwrap();
            thread::sleep(Duration::from_millis(200));
            let refused = act("restore", &backup);
            running.kill().unwrap();
            running.wait().unwrap();
            assert_eq!(refused.unwrap_err().0, 409);
        }
        act("delete", &backup).unwrap();
        assert_eq!(p.list_saves().unwrap()["backups"].as_array().unwrap().len(), 1);
        fs::remove_dir_all(&p.dir).unwrap();
    }

    #[test]
    fn a_chosen_save_replaces_the_own_option_once() {
        let own = "-maxFPS 60 -loadsessionsave abc -logStats";
        assert_eq!(launch_args(own, None), ["-maxFPS", "60", "-loadsessionsave", "abc", "-logStats"]);
        assert_eq!(launch_args(own, Some("x")), ["-maxFPS", "60", "-logStats", "-loadSessionSave", "x"]);
        assert_eq!(launch_args("-loadSessionSave -logStats", Some("x")), ["-logStats", "-loadSessionSave", "x"]);
    }

    #[test]
    fn reads_server_logs() {
        let log = "20:29:33.823 ENGINE    (E): Unable to initialize the game\n\
                   20:29:33.082  SCRIPT    (W): 'RoomID' is obsolete\n\
                   20:29:34.000   ENGINE (E): Unable to  initialize the game\n";
        assert_eq!(errors(log), [("ENGINE: Unable to initialize the game".to_string(), 2)]);

        let log = "17:22:41.925 BACKEND      : Authenticated player: rplIdentity=0x00000000 identityId=x name=Greg\n\
                   17:22:50.638 NETWORK      : Player connected: connectionID=0\n\
                   17:22:57.824 BACKEND      : Authenticated player: rplIdentity=0x0000000a identityId=y name=Two Words\n\
                   17:23:08.471 NETWORK      : Player connected: connectionID=10\n\
                   18:41:35.387 NETWORK      : Player disconnected: connectionID=0\n";
        assert_eq!(players(log), ["Two Words"]);

        let crash = "-----\nLog /x/crash.log started at 2026\n\n28.11 2026 20:29:32\nCan't compile \"Game\"!\n\na.c(354): bad\n\nRuntime mode\nCLI params: x\n";
        assert_eq!(crash_cause(crash), "Can't compile \"Game\"!\na.c(354): bad");
        assert_eq!(parse_dependencies("X {\r\n Dependencies {\r\n  \"AA\" \"BB\"\r\n }\r\n \"CC\""), ["AA", "BB"].map(String::from).into());
    }
}
