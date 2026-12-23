#!/usr/bin/env python3
"""Runs the real program against a stand-in server, a stand-in game that hosts, and a pretend GitHub, on Linux and Windows.
No Arma server or game is started. Usage: python3 tests/e2e.py"""
import hashlib, http.server, json, os, pathlib, platform, shutil, socket, struct, subprocess, sys, tempfile, threading, time, zlib
import urllib.error, urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
WINDOWS = os.name == "nt"
EXE = ".exe" if WINDOWS else ""
PORT, HUB = 8798, 8797
STAND_IN = "fn main() { loop { std::thread::sleep(std::time::Duration::from_secs(1)) } }"
tmp = pathlib.Path(tempfile.mkdtemp(prefix="commander e2e "))  # the space is on purpose
PROTON = tmp / "compatdata"
DOCUMENTS = tmp / "Documents" if WINDOWS else PROTON / "pfx/drive_c/users/steamuser/Documents"
GREG = "01234567-89ab-cdef-0123-456789abcdef"


def build(version):
    env = dict(os.environ, COMMANDER_TEST_VERSION=version, COMMANDER_TEST_GITHUB=f"http://127.0.0.1:{HUB}",
               COMMANDER_TEST_DOCUMENTS=str(DOCUMENTS))
    subprocess.run(["cargo", "build", "--release", "--target-dir", ROOT / "target/e2e"], cwd=ROOT, env=env, check=True)
    out = tmp / f"built-{version}{EXE}"
    shutil.copy(ROOT / f"target/e2e/release/commander{EXE}", out)
    return out


def call(path, body=None, fails=None):
    headers = {"Content-Type": "application/json", "Origin": f"http://127.0.0.1:{PORT}"} if body is not None else {}
    req = urllib.request.Request(f"http://127.0.0.1:{PORT}/api/{path}", None if body is None else json.dumps(body).encode(), headers)
    try:
        answer = json.load(urllib.request.urlopen(req, timeout=70))
    except urllib.error.HTTPError as e:
        message = json.load(e)["error"]
        assert fails and fails in message, message
        return message
    assert not fails, f"{path} should have failed"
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


new = build("9.9.9")
program = tmp / f"commander{EXE}"
shutil.copy(build("0.0.1"), program)
damaged = True


class Hub(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        data = new.read_bytes()
        if "/repos/" in self.path:
            arch = {"AMD64": "x86_64", "arm64": "aarch64"}.get(platform.machine(), platform.machine())
            name = f"commander-{'windows' if WINDOWS else 'linux'}-{arch}{EXE}"
            digest = "sha256:" + ("0" * 64 if damaged else hashlib.sha256(data).hexdigest())
            url = f"http://127.0.0.1:{HUB}/GhostfazeRel/commander/releases/download/v9.9.9/{name}"
            release = {"tag_name": "v9.9.9", "draft": False, "prerelease": False, "body": "Notes"}
            data = json.dumps([release | {"assets": [{"name": name, "digest": digest, "browser_download_url": url}]}]).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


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
    playing = subprocess.Popen([game], env=dict(os.environ, STEAM_COMPAT_DATA_PATH=str(PROTON)))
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
        assert "Starting RPL server" in call("log" + lan)["tail"] and password not in call("log" + lan)["tail"]
        for path, body in {"start": {}, "stop": {}, "kill": {}, "restart": {}, "mods": {}, "mods/add": {}, "updates": {}, "restore": {}, "admin/enable": {}}.items():
            call(path + lan, body, fails="only works on dedicated servers")
        for path in ("mods", "backups"):
            call(path + lan, fails="only works on dedicated servers")
        call("admin" + lan, {"action": "players"}, fails="add the line there to Steam")
        commands = []
        threading.Thread(target=game_admin, args=(password, commands), daemon=True).start()
        time.sleep(0.3)
        assert call("admin" + lan, {"action": "players"})["players"] == [{"uid": GREG, "name": "Greg"}]
        call("admin" + lan, {"action": "kick", "uid": GREG})
        assert commands[-1] == "kick 7", commands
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
# --restarted: don't open a browser
subprocess.Popen([program, "--port", str(PORT), "--restarted"], env=home, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
server = ""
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

    call("restart" + server, {})
    until("server restarted", lambda: state()["running"] and state()["uptime"] < 10)

    assert call("update")["update"]["version"] == "9.9.9"
    call("update", {}, fails="damaged")
    assert call("update")["current"] == "0.0.1"
    damaged = False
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
    leftovers = [f.name for f in tmp.glob("commander-*")]
    assert leftovers in ([], ["commander-old.exe"]), leftovers
    print("all good")
finally:
    for path in ("kill" + server, "quit"):
        try:
            call(path, {})
        except Exception:
            pass
    time.sleep(1.5)
    shutil.rmtree(tmp, ignore_errors=True)
