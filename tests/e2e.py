#!/usr/bin/env python3
"""Runs the real program against a stand-in server and a pretend GitHub, on Linux and Windows.
No Arma server is started. Usage: python3 tests/e2e.py"""
import hashlib, http.server, json, os, pathlib, platform, shutil, subprocess, sys, tempfile, threading, time
import urllib.error, urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
WINDOWS = os.name == "nt"
EXE = ".exe" if WINDOWS else ""
PORT, HUB = 8798, 8797
STAND_IN = "fn main() { loop { std::thread::sleep(std::time::Duration::from_secs(1)) } }"
tmp = pathlib.Path(tempfile.mkdtemp(prefix="commander e2e "))  # the space is on purpose


def build(version):
    env = dict(os.environ, COMMANDER_TEST_VERSION=version, COMMANDER_TEST_GITHUB=f"http://127.0.0.1:{HUB}")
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
