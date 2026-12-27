#!/usr/bin/env python3
"""Exercise the public CLI against an ephemeral, loopback-only demo instance."""
from http.client import HTTPConnection
from pathlib import Path
import json
import os
import re
import secrets
import subprocess
import sys
import tempfile


def smoke(executable: Path, folder: Path) -> None:
    env = {k: v for k, v in os.environ.items() if not k.startswith("XERO_OPS_")}
    password = secrets.token_hex(24)
    credential = folder / "test-password"
    credential.touch(mode=0o600)
    credential.write_text(password)
    workspace = folder / "board.json"

    def start_server(port):
        return subprocess.Popen(
            [executable, "serve", "--demo", "--port", str(port), "--password-file",
             credential, "--workspace", workspace],
            stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True,
        )

    server = start_server(0)
    try:
        line = server.stderr.readline().strip()
        assert line.startswith("Xero Ops listening at 127.0.0.1:"), line
        address = line.split()[-1]
        origin = "http://" + address

        def post(path, body, cookie=None):
            conn = HTTPConnection(address, timeout=5)
            headers = {"Origin": origin, "Content-Type": "application/json"}
            if cookie:
                headers["Cookie"] = cookie
            conn.request("POST", path, json.dumps(body), headers)
            response = conn.getresponse()
            response.read()
            conn.close()
            assert response.status == 204, response.status
            return response.getheader("Set-Cookie", "").split(";")[0]

        user = post("/api/login", {"username": "ops", "password": password})
        session = folder / "cli-session"
        args = [executable, "--server", origin, "--session-file", session]

        def pair(remember=False):
            flags = ["--remember", "--device", "smoke test"] if remember else []
            login = subprocess.Popen(
                args + ["login", *flags], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env
            )
            try:
                assert origin + "/cli" in login.stderr.readline()
                pairing = re.search(r"Enter ([A-Z2-9]{4}-[A-Z2-9]{4}) ", login.stderr.readline())
                assert pairing
                body = {"code": pairing.group(1)}
                if remember:
                    body["remember"] = True
                post("/api/cli/approve", body, user)
                assert login.wait(timeout=12) == 0
            finally:
                if login.poll() is None:
                    login.terminate()
                    login.wait(timeout=5)
            if os.name == "posix":
                assert session.stat().st_mode & 0o777 == 0o600

        pair()

        def cli(*command):
            result = subprocess.run(args + ["--json", *command], capture_output=True, env=env,
                                    text=True, timeout=10, check=True)
            return json.loads(result.stdout)

        assert cli("whoami")["cli"]
        assert cli("board")["demo"]
        start = cli("project", "add", "Test plan")
        document = folder / "plan.md"
        document.write_text("- [ ] Task\n- [x] Already done\n- [ ] [milestone] Review\n")
        preview = cli("plan", "import", "Test plan", document)
        assert len(preview) == 2 and preview[1]["milestone"]
        assert cli("plan", "export") == start
        updated = cli("plan", "import", "Test plan", document, "--apply",
                      "--revision", str(start["revision"]))
        assert updated["revision"] == start["revision"] + 1
        assert len(cli("plan", "list", "Test plan")) == 2
        assert json.loads(workspace.read_text()) == updated
        subprocess.run(args + ["logout"], check=True, timeout=10, capture_output=True, env=env)
        assert not session.exists()

        # This pairing explicitly opts in on both ends. Verify that the local
        # default and the server-side device survive a real process restart.
        pair(remember=True)
        args = [executable, "--session-file", session]
        assert cli("use", "local")["default_space"] == "local"
        profile = cli("current")
        assert profile["server"] == origin and profile["space"] == "local"
        assert profile["device"]["name"] == "smoke test"
        assert 29 * 86400 < profile["expires_in"] <= 30 * 86400
        post("/api/logout", {}, user)
        assert cli("whoami")["device"] == profile["device"]
        registry = folder / "board.json.devices.json"
        if os.name == "posix":
            assert registry.stat().st_mode & 0o777 == 0o600
        server.terminate()
        server.wait(timeout=5)
        server = start_server(address.rsplit(":", 1)[1])
        assert server.stderr.readline().strip().endswith(address)
        assert cli("current")["default_space"] == "local"
        assert cli("plan", "export") == updated
        assert cli("use", "--clear")["default_space"] is None
        subprocess.run(args + ["logout"], check=True, timeout=10, capture_output=True, env=env)
        assert not session.exists() and json.loads(registry.read_text())["devices"] == []
    finally:
        server.terminate()
        server.wait(timeout=5)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        smoke(Path(sys.argv[1]).resolve(), Path(temp))
    print("Loopback CLI smoke test passed")
