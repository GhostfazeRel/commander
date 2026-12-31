#!/usr/bin/env python3
"""Runs the real program against a stand-in server, a stand-in game that hosts, and a pretend GitHub, on Linux and Windows.
No Arma server or game is started. Usage: python3 tests/e2e.py"""
import base64, datetime, hashlib, http.server, json, os, pathlib, platform, shutil, socket, struct, subprocess, sys, tempfile, threading, time, zlib
import urllib.error, urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
WINDOWS = os.name == "nt"
EXE = ".exe" if WINDOWS else ""
PORT, HUB, GREGS_PORT, CLOUD_PORT = 8798, 8797, 8795, 8796
# With --install, commander-server is installed with its real installer, as root and with its own user on Linux.
# Only for machines that are thrown away afterwards, like GitHub's.
INSTALL = "--install" in sys.argv
# With -logStats it writes one line of figures, in a run older than the ones the tests make.
STAND_IN = r"""fn main() {
    let args: Vec<String> = std::env::args().collect();
    let _ = std::fs::write("launch-args.txt", args[1..].join("\n"));
    if let (true, Some(at)) = (args.iter().any(|a| a == "-logStats"), args.iter().position(|a| a == "-profile")) {
        let run = std::path::Path::new(&args[at + 1]).join("logs/logs_2000-01-01_00-00-00");
        std::fs::create_dir_all(&run).unwrap();
        let line = "00:00:10.000 DEFAULT      : FPS: 60.0, frame time (avg: 16.7 ms), Mem: 2048 kB, Player: 0, AI: 0\n";
        std::fs::write(run.join("console.log"), line).unwrap();
    }
    loop { std::thread::sleep(std::time::Duration::from_secs(1)) }
}"""
tmp = pathlib.Path(tempfile.mkdtemp(prefix="commander e2e "))  # the space is on purpose
PROTON = tmp / "compatdata"
DOCUMENTS = tmp / "Documents" if WINDOWS else PROTON / "pfx/drive_c/users/steamuser/Documents"
GREG = "01234567-89ab-cdef-0123-456789abcdef"


def openssl(*args):
    return subprocess.run(["openssl", *args], check=True, capture_output=True).stdout


for who in ("maker", "stranger"):
    openssl("genpkey", "-algorithm", "ed25519", "-out", tmp / f"{who}.pem")


def signature(who, name, version, sha):
    """The same as release.sh makes."""
    note = tmp / f"to-sign-{threading.get_ident()}"
    note.write_bytes(f"commander update\n{name}\n{version}\n{sha}\n".encode())
    return base64.b64encode(openssl("pkeyutl", "-sign", "-rawin", "-inkey", tmp / f"{who}.pem", "-in", note))


def build(version):
    env = dict(os.environ, COMMANDER_TEST_VERSION=version, COMMANDER_TEST_GITHUB=f"http://127.0.0.1:{HUB}",
               COMMANDER_TEST_DOCUMENTS=str(DOCUMENTS),
               COMMANDER_TEST_KEY=base64.b64encode(openssl("pkey", "-in", tmp / "maker.pem", "-pubout", "-outform", "DER")[-32:]).decode())
    subprocess.run(["cargo", "build", "--release", "--target-dir", ROOT / "target/e2e"], cwd=ROOT, env=env, check=True)
    for name in ("commander", "commander-server"):
        shutil.copy(ROOT / f"target/e2e/release/{name}{EXE}", built(name, version))


def built(name, version):
    return tmp / f"built-{version}-{name}{EXE}"


def call(path, body=None, fails=None, port=PORT):
    headers = {"Content-Type": "application/json", "Origin": f"http://127.0.0.1:{port}"} if body is not None else {}
    req = urllib.request.Request(f"http://127.0.0.1:{port}/api/{path}", None if body is None else json.dumps(body).encode(), headers)
    try:
        answer = json.load(urllib.request.urlopen(req, timeout=70))
    except urllib.error.HTTPError as e:
        message = json.load(e)["error"]
        assert fails is not None and fails in message, message
        return message
    assert fails is None, f"{path} should have failed"
    return answer


def until(what, check, seconds=15):
    end = time.time() + seconds
    while time.time() < end:
        try:
            if check():
                return print("ok:", what, flush=True)
        except (OSError, ValueError):
            pass
        time.sleep(0.2)
    raise AssertionError("timed out: " + what)


build("9.9.9")
build("0.0.1")
program = tmp / f"commander{EXE}"
shutil.copy(built("commander", "0.0.1"), program)
damaged = True
signer = "stranger"
posts = []  # what Discord got


