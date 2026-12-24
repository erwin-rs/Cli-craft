"""End-to-end release check. The child environment has no generator or profile."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

ROOT = Path(__file__).resolve().parents[1]
CRAFT = Path(sys.argv[1]).resolve()
seen = []


class Server(BaseHTTPRequestHandler):
    def respond(self, data, code=200):
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(json.dumps(data).encode())

    def do_GET(self):
        seen.append((self.path, self.headers.get("Authorization")))
        if self.path == "/index.html":
            self.send_response(200)
            self.send_header("Content-Type", "text/html")
            self.end_headers()
            self.wfile.write((ROOT / "site/index.html").read_bytes())
            return
        if self.path == "/denied":
            return self.respond({"message": "denied"}, 403)
        self.respond([{"id": 1, "name": "Sol", "token": "hidden"}])

    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.path == "/pets":
            return self.respond(data, 201)
        method = data["method"]
        if method == "initialize":
            result = {"protocolVersion": data["params"]["protocolVersion"],
                      "capabilities": {"tools": {}}, "serverInfo": {"name": "demo", "version": "1"}}
        elif method == "notifications/initialized":
            return self.respond({}, 202)
        elif method == "tools/list":
            result = {"tools": [{"name": "echo", "inputSchema": {"type": "object",
                      "properties": {"value": {"type": "integer"}}, "required": ["value"]}}]}
        elif method == "tools/call":
            result = {"structuredContent": data["params"]["arguments"], "content": []}
        else:
            raise AssertionError(method)
        self.respond({"jsonrpc": "2.0", "id": data["id"], "result": result})


def invoke(*args, env=None, ok=True, stdin=None):
    p = subprocess.run(args, env=env, cwd=work, input=stdin, text=True, capture_output=True, timeout=900)
    assert (p.returncode == 0) == ok, (args, p.stdout, p.stderr)
    return json.loads(p.stdout if ok else p.stderr.splitlines()[-1])


def build(name, *args, **kwargs):
    project = work / "projects" / name
    r = invoke(CRAFT, "generate", *args, "--name", name, "--install", "--output", project,
               "--bin-dir", binaries, "--json", **kwargs)
    if kwargs.get("ok", True):
        assert r["offline_checks"] and r["checked"] and (project / "SKILL.md").exists()
        assert "cli-craft" not in (project / "Cargo.toml").read_text()
    return r


with tempfile.TemporaryDirectory() as temp, ThreadingHTTPServer(("127.0.0.1", 0), Server) as server:
    threading.Thread(target=server.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{server.server_port}"
    work = Path(temp)
    binaries = work / "bin"
    os.environ.setdefault("CARGO_TARGET_DIR", str(ROOT / "target" / "standalone"))
    os.environ["SCOREBOARD_MODULE"] = str(ROOT / "examples/scoreboard/game.js")
    profile = work / "profile.json"
    profile.write_text(json.dumps({"command": "python3", "args": [str(ROOT / "examples/notes-server.py")]}))
    build("notes", "--mcp", profile)
    profile.write_text(json.dumps({"url": url + "/mcp"}))
    build("remote", "--mcp", profile)
    profile.unlink()
    build("petstore", "--openapi", ROOT / "examples/petstore.json")
    build("web-reader", "--app", ROOT / "examples/page-app.json", "--script", ROOT / "examples/page-adapter.py")
    build("words", "--app", ROOT / "examples/words.json")
    build("git-client", "--cli", "git")
    build("blender-cli", "--app", "blender")
    inv = ROOT / "examples/scoreboard-inventory.json"
    adapter = ["--app", ROOT / "examples/scoreboard-app.json", "--script",
               ROOT / "examples/scoreboard-adapter.js", "--verify", "--strict"]
    r = build("scores", *adapter, "--inventory", inv)
    assert r["verified"] == 2
    broken = json.loads(inv.read_text())
    broken[0]["check"]["expect"] = {"name": "wrong"}
    checks = work / "checks.json"
    checks.write_text(json.dumps(broken))
    build("fail-check", *adapter, "--inventory", checks, ok=False)
    assert not (binaries / "fail-check").exists()
    invoke(CRAFT, "research", url, "--get", "/pets", "--get", "/denied", "--output", "observed")
    assert "hidden" not in (work / "observed/research.json").read_text()
    r = build("observed-api", "observed", "--inventory", "observed/inventory.json")
    assert r["gaps"] == 1
    shutil.rmtree(work / "projects")
    shutil.rmtree(work / "observed")
    clean = work / "isolated"
    clean.mkdir()
    for cmd in ["python3", "git", "node", "wc"]:
        (clean / cmd).symlink_to(shutil.which(cmd))
    env = {"HOME": str(clean), "PATH": f"{binaries}:{clean}", "EXAMPLE_TOKEN": "demo-value",
           "SCOREBOARD_MODULE": os.environ["SCOREBOARD_MODULE"]}
    assert not shutil.which("cli-craft", path=env["PATH"])

    def run(*args, **kwargs):
        return invoke(*args, env=env, **kwargs)

    for binary in binaries.iterdir():
        assert run(binary.name, "schema")
        subprocess.run([binary.name, "--help"], env=env, cwd=work, check=True, stdout=subprocess.DEVNULL)
    assert run("notes", "count-words", "--text", "uno dos") == {"words": 2}
    assert run("remote", "echo", "--value", "42", "--yes") == {"value": 42}
    assert run("git-client", "run", "--", "--version")["stdout"].startswith("git version")
    assert run("scores", "best", "--scores", '[{"name":"Sol","points":1}]')["name"] == "Sol"
    assert run("blender-cli", "scene", "create", "--output", "foo.blend", "--dry-run")["dry_run"]
    assert "Cli-craft" in run("web-reader", "page", "title", "--url", url + "/index.html")["title"]
    assert run("web-reader", "page", "headings", "--url", url + "/index.html")[0]["level"] == 1
    assert run("words", "count", "--file", "checks.json")["exit_code"] == 0
    assert run("observed-api", "pets", "list")[0]["token"] == "[REDACTED]"
    seen.clear()
    for arg in ("0", "wrong"):
        run("petstore", "pets", "list", "--limit", arg, "--base-url", url, ok=False)
    run("petstore", "pets", "delete", "--id", "1", "--base-url", url, ok=False)
    run("petstore", "pets", "create", "--body", "{}", "--base-url", url, ok=False)
    assert not seen
    assert run("petstore", "pets", "list", "--limit", "2", "--auth-env", "EXAMPLE_TOKEN",
               "--fields", "id", "--base-url", url) == [{"id": 1}]
    assert seen == [("/pets?limit=2", "Bearer demo-value")]
    assert run("petstore", "pets", "create", "--yes","--stdin", "--base-url", url,
               stdin='{"body":{"name":"Firulais"}}') == {"name": "Firulais"}

    # Verify RFC 9457 error envelope & cleartext bearer guard on non-loopback HTTP
    insecure = run("petstore", "pets", "list", "--auth-env", "EXAMPLE_TOKEN",
                   "--base-url", "http://example.com", ok=False)
    assert insecure["ok"] is False
    assert insecure["error"]["code"] == "INSECURE_AUTH_URL"
    assert insecure["error"]["next_actions"]

    # Verify --format ndjson and progressive --max-bytes truncation on standalone CLI
    ndjson_proc = subprocess.run(
        ["petstore", "schema", "--format", "ndjson"],
        env=env, cwd=work, text=True, capture_output=True, check=True, timeout=30
    )
    nd_lines = [json.loads(line) for line in ndjson_proc.stdout.strip().splitlines()]
    assert len(nd_lines) == 3
    trunc = run("petstore", "schema", "--max-bytes", "120")
    assert trunc["truncated"] is True and "size_hint" in trunc and trunc["recovery_hint"]

    # Verify generated standalone CLI passes cli-craft audit run at Gold (8/8 gates)
    audit_pet = invoke(CRAFT, "audit", "run", "--bin", str(binaries / "petstore"), "--runs", "3", "--json")
    assert audit_pet["band"] == "Gold", audit_pet
    assert audit_pet["gates_passed"] == 8, audit_pet
    assert audit_pet["score"] >= 95, audit_pet

    # Verify /usr/bin/ls does NOT get a false positive on Gate G7
    ls_bin = shutil.which("ls")
    if ls_bin:
        ls_proc = subprocess.run(
            [str(CRAFT), "audit", "run", "--bin", ls_bin, "--runs", "2", "--json"],
            cwd=work, text=True, capture_output=True, timeout=60
        )
        assert ls_proc.returncode == 3
        ls_report = json.loads(ls_proc.stdout)
        g7 = next(g for g in ls_report["gates"] if g["id"] == "G7")
        assert g7["passed"] is False, g7

    # Verify real BLENDER magic byte check (regression test for b"BLENDER" fix)
    blend_manifest = work / "blend-test.json"
    blend_script = work / "blend-test.py"
    blend_script.write_text(
        "import json, sys\n"
        "params = json.loads(sys.argv[2])\n"
        "open(params['output'], 'wb').write(params['header'].encode())\n"
        "print(json.dumps({'ok': True}))\n"
    )
    blend_manifest.write_text(json.dumps({
        "binary": "python3",
        "commands": {
            "write-blend": {
                "summary": "Write file and verify BLENDER magic",
                "argv": ["write-blend"],
                "params": {
                    "output": {"type": "path", "required": True},
                    "header": {"type": "string", "required": True}
                },
                "verify_output": {"param": "output", "expected_magic": "blend"}
            }
        }
    }))
    build("blend-check", "--app", blend_manifest, "--script", blend_script)
    good_blend = work / "good.blend"
    bad_blend = work / "bad.blend"
    ok_res = run("blend-check", "write-blend", "--output", str(good_blend), "--header", "BLENDER-v403")
    assert ok_res["bytes"] == 12
    bad_res = run("blend-check", "write-blend", "--output", str(bad_blend), "--header", "ADAPTER-v000", ok=False)
    assert bad_res["error"]["code"] == "UNEXPECTED_OUTPUT_FORMAT"

    # Verify live Rust preview capture --session -> Go viewer-go HTTP integration when Go is available
    go_bin = shutil.which("go")
    if go_bin:
        import time
        import urllib.request
        viewer_bin = work / "cli-craft-viewer"
        subprocess.run([go_bin, "build", "-o", str(viewer_bin), "."],
                       cwd=ROOT / "viewer-go", check=True, timeout=120)
        preview_work = work / "preview-e2e"
        preview_work.mkdir()
        shutil.copyfile(ROOT / "spec/cases/30-preview-capture-dry-run.in/frame.png",
                        preview_work / "frame.png")
        cap = subprocess.run(
            [str(CRAFT), "preview", "capture", "--app", "demo", "--recipe", "hero",
             "--artifact", "frame.png", "--summary", "E2E preview",
             "--session", "live", "--out-root", "bundles", "--json"],
            cwd=preview_work, text=True, capture_output=True, check=True, timeout=30
        )
        assert json.loads(cap.stdout)["protocol"] == "preview-bundle/v1"
        vproc = subprocess.Popen(
            [str(viewer_bin), "--root", str(preview_work / "live"), "--port", "0"],
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True
        )
        try:
            port_line = vproc.stdout.readline().strip()
            assert port_line.isdigit(), f"unexpected viewer port output: {port_line!r}"
            vbase = f"http://127.0.0.1:{port_line}"
            for route, needle in [
                ("/api/manifest", "frame.png"),
                ("/api/session", "demo"),
                ("/api/trajectory", "hero"),
            ]:
                with urllib.request.urlopen(vbase + route, timeout=10) as resp:
                    assert resp.status == 200
                    assert needle in resp.read().decode()
            with urllib.request.urlopen(vbase + "/artifacts/frame.png", timeout=10) as resp:
                assert resp.status == 200
                assert resp.headers.get("Content-Security-Policy") == "sandbox"
                assert resp.read().startswith(b"\x89PNG\r\n\x1a\n")
        finally:
            vproc.terminate()
            vproc.wait(timeout=5)

    server.shutdown()
    print("Ten independent executables + Gold audit + BLENDER magic + Rust->Go preview passed.")
