//! What Commander looks after on its own: old backups, mod updates that break a server, the next scenario,
//! save games, free disk space, and which processes may count as a server.

use crate::server::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};
use sysinfo::{Process, System};

/// Commander's own config backups. Ones that people made by hand are never touched.
pub(crate) const BACKUPS_MOST: usize = 50;
pub(crate) const ROTATION_MOST: usize = 50;
/// Start of the folder names of save backups that nobody asked for one by one.
pub(crate) const AUTOMATIC: &str = "auto-";
const SAVES_KEPT: usize = 10;
const SAVES_EVERY: f64 = 6.0 * 3600.0;
/// How long a save must be left alone before it is copied, so that it is complete.
const SAVE_QUIET: f64 = if FOR_TESTS { 1.0 } else { 60.0 };
/// How long a server has to run after players could join, until its mods count as good.
const GOOD_AFTER: Duration = Duration::from_secs(if FOR_TESTS { 5 } else { 120 });
const DISK_LOW: u64 = 5_000_000_000;
const DISK_ENOUGH: u64 = 6_000_000_000;

/// Whether a process of the user `who` may count as a server. Anyone on a shared machine can start a program with
/// a server's name and options, and Commander would show it, wait for it and trust its end.
fn trusted(who: Option<&str>, ours: Option<&str>, owners: &[String]) -> bool {
    let system = if cfg!(windows) { &["S-1-5-18", "S-1-5-19", "S-1-5-20"][..] } else { &["0"] };
    who.is_some_and(|w| Some(w) == ours || system.contains(&w) || owners.iter().any(|o| o == w))
}

/// Whoever owns one of `files` is trusted too: they could change the server anyway.
pub(crate) fn may_be_server(all: &System, p: &Process, files: &[&Path]) -> bool {
    let user = |p: &Process| p.user_id().map(|u| u.to_string());
    let ours = all.process(sysinfo::Pid::from_u32(std::process::id())).and_then(user);
    #[cfg(unix)]
    let owners: Vec<String> = files.iter().filter_map(|f| Some(std::os::unix::fs::MetadataExt::uid(&fs::metadata(f).ok()?).to_string())).collect();
    #[cfg(windows)]
    let owners = vec![];
    let _ = files;
    trusted(user(p).as_deref(), ours.as_deref(), &owners)
}

/// Bytes that this user can still write on the drive of `path`.
#[cfg(unix)]
fn free_space(path: &Path) -> Option<u64> {
    let path = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(path.as_os_str())).ok()?;
    let mut s = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: the path ends with a zero, and the system fills in its own struct.
    let s = unsafe { (libc::statvfs(path.as_ptr(), s.as_mut_ptr()) == 0).then(|| s.assume_init()) }?;
    Some(s.f_bavail as u64 * s.f_frsize as u64)
}
#[cfg(windows)]
fn free_space(path: &Path) -> Option<u64> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(folder: *const u16, free: *mut u64, all: *mut u64, free_for_all: *mut u64) -> i32;
    }
    let path: Vec<u16> = std::os::windows::ffi::OsStrExt::encode_wide(path.as_os_str()).chain([0]).collect();
    let mut free = 0;
    // SAFETY: the path ends with a zero, and the two numbers we don't need may be null.
    let ok = unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) } != 0;
    ok.then_some(free)
}

pub(crate) fn gigabytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

/// The scenario after `now`. The first one if `now` is not in the list, None if it wouldn't change.
fn after<'a>(list: &'a [Value], now: &str) -> Option<&'a str> {
    let ids: Vec<&str> = list.iter().filter_map(Value::as_str).collect();
    let next = ids.iter().position(|id| id.eq_ignore_ascii_case(now)).map_or(0, |i| (i + 1) % ids.len().max(1));
    ids.get(next).copied().filter(|id| !id.eq_ignore_ascii_case(now))
}

impl Panel {
    /// Delete the oldest of Commander's own config backups. A failure only means that it's tried again next time.
    pub(crate) fn drop_old_backups(&self) {
        let ours = format!("{}panel-", self.backup_prefix());
        for (name, _) in self.backup_files().iter().filter(|(n, _)| n.starts_with(&ours)).skip(BACKUPS_MOST) {
            let _ = fs::remove_file(self.config.with_file_name(name));
        }
    }

    // ---------- mods ----------

    /// The mod versions of the last run that went well: {"mod id": "version"}.
    fn good_path(&self) -> PathBuf {
        self.beside("panel-good-mods")
    }

