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
    password = secrets.token_hex(24)
    credential = folder / "test-password"
    credential.touch(mode=0o600)
    credential.write_text(password)
    workspace = folder / "board.json"
    server = subprocess.Popen(
        [executable, "serve", "--demo", "--port", "0", "--password-file",
         credential, "--workspace", workspace],
        stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True,
    )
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
        login = subprocess.Popen(
            args + ["login"], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True
        )
        try:
            assert origin + "/cli" in login.stderr.readline()
            pairing = re.search(r"Enter ([A-Z2-9]{4}-[A-Z2-9]{4}) ", login.stderr.readline())
            assert pairing
            post("/api/cli/approve", {"code": pairing.group(1)}, user)
            assert login.wait(timeout=12) == 0
        finally:
            if login.poll() is None:
                login.terminate()
                login.wait(timeout=5)
        if os.name == "posix":
            assert session.stat().st_mode & 0o777 == 0o600

        def cli(*command):
            result = subprocess.run(args + ["--json", *command], capture_output=True,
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
        subprocess.run(args + ["logout"], check=True, timeout=10, capture_output=True)
        assert not session.exists()
    finally:
        server.terminate()
        server.wait(timeout=5)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        smoke(Path(sys.argv[1]).resolve(), Path(temp))
    print("Loopback CLI smoke test passed")
