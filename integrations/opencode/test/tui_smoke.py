"""Verify the native OpenCode dialog with an isolated service and no OS timers."""

import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import tempfile
import time


plugin = Path(__file__).resolve().parents[1]
repo = plugin.parents[1]
schedx = Path(os.environ.get("SCHEDX_TEST_BINARY", repo / "target/debug/schedx")).resolve()
opencode = shutil.which("opencode")
tmux_path = shutil.which("tmux")
if not opencode or not tmux_path or not schedx.is_file():
    raise SystemExit("Install OpenCode and tmux, and build SchedX with cargo build --locked.")

with tempfile.TemporaryDirectory(prefix="sx-", dir=os.environ.get("SCHEDX_TEST_TMP")) as temp:
    root = Path(temp)
    project = root / "project"
    project.mkdir()
    package = root / "plugin"
    shutil.copytree(plugin / "src", package / "src")
    for metadata in ("package.json", "tsconfig.json"):
        shutil.copy2(plugin / metadata, package / metadata)
    env = {
        "PATH": os.environ["PATH"],
        "HOME": temp,
        "LANG": "en_US.UTF-8",
        "TERM": "xterm-256color",
        "XDG_CONFIG_HOME": str(root / "config"),
        "XDG_DATA_HOME": str(root / "data"),
        "XDG_CACHE_HOME": str(root / "cache"),
        "XDG_STATE_HOME": str(root / "state"),
        "SCHEDX_HOME": str(root / "schedx"),
        "SCHEDX_BACKEND": "none",
        "OPENCODE_CLI_CONFIG_CONTENT": json.dumps({"plugins": [{
            "package": str(package),
            "options": {"schedxPath": str(schedx), "opencodePath": opencode},
        }]}),
    }

    def run(*args, check=True):
        return subprocess.run(
            args, cwd=project, env=env, text=True, capture_output=True, check=check, timeout=9,
        )

    def tmux(*args, check=True):
        return run(tmux_path, "-S", root / "t", "-f", "/dev/null", *args, check=check)

    def screen():
        return tmux("capture-pane", "-t", "test:0.0", "-p", check=False).stdout

    def wait_for(fragment):
        end = time.monotonic() + 10
        while time.monotonic() < end:
            page = screen()
            if fragment in page:
                return page
            time.sleep(0.15)
        raise AssertionError(f"Missing {fragment!r} in the terminal:\n{screen()}")

    def key(*keys):
        tmux("send-keys", "-t", "test:0.0", *keys)

    def enter_text(text):
        key("-l", text)
        key("Enter")

    state = run(opencode, "debug", "paths", "state").stdout.strip()
    assert Path(state).is_relative_to(root), "The test must use isolated OpenCode state"
    assert run(opencode, "service", "status").stdout.strip() == "stopped"
    log_path = root / "service.log"
    with log_path.open("w") as log:
        service = subprocess.Popen(
            [opencode, "serve", "--service", "--hostname", "127.0.0.1", "--port", "0"],
            cwd=project, env=env, stdout=log, stderr=log,
        )
        try:
            for attempt in range(25):
                if "http://127.0.0.1:" in run(opencode, "service", "status").stdout:
                    break
                assert service.poll() is None, "Test service exited"
                time.sleep(0.15)
            else:
                raise AssertionError("The test service did not register")
            created = run(opencode, "api", "POST", "/api/session", "--data", json.dumps({
                "title": "SchedX isolated TUI fixture",
                "location": {"directory": str(project)},
            }))
            session = json.loads(created.stdout)["data"]["id"]
            tmux("new-session", "-d", "-x", "116", "-y", "32", "-s", "test", opencode, "--session", session)
            wait_for("SchedX isolated TUI fixture")
            enter_text("/schedules")
            wait_for("Schedules (0)")

            modes = [
                ("Standalone task", "UI standalone fixture", "opencode-standalone"),
                ("Send to this session", "UI session fixture", "opencode-session"),
            ]
            for before, (mode, name, tag) in enumerate(modes):
                enter_text("New schedule")
                wait_for("Schedule an OpenCode task")
                enter_text(mode)
                wait_for("Schedule name")
                enter_text(name)
                wait_for("When should it run?")
                enter_text("in 2h")
                wait_for("Message to queue" if before else "Prompt for the standalone task")
                enter_text("Summarize the test fixture")
                preview = wait_for("Create schedule?")
                if before:
                    assert session in preview, preview
                key("Enter")
                assert name in wait_for(f"Schedules ({before + 1})")
                jobs = json.loads(run(schedx, "list", "--json").stdout)
                job = next(candidate for candidate in jobs if candidate["name"] == name)
                assert tag in job["tags"], job
                action = json.loads(run(schedx, "get", job["id"], "--json").stdout)["action"]
                argv = shlex.split(action["command"])
                assert Path(action["workdir"]).resolve() == project.resolve()
                if before:
                    assert argv[1:4] == ["api", "POST", f"/api/session/{session}/prompt"], argv
                    assert json.loads(argv[-1])["delivery"] == "queue"
                else:
                    assert argv[1:4] == ["run", "--standalone", "--"], argv
                print("Saved from the OpenCode dialog:", mode)

            fail = shutil.which("false")
            assert fail
            broken = json.loads(run(schedx, "add", "in 2h", "--run", fail, "--json").stdout)
            run(schedx, "run", broken["id"], "--json", check=False)
            tmux("respawn-pane", "-k", "-t", "test:0.0", opencode)
            wait_for("SchedX: 1 failed · /schedules")
            print("Home footer reported the failed job.")
        except Exception:
            print(log_path.read_text()[-2500:])
            raise
        finally:
            tmux("kill-server", check=False)
            if service.poll() is None:
                service.terminate()
                try:
                    service.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    service.kill()
                    service.wait(timeout=5)