class Hub(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        program = "commander-server" if "commander-server-" in self.path else "commander"
        data = b"127.0.0.1" if self.path == "/" else built(program, "9.9.9").read_bytes()
        if self.path.startswith("/client/installer/"):
            data = (tmp / self.path.rsplit("/", 1)[1]).read_bytes()
        if self.path.endswith(".sig"):
            name = self.path.rsplit("/", 1)[1][:-4]
            data = signature(signer, name, "9.9.9", hashlib.sha256(data).hexdigest())
        if "/repos/" in self.path:
            arch = {"AMD64": "x86_64", "arm64": "aarch64"}.get(platform.machine(), platform.machine())
            assets = []
            for program in ("commander", "commander-server"):
                name = f"{program}-{'windows' if WINDOWS else 'linux'}-{arch}{EXE}"
                digest = "sha256:" + ("0" * 64 if damaged else hashlib.sha256(built(program, "9.9.9").read_bytes()).hexdigest())
                url = f"http://127.0.0.1:{HUB}/GhostfazeRel/commander/releases/download/v9.9.9/{name}"
                assets += [{"name": name, "digest": digest, "browser_download_url": url}, {"name": name + ".sig"}]
            data = json.dumps([{"tag_name": "v9.9.9", "draft": False, "prerelease": False, "body": "Notes", "assets": assets}]).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        ok = self.path == "/api/webhooks/1/good-token"
        if ok:
            assert self.headers["Content-Type"] == "application/json" and body["allowed_mentions"] == {"parse": []}
            posts.append(body["content"])
        self.send_response(204 if ok else 404)
        self.end_headers()


threading.Thread(target=http.server.HTTPServer(("127.0.0.1", HUB), Hub).serve_forever, daemon=True).start()

def game_admin(password, commands):
    """The game's remote admin, as far as Commander uses it."""
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.bind(("127.0.0.1", 19998))
    seq = 0
    while True:
        data, who = sock.recvfrom(4096)
        kind, rest = data[7], data[8:]
        if kind == 0:
            answers = [bytes([0, rest == password.encode()])]
        elif kind == 1:
            command = rest[1:].decode()
            commands.append(command)
            answers = []
            for text in ("Processing Command: " + command, f"Players:\n7 ; {GREG} ; Greg" if command == "players" else "Done"):
                answers.append(bytes([2, seq]) + text.encode())
                seq = (seq + 1) % 256
        else:
            continue
        for a in answers:
            sock.sendto(b"BE" + struct.pack("<I", zlib.crc32(b"\xff" + a)) + b"\xff" + a, who)


def lan_game():
    lan = "?server=lan"
    logs = DOCUMENTS / "My Games/ArmaReforger/logs/logs_2026-01-01_10-00-00"
    logs.mkdir(parents=True)
    log = logs / "console.log"
    game = tmp / "ArmaReforgerSteam.exe"
    shutil.copy(folder / f"ArmaReforgerServer{EXE}", game)
    listed = lambda: any(s["id"] == "lan" for s in call("servers"))
    options = call("lan")["options"].split()
    assert options[:4] == ["-rconIpAdress", "127.0.0.1", "-rconPort", "19998"] and call("lan")["options"].split() == options
    password = options[5]
    playing = subprocess.Popen([game], cwd=tmp, env=dict(os.environ, STEAM_COMPAT_DATA_PATH=str(PROTON)))
    try:
        time.sleep(1.2)
        menu = f"10:00:00.000 ENGINE       : CLI Params: -rconPassword {password}\n10:00:01.000 ENGINE       : Game destroyed.\n"
        log.write_text(menu)
        time.sleep(1)
        assert not listed(), "a game that isn't hosting must not show up"
        call("state" + lan, fails="No LAN game")
        hosting = menu + ("10:00:01.500 NETWORK      : Starting RPL server, listening on address 0.0.0.0:2001, fastValidation=true\n"
                          "10:00:02.000 NETWORK      : ### Connecting player: connectionID=0, Name=Greg\n")
        log.write_text(hosting)
        until("LAN game shows up", listed)
        state = call("state" + lan)
        assert state["running"] and state["players"] == ["Greg"] and state["port"] == 2001 and state["uptime"] < 60, state
        lines = call(f"lines{lan}&run={logs.name}&from=0")
        assert "Starting RPL server" in lines["text"] and password not in lines["text"] and lines["next"] == log.stat().st_size
        with log.open("a") as f:
            f.write("10:00:03.000 half")
        assert call(f"lines{lan}&run={logs.name}&from={lines['next']}")["text"] == "", "half a line waits"
        log.write_text(hosting)
        for path, body in {"start": {}, "stop": {}, "kill": {}, "restart": {}, "mods": {}, "mods/add": {}, "mods/import": {}, "auto": {}, "settings": {}, "presets": {}, "updates": {}, "restore": {}, "admin/enable": {}, "saves": {}}.items():
            call(path + lan, body, fails="only works on dedicated servers")
        for path in ("mods", "backups", "auto", "settings", "scenarios", "presets", "saves"):
            call(path + lan, fails="only works on dedicated servers")
        call("admin" + lan, {"action": "players"}, fails="add the line there to Steam")
        commands = []
        threading.Thread(target=game_admin, args=(password, commands), daemon=True).start()
        time.sleep(0.3)
        assert call("admin" + lan, {"action": "players"})["players"] == [{"uid": GREG, "name": "Greg"}]
        call("admin" + lan, {"action": "kick", "uid": GREG})
        assert commands[-1] == "kick 7", commands
        assert [(p["name"], p["online"]) for p in call("history" + lan)["players"]] == [("Greg", True)]
        log.write_text(hosting + "10:05:00.000 ENGINE       : Game destroyed.\n")
        until("LAN game goes away when hosting stops", lambda: not listed())
        assert not call("state" + lan)["running"] and call("log" + lan)["run"], "its log stays readable"
        log.write_text(hosting)
        until("LAN game comes back", listed)
        playing.kill(); playing.wait()
        until("LAN game goes away when the game closes", lambda: not listed())
    finally:
        playing.kill()
    print("ok: LAN game", flush=True)


STEAM_TOOL = """use std::{env, fs, io::Write, path::Path, thread::sleep, time::Duration};
fn main() {
    let args: Vec<String> = env::args().collect();
    assert!(args.windows(2).any(|a| a == ["+app_update", "1874900"]) && args.windows(2).any(|a| a == ["+login", "anonymous"]));
    let dir = Path::new(&args[args.iter().position(|a| a == "+force_install_dir").unwrap() + 1]);
    let program = format!("ArmaReforgerServer{}", env::consts::EXE_SUFFIX);
    let here = env::current_exe().unwrap().with_file_name(&program);
    if !here.with_file_name("ready").exists() { fs::write(here.with_file_name("ready"), "").unwrap(); return println!("[  0%] Downloading update (0 of 1 KB)..."); }
    if dir.join(&program).exists() { return println!("\\x1b[0mSuccess! App '1874900' already up to date."); }
    fs::create_dir_all(dir.join("steamapps")).unwrap();
    for i in 0..if dir.join("steamapps/half").exists() { 2 } else { 300 } {
        println!(" Update state (0x61) downloading, progress: {i}.50 ({i}000000000 / 12000000000)");
        std::io::stdout().flush().unwrap();
        fs::write(dir.join("steamapps/half"), "").unwrap();
        sleep(Duration::from_millis(200));
    }
    fs::copy(here, dir.join(&program)).unwrap();
    println!("\\x1b[0mSuccess! App '1874900' fully installed.");
}"""


def install():
    source = tmp / "steam_tool"
    source.mkdir()
    (tmp / "steam_tool.rs").write_text(STEAM_TOOL)
    subprocess.run(["rustc", "-o", source / f"steamcmd{EXE}", tmp / "steam_tool.rs"], check=True)
    shutil.copy(folder / f"ArmaReforgerServer{EXE}", source)
    if not WINDOWS:
        (source / "steamcmd.sh").write_text('#!/bin/sh\n"$(dirname "$0")/steamcmd" "$@"\n')
        (source / "steamcmd.sh").chmod(0o755)
    shutil.make_archive(str(tmp / ("steamcmd" if WINDOWS else "steamcmd_linux")), "zip" if WINDOWS else "gztar", source)

    target, job = tmp / "new server", lambda: call("job")
    call("job/install", {"dir": str(folder), "name": "x"}, fails="already a server")
    call("job/install", {"dir": str(source), "name": "x"}, fails="other files")
    call("job/install", {"dir": str(target), "name": "Fresh"})
    until("installation shows its progress", lambda: job()["running"] and "of 12.0 GB" in job()["text"] and job()["percent"])
    call("job/update" + server, {}, fails="being installed")
    call("quit", {}, fails="being installed")
    call("job/cancel", {})
    until("installation can be cancelled", lambda: not job()["running"] and "Cancelled" in job()["text"] and not job()["error"])
    time.sleep(0.5)
    assert not (target / "config.json").exists() and not (target / f"ArmaReforgerServer{EXE}").exists()
    call("job/install", {"dir": str(target), "name": "Fresh"})
    until("installation goes on and finishes", lambda: not job()["running"] and job()["server"])
    fresh = "?server=" + job()["server"]
    made = json.loads((target / "config.json").read_text())
    assert made["game"]["name"] == "Fresh" and made["bindPort"] == 2002 and call("state" + fresh)["scenario"] == "Game Master Everon", made
    call("start" + fresh, {})
    until("installed server starts", lambda: call("state" + fresh)["running"])
    call("job/update" + fresh, {}, fails="Stop the server first")
    call("stop" + fresh, {})
    until("installed server stops", lambda: not call("state" + fresh)["running"])
    call("job/update" + fresh, {})
    until("update finds nothing new", lambda: "already up to date" in job()["text"])
    call("servers/forget", {"id": job()["server"]})


def save_games():
    scenario, uid = "{59AD59368755F41A}Missions/21_GM_Eden.conf", "af3289fd-6aa5-4cb4-8fbd-3d56aa28b801"
    save = folder / "profile/profile/.save/game/59AD59368755F41A-21-GM-Eden/playthrough000/savepoint007"
    (save / "WorldState").mkdir(parents=True)
    (save / "WorldState/w.blob").write_text("world")
    (save / "meta-info.json").write_text(json.dumps({"m_Id": uid, "m_iSavedAtUnix": 1795026385, "m_sMissionResource": scenario}))
    act = lambda action, id, **kw: call("saves" + server, {"action": action, "id": id}, **kw)
    listed = call("saves" + server)
    (first,) = listed["saves"]
    assert first["scenario"] == "Game Master Everon" and first["time"] == 1795026385 and not listed["backups"], listed
    act("start", first["id"], fails="Pick that scenario")
    config.write_text(json.dumps({"game": {"name": "Stand-in", "scenarioId": scenario}}))
    act("backup", "../..", fails="No such save")
    backup = act("backup", first["id"])["backup"]
    (save / "WorldState/w.blob").write_text("changed")
    args = folder / "launch-args.txt"
    args.unlink(missing_ok=True)
    act("start", first["id"])
    until("server starts from the chosen save", lambda: f"-loadSessionSave\n{uid}\n" in args.read_text() + "\n")
    act("restore", backup, fails="Stop the server first")
    args.unlink()
    call("restart" + server, {})
    until("a restart loads no old save", lambda: "-config" in args.read_text() and "-loadSessionSave" not in args.read_text())
    call("stop" + server, {})
    until("server stopped", lambda: not state()["running"])
    assert act("restore", backup)["replaced"] and (save / "WorldState/w.blob").read_text() == "world"
    act("delete", backup)
    assert len(call("saves" + server)["backups"]) == 1
    config.write_bytes(original)
    shutil.rmtree(folder / "profile/profile")
    print("ok: save games", flush=True)


def pid():
    if WINDOWS:
        return int(subprocess.run(["powershell", "-c", "(Get-Process ArmaReforgerServer).Id"], capture_output=True, text=True).stdout)
    return int(subprocess.run(["pgrep", "-f", str(folder / "ArmaReforgerServer")], capture_output=True, text=True).stdout.split()[0])


def kill():
    subprocess.run(["taskkill", "/F", "/PID", str(pid())] if WINDOWS else ["kill", "-9", str(pid())], check=True, capture_output=True)


def said(text):
    return any(text in p for p in posts)


def automation():
    hook = f"http://127.0.0.1:{HUB}/api/webhooks/1/good-token"
    logs = folder / "profile/logs"

    def run_log(name, text, crash=""):
        (logs / name).mkdir(parents=True)
        (logs / name / "console.log").write_text(text)
        (logs / name / "crash.log").write_text(crash)

    call("auto" + server, {"times": ["25:00"]}, fails="not a time")
    call("auto" + server, {"webhook": "https://evil.example/api/webhooks/1/x"}, fails="not a Discord webhook")
    call("auto" + server, {"webhook": hook.replace("good", "bad")}, fails="didn't accept")
    assert call("auto" + server) == {"crash": False, "times": [], "whenEmpty": False, "names": False, "webhook": False,
                                     "notifyCrash": True, "notifyStartStop": False, "notifyJoin": False, "startup": False,
                                     "safeMods": False, "rotation": [], "armaUpdate": False, "backupSaves": False}
    call("auto" + server, {"crash": True, "webhook": hook, "names": True, "startup": True})
    assert "will post here" in posts.pop()
    saved = call("auto" + server)
    call("auto" + server, {"crash": True, "names": True, "startup": True, "notifyJoin": True})
    call("auto" + server, {"crash": True, "names": True, "startup": True})
    saved = call("auto" + server)
    assert saved["notifyJoin"], "leaving a desktop switch out keeps it"
    assert saved["webhook"] is True and saved["startup"] and "good-token" not in json.dumps([saved, call("servers"), call("state" + server)])
    call("auto" + server, {"crash": True, "names": True, "startup": False})
    assert not call("auto" + server)["startup"] and call("auto" + server)["webhook"], "leaving the link out keeps it"
    entry = next(s for s in call("servers") if s["id"] in server)
    call("servers", {k: entry[k] for k in ("id", "dir", "config", "profile", "args")})
    assert call("auto" + server)["crash"], "editing a server keeps its automation"

    time.sleep(6)
    call("start" + server, {})
    until("Discord hears about the start", lambda: said("**Stand-in** started."))
    run_log("logs_2026-01-02_10-00-00", "10:00:00.000 NETWORK      : ### Connecting player: connectionID=1, Name=Al_\n",
            "\n-----\nold\n\n-----\n01.01 2026 10:00:00\nCan't compile \"Game\"!\nRuntime mode\n")
    until("Discord hears who joined", lambda: said(r"**Stand-in** joined: Al\_. 1 online."))
    for n in (1, 2):
        old = pid()
        kill()
        until(f"starts again after crash {n}", lambda: state()["running"] and pid() != old, 25)
        time.sleep(6)
    crash = next(p for p in posts if "crashed." in p)
    assert "Starting it again." in crash and "Can't compile" in crash and "old" not in crash, crash
    kill()
    until("gives up after 3 crashes", lambda: "stays off" in state()["note"], 25)
    assert not state()["running"]

    posts.clear()
    # Commander takes up to 5 seconds to notice a new plan, so don't plan for a minute that is about to begin.
    soon = datetime.datetime.now() + datetime.timedelta(seconds=80)
    call("auto" + server, {"crash": True, "whenEmpty": True, "times": [soon.strftime("%H:%M")]})
    call("start" + server, {})
    until("server runs for its planned restart", lambda: state()["running"])
    old = pid()
    time.sleep(1.2)
    joined = "10:00:00.000 NETWORK      : ### Connecting player: connectionID=1, Name=Al\n"
    run_log("logs_2026-01-03_09-00-00", joined)
    time.sleep(max(0, (soon.replace(second=0) - datetime.datetime.now()).total_seconds()) + 13)
    assert pid() == old, "a planned restart waits for the players"
    (logs / "logs_2026-01-03_09-00-00/console.log").write_text(joined + "10:05:00.000 NETWORK      : Player disconnected: connectionID=1\n")
    until("restarts as planned once nobody plays", lambda: said("restarted as planned") and pid() != old, 30)

    time.sleep(6)
    run_log("logs_2026-01-03_10-00-00", "x\n10:00:00.000  RPL          : Replication finished.\n")
    kill()
    until("a normal end is not a crash", lambda: said("stopped."), 25)
    call("start" + server, {})
    time.sleep(6)
    call("stop" + server, {})
    time.sleep(12)
    assert not state()["running"], "a server that someone stopped stays off"
    call("auto" + server, {"webhook": ""})
    assert call("auto" + server)["webhook"] is False
    shutil.rmtree(logs)
    print("ok: automation", flush=True)


def looks_after():
    """Mods that crash the server, taking turns with scenarios, Arma updates, save backups, and who may be a server."""
    hook = f"http://127.0.0.1:{HUB}/api/webhooks/1/good-token"
    on_disk = lambda: json.loads(config.read_bytes())["game"]
    good = folder / "panel-good-mods.json"

    def downloaded(letter, version):
        addon = folder / f"profile/addons/Mod_{letter * 16}"
        addon.mkdir(parents=True, exist_ok=True)
        (addon / "ServerData.json").write_text(json.dumps({"id": letter * 16, "revision": {"version": version}}), encoding="utf-8-sig")

    call("stop" + server, {})
    until("server stopped before the new automation", lambda: not state()["running"])
    downloaded("A", "1.0.0")
    downloaded("B", "1.0.0")
    call("auto" + server, {"safeMods": True, "webhook": hook})
    call("start" + server, {})
    until("a good run is remembered", lambda: json.loads(good.read_text()) == {"A" * 16: "1.0.0", "B" * 16: "1.0.0"}, 30)
    time.sleep(1)
    call("mods" + server, {"rev": call("mods" + server)["rev"], "changes": [{"modId": "A" * 16, "on": True, "version": "2.0.0"}]})
    downloaded("A", "2.0.0")
    posts.clear()
    call("restart" + server, {})
    old = pid()
    kill()
    until("goes back to the mods that worked", lambda: state()["running"] and pid() != old and on_disk()["mods"][0]["version"] == "1.0.0", 25)
    until("says which mods", lambda: said("Mod A 2.0.0 → 1.0.0"))
    assert "went back" in state()["note"], state()
    downloaded("A", "1.0.0")
    old = pid()
    kill()
    time.sleep(12)
    assert not state()["running"], "with the good mods it is a normal crash"

    turns = ["{ECC61978EDCC2B5A}Missions/23_Campaign.conf", "{59AD59368755F41A}Missions/21_GM_Eden.conf"]
    call("auto" + server, {"rotation": turns}, fails="Add a time")
    posts.clear()
    soon = datetime.datetime.now() + datetime.timedelta(seconds=80)
    call("auto" + server, {"times": [soon.strftime("%H:%M")], "rotation": turns, "armaUpdate": True, "safeMods": False})
    call("start" + server, {})
    until("server runs for its update", lambda: state()["running"])
    old, backups = pid(), len(call("backups" + server)["backups"])
    until("updates and takes the next scenario", lambda: said("restarted as planned. Now playing: ") and pid() != old, 120)
    assert on_disk()["scenarioId"] == turns[0] and len(call("backups" + server)["backups"]) == backups
    assert "up to date" in call("job")["text"] and not said("crashed") and not said("stopped"), (call("job"), posts)

    save = folder / "profile/profile/.save/game/21-GM-Eden/playthrough000/savepoint001"
    save.mkdir(parents=True)
    (save / "meta-info.json").write_text(json.dumps({"m_Id": GREG, "m_iSavedAtUnix": 1795026385, "m_sMissionResource": turns[1]}))
    automatic = lambda: sum(b["auto"] for b in call("saves" + server)["backups"])
    call("auto" + server, {"times": [], "rotation": [], "armaUpdate": False, "backupSaves": True})
    until("saves are backed up by themselves", lambda: automatic() == 1, 30)
    time.sleep(11)
    assert automatic() == 1, "the same save only once"

    checks = {c["title"]: c["state"] for c in call("join" + server)["checks"]}
    assert checks["The server is running"] == "ok" and checks["The server doesn't listen for players"] == "bad", checks
    call("stop" + server, {})
    until("server stopped again", lambda: not state()["running"])
    if INSTALL and not WINDOWS:
        fake = pathlib.Path("/tmp/ArmaReforgerServer-fake")
        shutil.copy(folder / "ArmaReforgerServer", fake)
        fake.chmod(0o755)
        stranger = subprocess.Popen(["sudo", "-u", "nobody", str(fake), "-config", str(config)], cwd="/tmp", stderr=subprocess.DEVNULL)
        time.sleep(3)
        there_is_one = subprocess.run(["pgrep", "-u", "nobody", "-f", "ArmaReforgerServer-fake"]).returncode == 0
        assert there_is_one and not state()["running"], "another user's program is not our server"
        subprocess.run(["sudo", "pkill", "-u", "nobody", "-f", "ArmaReforgerServer-fake"])
        stranger.wait()
        print("ok: a stranger's program doesn't count", flush=True)
    call("auto" + server, {"webhook": "", "backupSaves": False})
    for left in ("profile/profile", "profile/addons", "profile/commander-saves"):
        shutil.rmtree(folder / left, ignore_errors=True)
    good.unlink()
    config.write_bytes(original)
    call("start" + server, {})
    until("server runs after the new automation", lambda: state()["running"])
    print("ok: looks after the server", flush=True)


def app_mode():
    """The port only takes "show the window". (Builds for this test also answer /api there.)"""
    app = subprocess.Popen([program, "--port", str(PORT), "--background"], env=quiet, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        until("app starts", lambda: call("update")["current"] == "0.0.1")
        url = f"http://127.0.0.1:{PORT}/"
        assert urllib.request.urlopen(url).read().startswith(b"Commander is now an app")
        for path in ("show", "api/quit"):
            for headers in ({}, {"Origin": "https://evil.example", "Content-Type": "application/json"}):
                try:
                    urllib.request.urlopen(urllib.request.Request(url + path, b"{}", headers))
                    raise AssertionError("a website must not reach the app")
                except urllib.error.HTTPError as e:
                    assert e.code == 403, e.code
        again = subprocess.run([program, "--port", str(PORT)], env=quiet, capture_output=True, timeout=30)
        assert again.returncode == 0 and app.poll() is None, (again, app.poll())
        time.sleep(1)
        assert app.poll() is None, "a background Commander goes on without a window"
    finally:
        app.kill(); app.wait()
    if not WINDOWS:  # Windows shows a message box, which waits for a click
        alone = subprocess.run([program, "--port", str(PORT)], env=quiet, capture_output=True, text=True, timeout=30)
        assert alone.returncode == 1 and "#cloud-servers" in alone.stderr, alone
    # Someone who still uses the page is told what replaces it. What the page of 1.0.1 asks after "Update" lets it reload onto "/".
    old = subprocess.Popen([program, "--web", "--port", str(PORT), "--restarted"], env=quiet, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        until("--web still answers", lambda: call("update")["current"] == "0.0.1")
        for path, body in {"servers": None, "state": None, "start": {}, "quit": {}, "update": {}}.items():
            call(path, body, fails="commander-server replaces it")
        assert b"install-server" in urllib.request.urlopen(url).read()
    finally:
        old.kill(); old.wait()
    print("ok: app without a display", flush=True)


class Cloud:
    """A machine with commander-server, reached through the same connection as over the internet."""

    def __init__(self):
        self.dir = tmp / "cloud"
        self.home = self.dir / "home"
        self.home.mkdir(parents=True)
        self.env = dict(quiet, HOME=str(self.home), USERPROFILE=str(self.home), XDG_CONFIG_HOME=str(self.home), APPDATA=str(self.home))
        self.program = self.dir / f"commander-server{EXE}"
        self.process = None
        first = built("commander-server", "0.0.1")
        if not INSTALL:
            shutil.copy(first, self.program)
            self.process = subprocess.Popen([self.program, "--port", str(CLOUD_PORT)], env=self.env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            until("commander-server listens", lambda: socket.create_connection(("127.0.0.1", CLOUD_PORT), 1).close() is None)
        elif WINDOWS:
            self.program = pathlib.Path(os.environ["ProgramFiles"], "commander-server/commander-server.cmd")
            out = subprocess.run(["powershell", "-ExecutionPolicy", "Bypass", "-File", ROOT / "install-server.ps1"], env=dict(os.environ, COMMANDER_SERVER_FILE=str(first)), capture_output=True, text=True)
            assert out.returncode == 0 and "CMDR-" in out.stdout, out
            who = subprocess.run(["powershell", "-c", "(Get-Process commander-server -IncludeUserName).UserName"], capture_output=True, text=True).stdout.strip()
            assert who.upper().endswith("LOCAL SERVICE"), f"must not run as administrator: {who}"
        else:
            shutil.copy(first, "/tmp/commander-server-test")  # our own folder is closed to other users
            with open(ROOT / "install-server.sh") as script:  # the way "curl | sh" gives it, as a normal user with sudo
                out = subprocess.run(["sh"], env=dict(os.environ, COMMANDER_SERVER_FILE="/tmp/commander-server-test"), stdin=script, capture_output=True, text=True)
            assert out.returncode == 0 and "CMDR-" in out.stdout, out
            who = subprocess.run(["ps", "-o", "user=", "-C", "commander-server"], capture_output=True, text=True).stdout.split()
            assert who == ["commander"], f"must not run as root: {who}"

    def code(self):
        if INSTALL and not WINDOWS:
            command, env = ["sudo", "commander-server"], None
        else:
            command, env = [self.program], None if INSTALL else self.env
        out = subprocess.run([*command, "code", "--address", "127.0.0.1"], env=env, capture_output=True, text=True)
        assert out.returncode == 0 and "isn't running" not in out.stdout, out
        return next(line for line in out.stdout.splitlines() if line.startswith("CMDR-"))

    def restart(self):
        """The machine's own way to restart it. Arma servers have to survive that too."""
        if INSTALL and WINDOWS:
            subprocess.run(["taskkill", "/F", "/IM", "commander-server.exe"], check=True, capture_output=True)
            subprocess.run(["schtasks", "/Run", "/TN", "commander-server"], check=True, capture_output=True)
        elif INSTALL:
            subprocess.run(["sudo", "systemctl", "restart", "commander-server"], check=True)

    def end(self):
        if INSTALL and WINDOWS:
            subprocess.run(["schtasks", "/Delete", "/F", "/TN", "commander-server"], capture_output=True)
            subprocess.run(["taskkill", "/F", "/IM", "commander-server.exe"], capture_output=True)
        elif INSTALL:
            subprocess.run(["sudo", "systemctl", "disable", "--now", "commander-server"], capture_output=True)
        elif self.process and WINDOWS:  # after an update it is another process
            subprocess.run(["powershell", "-c", f"Get-Process commander-server | Where-Object Path -eq '{self.program}' | Stop-Process -Force"], capture_output=True)
        elif self.process:
            self.process.kill()


def cloud_servers():
    """Everything between Commander, commander-server and a helper's Commander. The app is up to date, commander-server isn't."""
    global cloud, there
    cloud = Cloud()
    # A server with everything that has to come along.
    scenario = "{59AD59368755F41A}Missions/21_GM_Eden.conf"
    config.write_text(json.dumps({"bindAddress": "192.168.1.5", "bindPort": 2050, "publicAddress": "198.51.100.1",
                                  "game": {"name": "Movable", "password": "hunter22", "scenarioId": scenario, "mods": mods}}))
    save = folder / "profile/profile/.save/game/59AD59368755F41A-21-GM-Eden/playthrough000/savepoint007"
    save.mkdir(parents=True)
    (save / "world.blob").write_bytes(os.urandom(1_300_000))  # several pieces
    (save / "empty.blob").write_bytes(b"")
    (save / "meta-info.json").write_text(json.dumps({"m_Id": "af3289fd-6aa5-4cb4-8fbd-3d56aa28b801", "m_iSavedAtUnix": 1795026385, "m_sMissionResource": scenario}))
    rev = lambda: call("mods" + server)["rev"]
    call("presets" + server, {"rev": rev(), "action": "save", "name": "Evening"})
    call("mods" + server, {"rev": rev(), "changes": [{"modId": "B" * 16, "on": False}]})
    before = config.read_bytes()

    code = cloud.code()
    call("machines", {"action": "pair", "code": "CMDR-hello"}, fails="not a whole code")
    m = call("machines", {"action": "pair", "code": code})["id"]
    call("machines", {"action": "pair", "code": code}, fails="code")
    def machine():
        call("servers")  # this is what asks the other computers, like the window does
        return next(x for x in call("machines")["machines"] if x["id"] == m)

    until("commander-server is connected", lambda: machine()["owner"] and machine()["version"] == "0.0.1" and machine()["program"] == "commander-server")
    job = lambda: call(f"job?machine={m}")
    print("ok: paired with a code", flush=True)

    call("start" + server, {})
    until("the server at home runs", lambda: state()["running"])
    call("move" + server, {"machine": m}, fails="Stop the server first")
    call("stop" + server, {})
    until("the server at home stopped", lambda: not state()["running"])
    call("move" + server, {"machine": m})
    until("the server is copied", lambda: not call("machines")["moving"]["running"], 30)
    assert not call("machines")["moving"].get("error"), call("machines")
    until("the cloud machine installed it", lambda: not job()["running"] and (job()["server"] or job()["error"]), 120)
    assert not job()["error"], job()
    there = f"?server={m}@{job()['server']}"
    status = lambda: call("state" + there)
    mod_list = lambda where: [(x["modId"], x["on"]) for x in call("mods" + where)["mods"]]
    assert mod_list(there) == mod_list(server) and ("B" * 16, False) in mod_list(there), (mod_list(there), mod_list(server))
    assert call("settings" + there)["password"] is True
    assert [x["name"] for x in call("presets" + there)["presets"] if x["name"] == "Evening"], call("presets" + there)
    assert [x["time"] for x in call("saves" + there)["saves"]] == [1795026385]
    assert status()["name"] == "Movable" and status()["port"] == 2001, status()
    assert config.read_bytes() == before and (save / "world.blob").exists(), "the server at home stays as it is"
    if not INSTALL:
        copy = next(cloud.home.rglob("world.blob"))
        assert copy.read_bytes() == (save / "world.blob").read_bytes() and copy.with_name("empty.blob").exists()
    print("ok: moved to the cloud", flush=True)

    call("start" + there, {})
    until("the cloud server runs", lambda: status()["running"])
    assert not state()["running"], "only the one in the cloud"
    until("its graphs arrive", lambda: [p[1:] for p in call("stats" + there)["points"]] == [[60.0, 2, 0]])
    call("job/update" + there, {}, fails="Stop the server first")
    call("mods" + there, {"rev": call("mods" + there)["rev"], "changes": [{"modId": "B" * 16, "on": True}]})
    assert ("B" * 16, True) in mod_list(there), mod_list(there)

    # A helper with their own Commander.
    (tmp / "greg").mkdir()
    theirs = dict(quiet, HOME=str(tmp / "greg"), USERPROFILE=str(tmp / "greg"), XDG_CONFIG_HOME=str(tmp / "greg"), APPDATA=str(tmp / "greg"))
    greg = subprocess.Popen([built("commander", "9.9.9"), "--port", str(GREGS_PORT), "--background"], env=theirs, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    his = lambda path, body=None, **kw: call(path, body, port=GREGS_PORT, **kw)
    try:
        invite = {"action": "invite", "name": "Greg", "address": "127.0.0.1", "servers": [there.split("@")[1]], "rights": ["see", "power"]}
        code = call(f"helpers?machine={m}", invite)["code"]
        until("the helper's Commander starts", lambda: his("servers") == [])
        g = his("machines", {"action": "pair", "code": code})["id"]
        until("the helper sees the server", lambda: [s["name"] for s in his("servers")] == ["Movable"])
        shared = f"?server={g}@{there.split('@')[1]}"
        assert "hunter22" not in json.dumps([his(p + shared) for p in ("state", "stats")]) and str(folder) not in json.dumps(his("servers"))
        for path, body in {"mods": None, "settings": None, "saves": None, "auto": None, "admin": {"action": "players"}, "job/update": {}}.items():
            his(path + shared, body, fails="not allowed")
        for path, body in {"helpers": None, "job": None, "servers": {"dir": "/"}, "update": {}, "job/install": {"dir": "/tmp/x", "name": "x"}}.items():
            his(f"{path}?machine={g}", body, fails="not allowed")
        his("stop" + shared, {})
        until("the helper stopped the server", lambda: not status()["running"])
        his("start" + shared, {})
        until("the helper started the server", lambda: status()["running"])
        helpers = call(f"helpers?machine={m}")
        did = [a["what"] for a in helpers["activity"] if a["who"] == "Greg"]
        assert len(did) >= 3, did
        call(f"helpers?machine={m}", {"action": "remove", "id": next(h["id"] for h in helpers["helpers"] if h["name"] == "Greg")})
        his("stop" + shared, {}, fails="")
        time.sleep(1)
        assert status()["running"], "a removed helper can't do anything"
        print("ok: helper", flush=True)
    finally:
        greg.kill(); greg.wait()

    time.sleep(2)
    up = status()["uptime"]
    assert up >= 2
    call(f"update?machine={m}", {})
    until("commander-server updated itself", lambda: machine()["version"] == "9.9.9" and not machine()["trouble"], 40)
    assert status()["running"] and status()["uptime"] > up, "an update must not stop the Arma server"
    if INSTALL:
        time.sleep(3)
        cloud.restart()
        until("commander-server comes back", lambda: call("machines", {"action": "retry", "id": m}) and not machine()["trouble"], 40)
        assert status()["running"] and status()["uptime"] > up, "a restart must not stop the Arma server"
    call("stop" + there, {})
    until("the cloud server stopped", lambda: not status()["running"])
    call("machines", {"action": "forget", "id": m})
    assert call("machines")["machines"] == [] and len(call("servers")) == 1
    there = ""
    config.write_bytes(original)
    print("ok: cloud servers", flush=True)


folder = tmp / "my server"
(folder / "profile").mkdir(parents=True)
(tmp / "stand_in.rs").write_text(STAND_IN)
subprocess.run(["rustc", "-o", folder / f"ArmaReforgerServer{EXE}", tmp / "stand_in.rs"], check=True)
config = folder / "config.json"
mods = [{"modId": c * 16, "name": "Mod " + c, "version": "1.0.0"} for c in "ABC"]
original = json.dumps({"game": {"name": "Stand-in", "maxPlayers": 4, "mods": mods}}, indent=4).encode()
config.write_bytes(original)

home = dict(os.environ, HOME=str(tmp / "home"), USERPROFILE=str(tmp / "home"), XDG_CONFIG_HOME=str(tmp / "home"), APPDATA=str(tmp / "home"))
(tmp / "home").mkdir()
# No display and no D-Bus, so nothing shows up on this desktop.
quiet = {k: v for k, v in home.items() if k not in ("DISPLAY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET")}
quiet["DBUS_SESSION_BUS_ADDRESS"] = "unix:path=" + str(tmp / "no bus")
app_mode()
subprocess.Popen([program, "--background", "--port", str(PORT)], env=quiet, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
server = there = ""
cloud = None
try:
    until("starts with an empty list", lambda: call("servers") == [])
    call("servers", {"dir": str(tmp)}, fails="There is no ArmaReforgerServer")
    server = "?server=" + call("servers", {"dir": f'"{folder}"'})["id"]
    state = lambda: call("state" + server)
    assert not state()["running"]

    lan_game()

    call("start" + server, {})
    until("server runs", lambda: state()["running"])
    assert not state()["needsRestart"] and state()["memoryMb"] is not None and state()["uptime"] < 60
    call("start" + server, {}, fails="already running")
    until("speed figures are read", lambda: [p[1:] for p in call("stats" + server)["points"]] == [[60.0, 2, 0]])

    time.sleep(2.5)
    change = {"rev": call("mods" + server)["rev"], "changes": [{"modId": "B" * 16, "on": False}]}
    call("mods" + server, change)
    assert [m["on"] for m in call("mods" + server)["mods"]] == [True, True, False] and state()["needsRestart"]
    call("mods" + server, change, fails="changed since")
    backups = call("backups" + server)
    assert abs(backups["backups"][0]["time"] - time.time()) < 30, "a backup must carry the time it was made"
    call("restore" + server, {"rev": backups["rev"], "name": backups["backups"][0]["name"]})
    assert config.read_bytes() == original
    print("ok: mods, backup and undo", flush=True)
    rev = call("mods" + server)["rev"]
    shared = json.dumps({"mods": [mods[2] | {"version": "2.0"}, {"modId": "d" * 16, "name": "New"}]})[1:-1] + ","
    seen = call("mods/import" + server, {"rev": rev, "text": shared})
    assert seen["changes"] == {"on": ["New"], "off": ["Mod A", "Mod B"], "versions": 1, "settings": False} and config.read_bytes() == original, seen
    call("mods/import" + server, {"rev": rev, "text": "hello"}, fails="not a mod list")
    call("mods/import" + server, {"rev": rev, "text": shared, "apply": True})
    assert [m["modId"][0] for m in call("mods" + server)["mods"] if m["on"]] == ["C", "D"]
    backups = call("backups" + server)
    call("restore" + server, {"rev": backups["rev"], "name": backups["backups"][0]["name"]})
    assert config.read_bytes() == original
    print("ok: shared mod list", flush=True)

    path, guid = b"Missions/GM_Test.conf", 0x1A07351573BDF963
    files = b"FORM" + struct.pack("<I", len(path) + 1) + path + b"\0" + b"\6\0\0\0\0\0" + struct.pack("<Q", guid)
    for addon in ("addons/data", "profile/addons/ModA_" + "A" * 16, "profile/addons/Other_" + "E" * 16):
        (folder / addon).mkdir(parents=True)
        (folder / addon / "resourceDatabase.rdb").write_bytes(files)
    groups = call("scenarios" + server)
    scenario = {"name": "Game Master Test", "id": "{1A07351573BDF963}" + path.decode()}
    assert groups[:2] == [{"name": n, "scenarios": [scenario]} for n in ("Arma Reforger", "Mod A")] and "Other" not in str(groups), groups
    rev = lambda: call("settings" + server)["rev"]
    call("presets" + server, {"rev": rev(), "action": "save", "name": "Before"})
    call("settings" + server, {"rev": rev(), "set": {"maxPlayers": 500}}, fails="from 1 to 128")
    call("settings" + server, {"rev": rev(), "set": {"scenarioId": scenario["id"], "password": "hunter22", "maxPlayers": 9}})
    assert call("settings" + server)["password"] is True and "hunter22" not in str([call(p + server) for p in ("settings", "state", "presets", "backups")])
    assert state()["scenario"] == "Game Master Test" and state()["maxPlayers"] == 9
    call("presets" + server, {"rev": rev(), "action": "use", "name": "No mods"})
    assert json.loads(config.read_bytes())["game"]["mods"] == []
    call("presets" + server, {"rev": rev(), "action": "use", "name": "Before"})
    assert json.loads(config.read_bytes())["game"]["mods"] == mods
    config.write_bytes(original)
    print("ok: settings, scenarios and presets", flush=True)

    call("stop" + server, {})
    until("server stopped before the automation test", lambda: not state()["running"])
    save_games()
    automation()
    call("start" + server, {})
    install()
    looks_after()
    call("restart" + server, {})
    until("server restarted", lambda: state()["running"] and state()["uptime"] < 10)

    assert call("update")["update"]["version"] == "9.9.9"
    call("update", {}, fails="damaged")
    assert call("update")["current"] == "0.0.1"
    damaged = False
    call("update", {}, fails="isn't signed")
    assert call("update")["current"] == "0.0.1"
    signer = "maker"
    call("update", {})
    until("updated itself", lambda: call("update")["current"] == "9.9.9")
    assert state()["running"], "an update must not stop the server"

    call("stop" + server, {})
    until("server stopped", lambda: not state()["running"])
    call("start" + server, {})
    until("server runs again", lambda: state()["running"])
    call("kill" + server, {})
    until("server force stopped", lambda: not state()["running"])
    call("stop" + server, {}, fails="not running")
    cloud_servers()
    leftovers = [f.name for f in tmp.glob("commander-*")]
    assert leftovers in ([], ["commander-old.exe"]), leftovers
    print("all good")
finally:
    for path in (*(["kill" + there] if there else []), "kill" + server, "quit"):
        try:
            call(path, {})
        except Exception:
            pass
    if cloud:
        cloud.end()
    time.sleep(1.5)
    shutil.rmtree(tmp, ignore_errors=True)