    fn good_mods(&self) -> BTreeMap<String, String> {
        fs::read_to_string(self.good_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    /// Versions of the downloaded mods, by id in capitals. The server writes a small file about each.
    fn installed_mods(&self) -> BTreeMap<String, String> {
        let read = |dir: fs::DirEntry| {
            let v: Value = serde_json::from_str(read_lossy(&dir.path().join("ServerData.json")).trim_start_matches('\u{feff}')).ok()?;
            let version = v["revision"]["version"].as_str().filter(|v| !v.is_empty() && valid_version(v))?;
            Some((v["id"].as_str()?.to_ascii_uppercase(), version.to_string()))
        };
        fs::read_dir(self.profile.join("addons")).into_iter().flatten().flatten().filter_map(read).collect()
    }

    /// The server runs well, so remember the versions of its mods.
    pub(crate) fn remember_good_mods(&self) -> Res<()> {
        let (config, _) = self.read_config()?;
        let (installed, old) = (self.installed_mods(), self.good_mods());
        let mut good = old.clone();
        for id in mods(&config).iter().map(|m| mod_id(m).to_ascii_uppercase()) {
            if let Some(version) = installed.get(&id) {
                good.insert(id, version.clone());
            }
        }
        if good == old {
            return Ok(());
        }
        write_atomic(&self.good_path(), &to_text(&json!(good))).map_err(fail("Can't save the mod versions"))
    }

    /// Put every mod that changed since the last good run back to its version from then. Says which ones; nothing if none did.
    /// It can't go around in circles: afterwards every version is the good one.
    // shortcut: mods that only came along because another one needs them are left out, add them once someone runs into it
    pub(crate) fn go_back_to_good_mods(&self) -> Res<Vec<String>> {
        let (old, _) = self.read_config()?;
        let (good, installed) = (self.good_mods(), self.installed_mods());
        let (mut new, mut changed) = (old.clone(), vec![]);
        for m in new["game"]["mods"].as_array_mut().into_iter().flatten() {
            let id = mod_id(m).to_ascii_uppercase();
            // Without a version in the config the server took the newest, which is the one on the disk.
            let now = m["version"].as_str().or(installed.get(&id).map(String::as_str)).unwrap_or("").to_string();
            let Some(before) = good.get(&id).filter(|b| !now.is_empty() && **b != now) else { continue };
            let name = mod_name(m).as_str().unwrap_or(&id).to_string();
            changed.push(format!("{name} {now} → {before}"));
            m["version"] = json!(before);
        }
        if !changed.is_empty() {
            self.save_config(&old, &new)?;
        }
        Ok(changed)
    }

    // ---------- scenarios ----------

    /// Put the next scenario of the rotation into the config and give its name. Makes no backup, because
    /// one per restart would push out the ones that matter.
    pub(crate) fn next_scenario(&self, rotation: &Value) -> Res<Option<String>> {
        let list = rotation.as_array().map_or(&[][..], |a| a);
        if list.is_empty() {
            return Ok(None);
        }
        let (mut config, _) = self.read_config()?;
        let Some(next) = after(list, text(&config["game"], "scenarioId")) else { return Ok(None) };
        if !config["game"].is_object() {
            return bad("The server config has no \"game\" part.");
        }
        config["game"]["scenarioId"] = json!(next);
        write_atomic(&self.config, &to_text(&config)).map_err(fail("Can't write the server config"))?;
        Ok(Some(scenario_name(next)))
    }

    // ---------- save games ----------

    /// Back up the newest save if that is due. Says when to look again.
    pub(crate) fn back_up_by_itself(&self) -> (Duration, Res<()>) {
        let soon = Duration::from_secs(if FOR_TESTS { 1 } else { 300 });
        let now = epoch(SystemTime::now());
        let backups: Vec<_> = self.backed_up().into_iter().filter(|b| b.0.starts_with(AUTOMATIC)).collect();
        let last = backups.first();
        if last.is_some_and(|b| (0.0..SAVES_EVERY).contains(&(now - b.1))) {
            return (soon, Ok(()));
        }
        let Some(newest) = self.saves().into_iter().next() else { return (soon, Ok(())) };
        let known = last.is_some_and(|b| b.2.id == newest.id && b.2.time == newest.time);
        if known || now - mtime(&newest.path.join("meta-info.json")) < SAVE_QUIET {
            return (soon, Ok(()));
        }
        if let Err(e) = self.back_up(&newest, AUTOMATIC) {
            return (Duration::from_secs(3600), Err(e)); // it says so, but not every few seconds
        }
        for (name, ..) in backups.iter().skip(SAVES_KEPT - 1) {
            let _ = fs::remove_dir_all(self.save_backups().join(name));
        }
        (soon, Ok(()))
    }

    // ---------- disk ----------

    /// Free space where the server writes, on the fullest drive.
    fn free(&self) -> Option<u64> {
        let config = self.config.with_file_name("");
        [&self.dir, &config, &self.profile].iter().filter_map(|p| free_space(p)).min()
    }

    /// Free space, only if it is nearly gone.
    pub(crate) fn low_disk(&self) -> Option<u64> {
        self.free().filter(|f| *f < DISK_LOW)
    }

    /// The same, but only once until there is room again.
    pub(crate) fn low_disk_news(&self) -> Option<u64> {
        let free = self.free()?;
        let mut told = self.told_disk.lock().unwrap();
        let (tell, next) = disk_news(free, *told);
        *told = next;
        tell.then_some(free)
    }

    // ---------- the run ----------

    /// Whether this run has proved its mods. `ready` is when we first saw that players can join.
    pub(crate) fn proved(&self, started: f64, ready: &mut Option<Instant>) -> bool {
        let joinable = ready.is_some() || self.log_since(started).is_some_and(|l| starting(&read_lossy(&l)).is_none());
        if !joinable {
            return false;
        }
        let since = *ready.get_or_insert_with(Instant::now);
        // Commander may have been started long after the server.
        since.elapsed() >= GOOD_AFTER || epoch(SystemTime::now()) - started > 1800.0
    }
}

/// Whether to tell about the disk now, and whether it counts as told from now on.
fn disk_news(free: u64, told: bool) -> (bool, bool) {
    (free < DISK_LOW && !told, free < DISK_LOW || told && free < DISK_ENOUGH)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::tests::panel;

    fn addon(p: &Panel, id: &str, text: &str) {
        let dir = p.profile.join("addons").join(format!("Some_Mod_{id}"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("ServerData.json"), text).unwrap();
    }
    fn version(p: &Panel, id: &str, version: &str) {
        addon(p, id, &format!("\u{feff}{{\"id\": \"{id}\", \"name\": \"x\", \"revision\": {{\"version\":\"{version}\"}}}}"));
    }
    fn versions(p: &Panel) -> Vec<String> {
        mods(&p.read_config().unwrap().0).iter().map(|m| text(m, "version").to_string()).collect()
    }

    #[test]
    fn only_known_users_run_servers() {
        let root = if cfg!(windows) { "S-1-5-18" } else { "0" };
        assert!(trusted(Some("1000"), Some("1000"), &[]) && trusted(Some(root), Some("1000"), &[]));
        assert!(trusted(Some("990"), Some("1000"), &["990".into()]));
        assert!(!trusted(Some("1001"), Some("1000"), &["990".into()]));
        assert!(!trusted(None, None, &[]) && !trusted(None, Some("1000"), &[]));
        // This process itself is one of ours, as the system sees it.
        let all = processes();
        assert!(may_be_server(&all, all.process(sysinfo::Pid::from_u32(std::process::id())).unwrap(), &[]));
    }

    #[test]
    fn old_config_backups_go_but_not_other_peoples() {
        let p = panel("old-backups");
        let mine = p.config.with_file_name("config.json.bak-mine");
        fs::write(&mine, "{}").unwrap();
        fs::File::options().write(true).open(&mine).unwrap().set_modified(SystemTime::UNIX_EPOCH).unwrap();
        for i in 0..BACKUPS_MOST + 3 {
            let old = p.read_config().unwrap().0;
            let mut new = old.clone();
            new["game"]["name"] = json!(format!("Name {i}"));
            p.save_config(&old, &new).unwrap();
        }
        assert_eq!(p.backup_files().len(), BACKUPS_MOST + 1);
        assert!(mine.exists());
        fs::remove_dir_all(&p.dir).unwrap();
    }

    #[test]
    fn goes_back_to_the_mods_that_worked() {
        let p = panel("good-mods"); // A to D, all at version 1.0
        assert!(p.go_back_to_good_mods().unwrap().is_empty(), "nothing is known before the first good run");
        for id in ["A", "B", "C"] {
            version(&p, id, "1.0");
        }
        addon(&p, "D", "not json");
        p.remember_good_mods().unwrap();
        assert!(p.go_back_to_good_mods().unwrap().is_empty());

        // A was updated by hand, B has no fixed version and updated itself.
        let old = p.read_config().unwrap().0;
        let mut new = old.clone();
        new["game"]["mods"][0]["version"] = json!("2.0");
        new["game"]["mods"][1].as_object_mut().unwrap().shift_remove("version");
        p.save_config(&old, &new).unwrap();
        version(&p, "B", "1.1");
        assert_eq!(p.go_back_to_good_mods().unwrap(), ["Mod A 2.0 → 1.0", "Mod B 1.1 → 1.0"]);
        assert_eq!(versions(&p), ["1.0"; 4]);
        assert!(p.go_back_to_good_mods().unwrap().is_empty(), "only once");
        fs::remove_dir_all(&p.dir).unwrap();
    }

    #[test]
    fn scenarios_take_turns() {
        let list = [json!("{A}Missions/1.conf"), json!("{B}Missions/2.conf")];
        assert_eq!(after(&list, "{a}missions/1.conf"), Some("{B}Missions/2.conf"));
        assert_eq!(after(&list, "{B}Missions/2.conf"), Some("{A}Missions/1.conf"));
        assert_eq!(after(&list, "{C}Missions/3.conf"), Some("{A}Missions/1.conf"), "one that isn't in the list");
        assert_eq!((after(&list[..1], "{A}Missions/1.conf"), after(&[], "x")), (None, None));

        let p = panel("rotation");
        assert_eq!(p.next_scenario(&Value::Null).unwrap(), None);
        assert!(p.next_scenario(&json!(["{59AD59368755F41A}Missions/21_GM_Eden.conf"])).unwrap().is_some());
        assert_eq!(p.read_config().unwrap().0["game"]["scenarioId"], "{59AD59368755F41A}Missions/21_GM_Eden.conf");
        assert!(p.backup_files().is_empty());
        fs::remove_dir_all(&p.dir).unwrap();
    }

    #[test]
    fn saves_are_backed_up_by_themselves() {
        let p = panel("own-saves");
        assert!(p.back_up_by_itself().1.is_ok() && p.backed_up().is_empty());
        let save = p.profile.join("profile/.save/game/21-GM-Eden/playthrough000/savepoint001");
        fs::create_dir_all(&save).unwrap();
        let meta = save.join("meta-info.json");
        let write = |time: u64| {
            fs::write(&meta, json!({"m_iSavedAtUnix": time}).to_string()).unwrap();
            fs::File::options().write(true).open(&meta).unwrap().set_modified(SystemTime::now() - Duration::from_secs(300)).unwrap();
        };
        fs::write(&meta, json!({"m_iSavedAtUnix": 1}).to_string()).unwrap();
        p.back_up_by_itself().1.unwrap();
        assert!(FOR_TESTS || p.backed_up().is_empty(), "the game may still be writing it");
        write(1);
        // Older backups than the limit allows, and one that a person made.
        let kept = p.save_backups();
        for i in 0..SAVES_KEPT + 2 {
            let dir = kept.join(format!("{AUTOMATIC}2020{i:02}/21-GM-Eden/playthrough000/savepoint000"));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("meta-info.json"), "{}").unwrap();
        }
        let mine = p.back_up(&p.saves()[0], "").unwrap();
        // They were all made just now, so nothing is due yet.
        p.back_up_by_itself().1.unwrap();
        assert_eq!(p.backed_up().len(), SAVES_KEPT + 3);
        #[cfg(unix)]
        {
            for (name, ..) in p.backed_up() {
                fs::File::open(kept.join(&name)).unwrap().set_modified(SystemTime::now() - Duration::from_secs(7 * 3600)).unwrap();
            }
            p.back_up_by_itself().1.unwrap();
            let all = p.backed_up();
            assert_eq!(all.iter().filter(|b| b.0.starts_with(AUTOMATIC)).count(), SAVES_KEPT);
            assert!(all[0].0.starts_with(AUTOMATIC) && all.iter().any(|b| b.0 == mine));
            // The same save again is not worth another backup, even when one is due.
            fs::File::open(kept.join(&all[0].0)).unwrap().set_modified(SystemTime::now() - Duration::from_secs(7 * 3600)).unwrap();
            p.back_up_by_itself().1.unwrap();
            assert_eq!(p.backed_up().len(), all.len());
            write(2);
            p.back_up_by_itself().1.unwrap();
            assert_eq!(p.backed_up()[0].2.time, 2);
        }
        assert!(kept.join(mine).exists());
        fs::remove_dir_all(&p.dir).unwrap();
    }

    #[test]
    fn tells_about_a_full_disk_once() {
        assert_eq!(disk_news(DISK_LOW - 1, false), (true, true));
        assert_eq!(disk_news(DISK_LOW - 1, true), (false, true));
        assert_eq!(disk_news(DISK_LOW + 1, true), (false, true), "it wobbles around the limit");
        assert_eq!(disk_news(DISK_ENOUGH, true), (false, false));
        assert_eq!(disk_news(DISK_LOW, false), (false, false));
        assert!(free_space(&std::env::temp_dir()).unwrap() > 0 && free_space(Path::new("/no/such/folder")).is_none());
    }
}
