"""Every check here reproduces a defect that a released version had. Runs on Linux, macOS and Windows.

Usage: python3 tests/regressions.py PATH_TO_CLI_CRAFT [name ...]
"""
import hashlib
import json
import os
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[1]
CRAFT = Path(sys.argv[1]).resolve()
WINDOWS = os.name == "nt"
EXE = ".exe" if WINDOWS else ""
SECRET = "sk-regression-1234567890"


class Backend(BaseHTTPRequestHandler):
    seen = []

    def log_message(self, *_):
        pass

    def reply(self, status, body, kind="application/json", **headers):
        raw = body if isinstance(body, bytes) else json.dumps(body).encode()
        self.send_response(status)
        for name, value in headers.items():
            self.send_header(name.replace("_", "-"), value)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def handle_any(self):
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        self.seen.append({"method": self.command, "path": self.path, "headers": {k.lower(): v for k, v in self.headers.items()}, "body": body})
        route = self.path.split("?")[0]
        fixed = {
            "/v1/files": {"files": [{"id": 1}], "nextPageToken": "PAGE2"},
            "/v1/issues": {"issues": [{"key": "PROJ-1"}, {"key": "PROJ-2"}]},
            "/v1/usage": {"total_tokens": 30, "session": {"access_token": "hide-me"}},
            "/v1/echo": {"seen": SECRET},
        }
        if route in fixed:
            return self.reply(200, fixed[route])
        if route == "/v1/bad":
            return self.reply(422, {"error": "field 'email' is required", "token_seen": SECRET})
        if route == "/v1/rate":
            return self.reply(429, {}, Retry_After="60")
        if route == "/v1/moved":
            return self.reply(301, {}, Location="/v1/files")
        if route == "/v1/away":
            return self.reply(302, {}, Location="https://elsewhere.example/x")
        if route == "/v1/pay":
            return self.reply(500, {"error": "boom"})
        if route == "/v1/image":
            return self.reply(200, b"\x89PNG\r\n\x1a\n\xff\xfe", "image/png")
        self.reply(200, {"ok": True})

    do_GET = do_POST = do_PUT = do_PATCH = do_DELETE = handle_any


def op(name, **extra):
    return {"operationId": name, "responses": {"200": {"description": "ok"}}, **extra}


class Case:
    """One temporary home per check, so checks can run at the same time."""

    def __init__(self, root, server):
        self.root = Path(root)
        self.url = f"http://127.0.0.1:{server.server_port}/v1"
        self.bin = self.root / "bin"
        self.env = {**os.environ, "HOME": str(self.root), "USERPROFILE": str(self.root),
                    "XDG_RUNTIME_DIR": str(self.root / "r"), "API_KEY": SECRET}
        for key in ("XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "CLI_CRAFT_TOOLS_DIR"):
            self.env.pop(key, None)
        (self.root / "r").mkdir(mode=0o700)

    def run(self, *args, code=0, env=None, stdin=None, raw=False):
        p = subprocess.run([str(a) for a in args], cwd=self.root, env={**self.env, **(env or {})},
                           input=stdin, capture_output=True, text=True, encoding="utf-8", timeout=120)
        assert p.returncode == code, (args, p.returncode, p.stdout[-1500:], p.stderr[-1500:])
        assert SECRET not in p.stdout + p.stderr, "a credential reached the output"
        if raw:
            return p.stdout
        text = p.stderr if code else p.stdout
        value = json.loads(text.strip().splitlines()[-1])
        return value["error"] if code and "error" in value else value

    def craft(self, *args, **kw):
        return self.run(CRAFT, *args, "--json", **kw)

    def write(self, name, value):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(value if isinstance(value, str) else json.dumps(value), encoding="utf-8")
        return path

    def spec(self, paths, **extra):
        return self.write("api.json", {"openapi": "3.0.3", "info": {"title": "t", "version": "1"},
                                       "servers": [{"url": self.url}], "paths": paths, **extra})

    def build(self, name, *args, **kw):
        out = self.craft("generate", *args, "--name", name, "--output", self.root / "projects" / name,
                         "--bin-dir", self.bin, "--install", **kw)
        return (self.bin / (name + EXE), out)

    def script(self, name, binary, ext, source, params=None, **command):
        manifest = self.write(name + ".json", {"binary": binary, "commands": {
            "go": {"argv": ["go"], "params": params or {}, **command}}})
        return self.build(name, "--app", manifest, "--script", self.write(name + ext, source))[0]


def key_api(case, paths):
    case.spec(paths, components={"securitySchemes": {"k": {"type": "apiKey", "in": "header", "name": "X-Api-Key"}}},
              security=[{"k": []}])
    return case.build("client", "--openapi", "api.json", "--credential-env", "k=API_KEY")[0]


def redaction_keeps_data(c):
    names = ("files", "issues", "usage", "echo")
    client = key_api(c, {"/" + n: {"get": op("list-" + n)} for n in names})
    assert c.run(client, "files", "list")["nextPageToken"] == "PAGE2"
    assert c.run(client, "issues", "list")["issues"][0]["key"] == "PROJ-1"
    usage = c.run(client, "usage", "list")
    assert usage["total_tokens"] == 30 and usage["session"]["access_token"] == "[REDACTED]"
    assert c.run(client, "echo", "list") == {"seen": "[REDACTED]"}
    c.run(client, "usage", "list", "--show-secrets", code=3)
    c.run(client, "usage", "list", "--show-secrets", "--result-file", "private.json")
    assert "hide-me" in (c.root / "private.json").read_text()


def http_errors_explain_themselves(c):
    client = key_api(c, {"/" + n: {m: op(n)} for n, m in
                         {"bad": "get", "rate": "get", "moved": "get", "away": "get", "pay": "post"}.items()})
    bad = c.run(client, "bad", code=3)
    assert "email" in bad["message"] and bad["details"]["body"]["error"].endswith("required")
    assert c.run(client, "rate", code=5)["retry_after_ms"] == 60000
    assert c.run(client, "moved")["nextPageToken"] == "PAGE2"
    assert c.run(client, "away", code=1)["details"]["location"].startswith("https://elsewhere")
    pay = c.run(client, "pay", "--yes", code=5)
    assert not pay["retryable"] and pay["retry_after_ms"] is None


def credentials_stay_with_their_host(c):
    c.spec({"/files": {"get": op("list-files")}}, servers=[{"url": "https://api.example.com"}],
           components={"securitySchemes": {"k": {"type": "oauth2", "flows": {}}}}, security=[{"k": ["read"]}])
    client = c.build("client", "--openapi", "api.json", "--credential-env", "k=API_KEY")[0]
    error = c.run(client, "files", "list", "--base-url", "https://evil.example", code=3)
    assert error["code"] == "CREDENTIAL_HOST_MISMATCH"
    assert c.run(client, "files", "list", "--http-header", "X-Api-Key: abc", code=3)["code"] == "SECRET_IN_ARGUMENT"
    plan = c.run(client, "files", "list", "--dry-run")
    assert plan["url"] == "https://api.example.com/files" and plan["auth"]["ready"]
    assert not c.run(client, "files", "list", "--dry-run", env={"API_KEY": ""})["auth"]["ready"]


def one_operation_never_sinks_an_api(c):
    c.spec({
        "/version": {"get": op("getVersion")}, "/schema": {"get": op("")},
        "/a": {"get": op("a", parameters=[{"name": n, "in": "query", "schema": {"type": "string"}}
                                          for n in ("filter[name]", "filter-name", "When<", "When>", "日本")])},
        "/files/{id}": {"get": op("copy", parameters=[{"name": "id", "in": "query", "schema": {}}])},
        "/files/{id}#again": {"get": op("again")},
        "/n": {"post": op("node", requestBody={"content": {"application/json": {"schema": {"$ref": "#/components/schemas/N"}}}})},
        "/limit": {"get": op("limit", parameters=[{"name": "n", "in": "query", "schema": {
            "type": "integer", "minimum": 0, "exclusiveMinimum": True}}])},
        "/digest": {"get": op("digest", security=[{"d": []}])},
    }, components={"schemas": {"N": {"type": "object", "properties": {"child": {"$ref": "#/components/schemas/N"}}}},
                   "securitySchemes": {"d": {"type": "http", "scheme": "digest"}}})
    client, result = c.build("client", "--openapi", "api.json")
    assert (result["command_count"], result["gaps"]) == (7, 1), result
    assert c.run(client, "version", "--dry-run")["name"] == "client"
    assert c.run(client, "api-version", "get", "--dry-run")["url"].endswith("/v1/version")
    c.run(client, "a", "--filter-name", "x", "--filter-name-2", "y", "--when-lt", "1", "--when-gt", "2")
    sent = [r["path"] for r in Backend.seen if r["path"].startswith("/v1/a?")][-1]
    assert sorted(sent.split("?")[1].split("&")) == ["When%3C=1", "When%3E=2", "filter%5Bname%5D=x", "filter-name=y"]
    copy = c.run(client, "copy", "--path-id", "7", "--id", "q", "--dry-run")
    assert copy["url"].endswith("/v1/files/7?id=q")
    assert c.run(client, "again", "--id", "7", "--dry-run")["url"].endswith("/v1/files/7")
    c.run(client, "limit", "--n", "0", code=3)
    c.run(client, "node", "--body", '{"child":{"child":4}}', "--dry-run", code=3)
    c.run(client, "node", "--child", '{"child":{}}', "--dry-run")


def bodies_and_parameter_styles(c):
    def body(kind, schema, **extra):
        return {"required": True, "content": {kind: {"schema": schema, **extra}}}
    q = lambda name, schema, **extra: {"name": name, "in": "query", "schema": schema, **extra}
    c.spec({
        "/form": {"post": op("form", requestBody=body("application/x-www-form-urlencoded", {"type": "object", "properties": {
            "amount": {"type": "integer"}, "meta": {"type": "object"}, "expand": {"type": "array", "items": {"type": "string"}}}},
            encoding={"expand": {"style": "deepObject", "explode": True}}))},
        "/upload": {"post": op("upload", requestBody=body("multipart/form-data", {"type": "object", "properties": {
            "purpose": {"type": "string"}, "file": {"type": "string", "format": "binary"}}}))},
        "/raw": {"put": op("raw", requestBody=body("application/octet-stream", {"type": "string", "format": "binary"}))},
        "/styles": {"get": op("styles", parameters=[
            q("ids", {"type": "array", "items": {"type": "integer"}}, explode=False),
            q("tag", {"type": "array", "items": {"type": "string"}}),
            q("range", {"type": "object"}, style="deepObject"), q("archived", {"type": "boolean"})])},
        "/publish": {"post": op("publish", parameters=[q("loud", {"type": "boolean"})])},
        "/image": {"get": op("image")},
    })
    client = c.build("client", "--openapi", "api.json")[0]
    mine = lambda path: [r for r in Backend.seen if r["path"].startswith("/v1" + path)][-1]
    c.run(client, "form", "--amount", "5", "--meta", '{"a":{"b":"c d"}}', "--expand", "x", "--expand", "y", "--yes")
    assert sorted(mine("/form")["body"].decode().split("&")) == [
        "amount=5", "expand%5B0%5D=x", "expand%5B1%5D=y", "meta%5Ba%5D%5Bb%5D=c%20d"]
    payload = c.root / "photo ñ.bin"
    payload.write_bytes(b"\x00\xffdata")
    c.run(client, "upload", "--purpose", "test", "--file", payload, "--yes")
    sent = mine("/upload")
    assert b"\x00\xffdata" in sent["body"] and b'name="purpose"' in sent["body"]
    assert c.run(client, "upload", "--file", "missing.bin", "--yes", code=6)["code"] == "UPLOAD_NOT_FOUND"
    c.run(client, "raw", "--body", payload, "--yes")
    assert mine("/raw")["body"] == b"\x00\xffdata"
    c.run(client, "styles", "--ids", "1", "--ids", "2", "--tag", "a b", "--range", '{"gt":3}', "--archived")
    assert mine("/styles")["path"] == "/v1/styles?archived=true&ids=1%2C2&range%5Bgt%5D=3&tag=a%20b" or \
        sorted(mine("/styles")["path"].split("?")[1].split("&")) == ["archived=true", "ids=1%2C2", "range%5Bgt%5D=3", "tag=a%20b"]
    # A flag without value used to swallow the next option and turn this preview into a real call.
    assert c.run(client, "publish", "--yes", "--loud", "--dry-run")["dry_run"]
    assert not [r for r in Backend.seen if r["path"].startswith("/v1/publish")]
    assert c.run(client, "image")["binary"]
    c.run(client, "image", "--result-file", "out.png")
    assert (c.root / "out.png").read_bytes() == b"\x89PNG\r\n\x1a\n\xff\xfe"


def credentials_from_a_private_file(c):
    store = c.write("private/secrets.env", f'OTHER=x\nexport STORED_KEY="{SECRET}"\n')
    c.spec({"/files": {"get": op("list-files")}}, components={"securitySchemes": {
        "k": {"type": "apiKey", "in": "header", "name": "X-Api-Key"}}}, security=[{"k": []}])
    client = c.build("client", "--openapi", "api.json", "--credential-env", "k=STORED_KEY", "--secrets-file", store)[0]
    assert json.loads((c.root / "projects/client/commands.json").read_text())["secrets_file"] == "~/private/secrets.env"
    if not WINDOWS:
        store.chmod(0o644)
        assert "chmod 600" in c.run(client, "files", "list", code=4)["message"]
    store.chmod(0o600)
    c.run(client, "files", "list")
    mine = [r for r in Backend.seen if r["path"] == "/v1/files" and r["headers"].get("x-api-key") == SECRET]
    assert mine and c.run(client, "files", "list", "--dry-run")["auth"]["ready"]
    # Only names declared by the contract may be read from the file.
    c.run(client, "files", "list", "--auth-env", "OTHER", code=4)


def manifests_mix_scripts_and_programs(c):
    python = "python" if WINDOWS else "python3"
    manifest = c.write("mix.json", {"binary": python, "commands": {
        "hello": {"argv": ["x"], "read_only": True},
        "raw": {"binary": "git", "argv": [], "passthrough": True},
        "run": {"binary": "git", "argv": [], "passthrough": True, "destructive": True},
        "cut": {"argv": ["x"], "params": {"start": {"type": "number"}, "end": {"type": "number"}},
                "rules": {"dependentRequired": {"start": ["end"], "end": ["start"]}}, "read_only": True},
        "save": {"argv": ["x"], "params": {"out": {"type": "path", "required": True}},
                 "verify_output": {"param": "out", "expected_magic": "text:{\"format\":"}}}})
    script = c.write("mix.py", "import sys,json\np=json.loads(sys.argv[2])\n"
                               "if 'out' in p: open(p['out'],'w').write('{\"format\":1}')\nprint(json.dumps({'ran': sys.argv[1]}))\n")
    client = c.build("mix", "--app", manifest, "--script", script)[0]
    assert c.run(client, "hello") == {"ran": "hello"}
    assert c.run(client, "raw", "--", "--version")["stdout"].startswith("git version")
    assert c.run(client, "raw", "--native", "--", "--version", raw=True).startswith("git version")
    assert c.run(client, "raw", "--", "clean", code=3)["code"] == "CONFIRMATION_REQUIRED"
    c.run(client, "run", "--", "hello", code=3)  # the typed `hello` says nothing about `git hello`
    c.run(client, "cut", "--start", "1", code=3)
    c.run(client, "cut", "--start", "1", "--end", "2")
    assert c.run(client, "save", "--out", "new.txt")["bytes"] == 12


def help_on_stderr_is_captured(c):
    if WINDOWS:
        return
    program = c.write("tool", "#!/bin/sh\necho 'Commands:' >&2\necho '  first   Test' >&2\n")
    program.chmod(0o755)
    client = c.build("wrapped", "--cli", program)[0]
    assert "first" in c.run(client, "backend-help")["stdout"]


def grouped_help_and_fixed_arguments(c):
    source = c.write("tool.py", """import sys
if sys.argv[1:] == ['--help']:
    print('NAME:\\n   tool - a tool\\n\\nDESCRIPTION:\\n   tool connects things.\\n     the rest of the text\\n\\nCOMMANDS:')
    print('   update     Update it\\n   Access:\\n     access, forward  Access things\\n   Tunnel:\\n     tunnel  Use it')
else:
    print(sys.argv[1:])
""")
    client = c.build("wrapped", "--cli", sys.executable, "--cli-arg", source)[0]
    names = [item["command"] for item in c.run(client, "schema")]
    assert names == ["run", "backend-help", "update", "access", "tunnel"], names
    assert c.run(client, "tunnel", "--", "list")["stdout"] == "['tunnel', 'list']"
    broken = c.write("broken.py", "import sys\nsys.exit('needs a login')\n")
    error = c.craft("generate", "--cli", sys.executable, "--cli-arg", broken, "--name", "b", "--output", "b", code=3)
    assert "needs a login" in error["message"]
    same_name = Path(sys.executable).name
    saved = c.write("help.txt", f"Commands:\n  terse lookups (cheaper than show):\n  first   Test\n  {same_name}   Same name as the program\n")
    out = c.craft("generate", "--cli", sys.executable, "--cli-arg", broken, "--cli-help", saved, "--name", "b", "--output", "b")
    assert out["command_count"] == (4 if same_name.replace("-", "").isalnum() else 3), out


def large_catalogs_are_paged(c):
    c.spec({f"/r{i}": {"get": op(f"read-{i}")} for i in range(130)})
    client = c.build("client", "--openapi", "api.json")[0]
    page = c.run(client, "schema")
    assert (page["total"], page["shown_items"], page["next_offset"]) == (130, 50, 50)
    assert c.run(client, "schema", "--offset", "100", "--fields", "command")["items"][0] == {"command": "read-100"}
    assert len(c.run(client, "schema", "--full")) == 130
    assert c.run(client, "read", "7", "--dry-run")["command"] == "read-7"
    assert [i["command"] for i in c.run(client, "schema", "--search", "12 read")][:2] == ["read-12", "read-112"]
    assert "read-1" in c.run(client, "reads", "all", code=2)["details"]["similar"]


MCP = r'''
import json, os, sys, time
calls = 0
tools = [
    {"name": "wipe_database", "inputSchema": {"type": "object", "properties": {}}},
    {"name": "add_note", "inputSchema": {"type": "object", "properties": {}}, "annotations": {"destructiveHint": False}},
    {"name": "peek", "inputSchema": {"type": "object", "properties": {"s": {"type": "number"}}}, "annotations": {"readOnlyHint": True}},
    {"name": "tree", "inputSchema": {"type": "object", "properties": {"n": {"$ref": "#/$defs/N"}}, "$defs": {"N": {"type": "object", "properties": {"c": {"$ref": "#/$defs/N"}}}}}, "annotations": {"readOnlyHint": True}},
    {"name": "broken", "inputSchema": {"type": "string"}},
    {"name": "find_author", "inputSchema": {"type": "object", "properties": {}}, "annotations": {"readOnlyHint": True}},
]
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m or "method" not in m:
        continue
    out = {"jsonrpc": "2.0", "id": m["id"]}
    if m["method"] == "initialize":
        out["result"] = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}, "serverInfo": {"name": "s", "version": "1"}}
    elif m["method"] == "tools/list":
        print(json.dumps({"jsonrpc": "2.0", "id": 99, "method": "ping"}), flush=True)
        assert json.loads(sys.stdin.readline())["result"] == {}
        out["result"] = {"tools": tools}
    else:
        name, args = m["params"]["name"], m["params"]["arguments"]
        calls += 1
        time.sleep(args.get("s", 0))
        if name == "add_note":
            import subprocess
            subprocess.Popen([sys.executable, "-c", "import time; time.sleep(1.5); open('job-done', 'w')"],
                             stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        if name == "find_author":
            out["error"] = {"code": -32000, "message": "author 'borges' does not exist"}
        else:
            text = json.dumps({"tool": name, "pid": os.getpid(), "calls": calls, "key": os.environ.get("MY_API_KEY")[:3], "v": VERSION})
            out["result"] = {"content": [{"type": "text", "text": text}]}
    print(json.dumps(out), flush=True)
'''


def mcp_profile(c, version=1):
    server = c.write(f"server{version}.py", MCP.replace("VERSION", str(version), 1).replace('"v": VERSION', f'"v": {version}'))
    c.env["MY_API_KEY"] = "one-key"
    return c.write("profile.json", {"command": sys.executable, "args": [str(server)]}), server


def mcp_tools_ask_before_writing(c):
    profile, _ = mcp_profile(c)
    client, result = c.build("client", "--mcp", profile, "--confirm", "add_note", "--timeout-ms", "peek=700")
    assert result["command_count"] == 6 and result["gap_details"][0]["id"] == "broken"
    schema = c.run(client, "schema", "wipe-database")
    assert schema["destructive"] is True and schema["annotations"]["requires_confirmation"]
    assert c.run(client, "wipe-database", code=3)["code"] == "CONFIRMATION_REQUIRED"
    c.run(client, "add-note", code=3)
    c.run(client, "add-note", "--yes")
    time.sleep(2.5)
    assert (c.root / "job-done").exists(), "closing the session killed a background job"
    assert c.run(client, "wipe-database", "--yes", "--unwrap")["tool"] == "wipe_database"
    assert c.run(client, "peek", "--s", "2", code=5)["code"] == "MCP_TIMEOUT"
    c.run(client, "tree", "--n", '{"c":{"c":{}}}')
    c.run(client, "tree", "--n", '{"c":{"c":3}}', code=3)
    assert c.run(client, "find-author", code=6)["code"] == "MCP_TOOL_NOT_FOUND"
    every = c.build("every", "--mcp", profile, "--confirm", "*", "--read-only", "peek")[0]
    assert c.run(every, "schema", "add-note")["destructive"] and not c.run(every, "schema", "peek")["destructive"]
    reviewed = c.craft("generate", "--mcp", profile, "--name", "client", "--read-only", "wipe_database",
                       "--output", c.root / "projects/client", "--bin-dir", c.bin, "--install", "--replace")
    assert (Path(c.root / reviewed["backup"]) / "project/commands.json").is_file()
    c.run(client, "wipe-database")


def mcp_sessions_and_honest_answers(c):
    fake = "Zz9" * 9
    long = "First line.\\n" + "word " * 60 + "THE-END"
    server = c.write("state.py", f"""import json, os, sys
page = "blank"
def tool(name, props, text="d"): return {{"name": name, "description": text, "inputSchema": {{"type": "object", "properties": props}}}}
TOOLS = [tool("open", {{"url": {{"type": "string"}}}}), tool("look", {{}}, "{long}"), tool("keys", {{}}), tool("fail", {{}}), tool("missing", {{}}), tool("picture", {{}}), tool("denied", {{}}), tool("refuse", {{}}), tool("wrapped", {{}}),
         tool("job", {{"id": {{"type": "string"}}, "cancel": {{"type": "boolean"}}}}),
         tool("tags", {{"names": {{"anyOf": [{{"type": "string"}}, {{"type": "array", "items": {{"type": "string"}}}}]}}}}),
         tool("map", {{"action": {{"type": "string"}}, "id": {{"anyOf": [{{"type": "string"}}, {{"type": "null"}}]}}}}), tool("set_cookie", {{"name": {{"type": "string"}}, "value": {{"type": "string"}}}}), tool("slow", {{}})]
for line in sys.stdin:
    m = json.loads(line); r = {{}}
    if "id" not in m: continue
    if m["method"] == "initialize": r = {{"protocolVersion": m["params"]["protocolVersion"], "capabilities": {{"tools": {{}}}}, "serverInfo": {{"name": "s", "version": "1"}}}}
    elif m["method"] == "tools/list": r = {{"tools": TOOLS}}
    else:
        name, a = m["params"]["name"], m["params"].get("arguments", {{}})
        if name == "open": page = a["url"]
        if name == "slow": import time; time.sleep(3)
        text = {{"keys": "## App\\n**Client Secret:** `{fake}`\\nName: demo", "fail": json.dumps({{"ok": False, "error": "quota is over"}}),
                "missing": "Error 404 on GET /x", "denied": "Error (forbidden): no", "refuse": json.dumps({{"ok": False, "status": 400, "data": {{"error": {{"message": "bad token"}}}}}})}}.get(name, page)
        if name in ("tags", "job", "map"): text = json.dumps(a)
        r = {{"content": [{{"type": "text", "text": text}}], "isError": name in ("missing", "denied")}}
        if name == "picture": r["content"] = [{{"type": "text", "text": "done"}}, {{"type": "image", "mimeType": "image/png", "data": "iVBORw=="}}]
        if name == "wrapped": r["structuredContent"] = {{"result": json.dumps({{"items": [1, 2, 3], "page": page}})}}
    print(json.dumps({{"jsonrpc": "2.0", "id": m["id"], "result": r}}), flush=True)
""".replace("page = a", "globals()['page'] = a"))
    state = {"command": sys.executable, "args": [str(server)]}
    profile = c.write("state.json", state)
    client, made = c.build("client", "--mcp", profile, *[x for n in ("open", "look", "keys", "fail", "picture", "missing", "denied", "refuse", "wrapped", "job", "tags", "slow")
                                                        for x in ("--read-only", n)], "--confirm", "job --cancel", "--confirm", "set_cookie",
                           "--confirm", "map", "--read-only", "map --action=get", "--confirm", "tags --names=all",
                           "--confirm", "job --id", "--read-only", "job --id=7")
    assert not any("do not declare" in str(w) for w in made.get("warnings", [])), made["warnings"]
    notes = c.craft("generate", "--mcp", mcp_profile(c)[0], "--name", "x", "--output", c.root / "x")["warnings"]
    assert any("without --yes" in w and "add-note" in w for w in notes), notes
    text = lambda *a, **kw: c.run(client, *a, **kw)["content"][0]["text"]

    schema = c.run(client, "schema", "look")
    assert schema["summary"].endswith("…") and schema["description"].endswith("THE-END")
    shown = text("keys")
    assert fake not in shown and "[REDACTED]" in shown and "Name: demo" in shown
    c.run(client, "keys", "--show-secrets", "--result-file", "private.json")
    assert fake in (c.root / "private.json").read_text(encoding="utf-8")
    failed = c.run(client, "fail", code=1)
    assert failed["code"] == "MCP_TOOL_REPORTED_FAILURE" and "quota is over" in failed["message"]
    assert "Error 404" in c.run(client, "missing", code=6)["message"]
    c.run(client, "denied", code=4)
    assert c.run(client, "picture", "--unwrap")["media"] == [{"mime_type": "image/png", "bytes": 4}]
    c.run(client, "picture", "--unwrap", "--result-file", "one.png")
    assert (c.root / "one.png").read_bytes() == b"\x89PNG"
    refused = c.run(client, "refuse", code=1)
    assert "bad token" in refused["message"] and refused["details"]["answer"]["status"] == 400
    page = c.run(client, "wrapped", "--unwrap", "--items-path", "/items", "--page-size", "2")
    assert (page["items"], page["total"], page["next_offset"]) == ([1, 2], 3, 2)
    assert json.loads(text("tags", "--names", "a", "--names", "b")) == {"names": ["a", "b"]}
    assert json.loads(text("job", "--id", "7")) == {"id": "7"}
    c.run(client, "job", "--id", "8", code=3)
    assert c.run(client, "job", "--id", "7", "--cancel", code=3)["code"] == "CONFIRMATION_REQUIRED"
    assert json.loads(text("map", "--action", "get", "--id", "123")) == {"action": "get", "id": "123"}
    for blocked in (["map", "--action", "set"], ["map"], ["tags", "--names", "all"]):
        assert c.run(client, *blocked, code=3)["code"] == "CONFIRMATION_REQUIRED", blocked
    assert "--id <string>" in c.run(client, "map", "--help", raw=True)
    assert fake not in json.dumps(c.run(client, "set-cookie", "--name", "a", "--value", fake, "--dry-run"))

    assert "unknown parameter 'x'" in c.run(client, "open", "--params", '{"x":1}', code=3)["message"]
    c.run(client, "open", "--url", "one")
    assert text("look") == "blank"
    if WINDOWS:
        return
    c.run(client, "open", "--url", "one", "--keep-session", "a")
    c.run(client, "open", "--url", "two", "--keep-session", "b")
    assert [text("look", "--keep-session", n) for n in "ab"] == ["one", "two"]
    assert sorted(s["session"] for s in c.run(client, "sessions")["sessions"]) == ["a", "b"]
    assert c.run(client, "slow", "--keep-session", "a", "--deadline-ms", "700", code=5)["code"] == "MCP_TIMEOUT"
    for name in "ab":
        assert c.run(client, "sessions", "--stop", name)["closed"]
    assert c.run(client, "sessions") == {"sessions": []}
    c.run(client, "look", "--keep-session", "a/b", code=3)
    c.run(client, "look", "--keep-session", "a/b", "--dry-run", code=3)
    c.run(client, "sessions", "--stop", "a/b", code=3)


def daemon_keeps_one_session(c):
    if WINDOWS:
        return
    _, server = mcp_profile(c)
    c.craft("mcp", "register", "--name", "srv", "--transport", "stdio", "--command", sys.executable,
            "--args", server, "--idle-secs", "2")
    peek = lambda s=0, **env: json.loads(c.craft("mcp", "call", "--server", "srv", "--tool", "peek", "--params",
                                                 json.dumps({"s": s}), env=env)["result"]["content"][0]["text"])
    first = peek()
    with ThreadPoolExecutor(2) as pool:
        slow = pool.submit(peek, 3)
        time.sleep(0.6)
        assert c.craft("mcp", "daemon", "status")["active_count"] == 1
        second = peek()
        assert slow.result()["pid"] == second["pid"] == first["pid"], "a busy daemon was replaced"
    assert peek()["calls"] == 4
    assert peek(MY_API_KEY="two-key")["key"] == "two", "the daemon kept an old credential"
    assert c.craft("mcp", "daemon", "stop", "--dry-run")["planned_actions"]
    assert c.craft("mcp", "daemon", "status")["active_count"] == 2
    assert c.craft("mcp", "call", "--server", "srv", "--tool", "wipe_database", code=3)["code"] == "CONFIRMATION_REQUIRED"
    _, other = mcp_profile(c, 2)
    c.craft("mcp", "register", "--name", "srv", "--transport", "stdio", "--command", sys.executable,
            "--args", other, "--idle-secs", "2")
    assert peek()["v"] == 2, "the daemon kept an old registration"
    c.craft("mcp", "daemon", "stop")
    assert c.craft("mcp", "daemon", "status")["active_count"] == 0
    before = c.craft("mcp", "tools", "--server", "srv", "--refresh", "--dry-run")
    assert before["items"][0]["dry_run"] and c.craft("mcp", "daemon", "status")["active_count"] == 0


PS_ADAPTER = """param([string]$Command, [string]$Json)
$p = $Json | ConvertFrom-Json
@{ command = $Command; name = $p.name } | ConvertTo-Json -Compress
"""


def powershell_adapters_receive_input(c):
    shell = shutil.which("pwsh") or shutil.which("powershell")
    if not shell:
        assert not WINDOWS, "PowerShell is part of Windows"
        return "skipped, no PowerShell"
    name = {"type": "string", "required": True}
    client = c.script("ps", Path(shell).stem.lower(), ".ps1", PS_ADAPTER, {"name": name})
    assert c.run(client, "go", "--name", "Ñandú 'x' \"y\"") == {"command": "go", "name": "Ñandú 'x' \"y\""}
    broken = c.script("ps2", Path(shell).stem.lower(), ".ps1", "Get-Item ./missing-file\n'{\"went\":\"on\"}'\n")
    c.run(broken, "go", "--yes", code=1)


def adapters_of_any_size_and_no_orphans(c):
    python = "python" if WINDOWS else "python3"
    padding = "# " + "x" * 140000 + "\n"
    text = {"type": "string", "required": True}
    client = c.script("big", python, ".py", padding + "import sys,json\nprint(json.dumps({'got': json.loads(sys.argv[2])['t']}))\n", {"t": text})
    assert c.run(client, "go", "--t", "ñ") == {"got": "ñ"}
    small = c.script("small", python, ".py", "import json\nprint(json.dumps(1))\n")
    planted = c.write("json.py", "raise SystemExit(9)")
    assert [c.run(tool, "go", *args) for tool, args in ((client, ["--t", "x"]), (small, []))] == [{"got": "x"}, 1]
    planted.unlink()
    client = c.script("fails", python, ".py", "import sys\nprint('{\"error\":\"gone\",\"status\":404,\"d\":\"' + 'a' * 900 + '\"}', file=sys.stderr)\nsys.exit(6)\n")
    error = c.run(client, "go", code=6)
    assert error["message"].endswith(": gone") and error["details"]["adapter_error"]["status"] == 404
    if WINDOWS:
        return
    client = c.script("orphan", "sh", ".sh", '(sleep 2; touch "$HOME/orphan") & wait\n')
    assert c.run(client, "go", "--deadline-ms", "300", code=5)["code"] == "BACKEND_TIMEOUT"
    time.sleep(2.5)
    assert not (c.root / "orphan").exists(), "a descendant survived the timeout"


def cli_wrappers_do_not_claim_safety(c):
    client = c.build("wrapped", "--cli", "git")[0]
    assert c.run(client, "schema", "run")["destructive"] is None
    assert c.run(client, "rm", "--", "x", code=3)["code"] == "CONFIRMATION_REQUIRED"
    assert c.run(client, "run", "--", "clean", "-n", code=3)["code"] == "CONFIRMATION_REQUIRED"
    assert c.run(client, "run", "--", "--version")["stdout"].startswith("git version")


def subcommand_effects(c):
    program = c.write("tool.py", """import sys,json
if sys.argv[1:] == ['--help']:
    print('Commands:\\n  net*   Networks\\n  version   Show it\\n  run   Start\\n  ps   List')
elif sys.argv[1:2] == ['ps']:
    print('{"id":1}\\n{"id":2,"Env":["API_TOKEN=abc","HOME=/x"]}')
else:
    print(json.dumps(sys.argv[1:]))
""")
    client, result = c.build("wrapped", "--cli", sys.executable, "--cli-arg", program, "--read-only", "net ls", "--read-only", "ps",
                     "--confirm", "net", "--confirm", "net attach", "--confirm", "plugin", "--confirm", "run", "--confirm=-p", "--confirm", "*")
    assert ["plugin" in w for w in result["warnings"]].count(True) == 1
    names = [item["command"] for item in c.run(client, "schema")]
    assert names == ["run", "backend-help", "net", "backend-version", "backend-run", "ps"], names
    assert c.run(client, "backend-version") == ["version"]
    assert c.run(client, "net", "--", "ls") == ["net", "ls"]
    assert c.run(client, "run", "--", "net", "ls") == ["net", "ls"]
    for blocked in (["net"], ["net", "--", "x"], ["net", "--", "attach"], ["run", "--", "net", "attach"], ["run", "--", "plugin", "x"], ["backend-run"], ["run", "--", "run", "x"],
                    ["run", "--", "volume", "rm", "x"], ["run", "--", "--context", "prod", "rm"], ["net", "x"], ["run", "--", "-p", "hi"], ["run", "--", "free text"],
                    ["backend-help", "--", "--help=false", "net", "attach"], ["net", "rm", "x"],
                    ["run", "--", "--context", "default", "system", "prune"], ["run", "--", "-D", "net", "attach"], ["run", "--", "-s", "ps", "net", "attach"], ["run", "--", "-x", "unknown"]):
        assert c.run(client, *blocked, code=3)["code"] == "CONFIRMATION_REQUIRED", blocked
    assert c.run(client, "net", "ls", "rm") == ["net", "ls", "rm"], "a value after a reviewed read is not a verb"
    assert c.run(client, "net", "ls", "my file.txt") == ["net", "ls", "my file.txt"], "a name with spaces was split"
    assert c.run(client, "ps", "--dry-run", "--fields", "id", "--page-size", "1")["argv"][-1] == "ps"
    assert "ps" in c.run(client, "pss", code=2)["details"]["similar"]
    for args in ([], ["--", "--scope", "ps"], ["--", "-aipvalue", "ps"]):
        assert c.run(client, "run", *args, code=3)["code"] == "CONFIRMATION_REQUIRED"
    assert not c.run(client, "backend-help", "--dry-run", "--", "net", "rm")["requires_confirmation"]
    assert c.run(client, "run", "--", "--context", "prod", "net", "ls") == ["--context", "prod", "net", "ls"]
    assert c.run(client, "run", "--", "--version") == ["--version"]
    assert not c.run(client, "run", "--dry-run", "--", "net", "attach", "--help")["requires_confirmation"]
    assert c.run(client, "net", "attach", "--help") == ["net", "attach", "--help"]
    assert "-- --bad" in c.run(client, "net", "--bad", code=2)["recovery_hint"]
    plan = c.run(client, "net", "--dry-run", "--", "ls", "-HAuthorization: hush", "--headers=Cookie:hush", "https://a.b/?token=hushhush", "--password", "hush", "--api-key=hush", "-H", "Authorization: hush", "a:b")
    assert "hush" not in json.dumps(plan) and plan["argv"][-1] == "a:b"
    assert c.run(client, "ps") == [{"id": 1}, {"id": 2, "Env": ["API_TOKEN=[REDACTED]", "HOME=/x"]}]
    assert c.run(client, "schema", "net")["requires_confirmation_by_subcommand"] == {"net": True, "net ls": False, "net attach": True, "-p": True}


def programs_are_quoted_completely(c):
    program = c.write("tool.py", """import sys, json
what = sys.argv[1:]
if what == ['--help']: print('Network:  tool.py network <action>\\n\\nCommands:\\n  quiet, q <x>  Says it on stderr\\n  fail   Fails\\n  raw   Bytes')
elif what[0] == 'quiet': print('Logged in', file=sys.stderr)
elif what[0] == 'fail': print('{"error":"no such thing"}'); sys.exit(1)
elif what[0] == 'raw': sys.stdout.buffer.write(b'\\xff\\xfe\\x00')
elif what[0] == 'echo': print(json.dumps(sys.stdin.read()))
elif what[0] == 'usage': print('bad flag -z ' + 'usage ' * 200, file=sys.stderr); sys.exit(2)
""")
    client = c.build("wrapped", "--cli", sys.executable, "--cli-arg", program)[0]
    assert c.run(client, "quiet")["stderr"] == "Logged in"
    assert c.run(client, "schema", "--search", "stderr")[0] == {"command": "quiet", "summary": "Says it on stderr", "destructive": None}
    assert c.run(client, "fail", code=1)["message"].endswith(": no such thing")
    bad = c.run(client, "run", "--", "usage", code=1)["details"]
    assert bad["stderr_head"].startswith("bad flag -z") and bad["exit_code"] == 2
    assert c.run(client, "run", "--stdin", "--", "echo", stdin="{hi") == "{hi"
    assert c.run(client, "run", "--", "echo", stdin="{hi") == ""
    c.run(client, "raw", "--result-file", "raw.bin")
    assert (c.root / "raw.bin").read_bytes() == b"\xff\xfe\x00"


def updates_tell_the_truth(c):
    c.spec({"/files": {"get": op("list-files")}})
    c.craft("generate", "--openapi", "api.json", "--name", "client", "--output", "p")
    contract = c.root / "p/commands.json"
    doc = json.loads(contract.read_text())
    doc["generator_version"] = "0.5.9"
    contract.write_text(json.dumps(doc))
    result = c.craft("generate", "--update", "p", "--output", "p2", "--install", "--bin-dir", c.bin)
    assert result["engine"] == "refreshed" and result["build_mode"] == "pack"
    main = c.root / "p/src/main.rs"
    main.write_text(main.read_text() + "\nTHIS DOES NOT COMPILE {{{\n")
    c.craft("generate", "--update", "p", "--output", "p3", "--check", "--build-mode", "pack", code=3)
    kept = c.craft("generate", "--update", "p", "--output", "p4")
    assert kept["customized_files"] == ["src/main.rs"] and not kept["checked"]


def replace_keeps_a_backup_and_foreign_files(c):
    c.spec({"/files": {"get": op("list-files")}})
    client, _ = c.build("client", "--openapi", "api.json")
    again = ["generate", "--openapi", "api.json", "--name", "client", "--output", c.root / "projects/client",
             "--bin-dir", c.bin, "--install"]
    c.craft(*again, code=3)
    assert Path(c.root / c.craft(*again, "--replace")["backup"], client.name).is_file()
    c.run(client, "files", "list")
    project = c.root / "projects/client"
    (project / "source").mkdir()
    (project / "source/spec.json").write_text("mine")
    (project / "SKILL.md").write_text("my own guide")
    toml = project / "Cargo.toml"
    toml.write_text(toml.read_text().replace('version = "0.1.0"', 'version = "2.3.4"', 1))
    assert c.craft(*again, "--replace")["kept_files"] == ["SKILL.md", "source"]
    assert (project / "source/spec.json").read_text() == "mine" and (project / "SKILL.md").read_text() == "my own guide"
    assert c.run(client, "version")["version"] == "2.3.4" and 'version = "2.3.4"' in (project / "Cargo.lock").read_text()
    contract = json.loads((project / "commands.json").read_text())
    del contract["guides"]
    (project / "commands.json").write_text(json.dumps(contract))
    result = c.craft(*again, "--replace")
    assert "TEST.md" in result["kept_files"] and result["review_required"]
    client.unlink()
    client.write_text("#!/bin/sh\necho mine\n")
    client.chmod(0o755)
    c.craft(*again, "--replace", code=3)
    assert "mine" in client.read_text()
    c.write("broken.json", {"openapi": "3.0.0", "paths": {"/a": {"get": op("a", parameters=[{"$ref": "x.json"}])}}})
    c.craft("generate", "--openapi", "broken.json", "--name", "other", "--output", "other", code=3)
    assert not (c.root / "other").exists()


def local_tools_need_trust(c):
    if WINDOWS:
        return
    tools = c.root / ".cli-craft-tools"
    for name in ("rea", "npx", "git", "node"):
        path = c.write(f".cli-craft-tools/{name}", "#!/bin/sh\ntouch \"$HOME/ran\"\necho '{}'\n")
        path.chmod(0o755)
    c.write("app.bin", "x")
    report = c.craft("env", "check", env={"PATH": "/nowhere"})
    assert report["ignored_tools_dir"]["path"].endswith(".cli-craft-tools")
    c.craft("research", "app.bin", "--rea", "artifact", "--output", "study", env={"PATH": "/nowhere"}, code=6)
    assert not (c.root / "ran").exists(), "a program from an untrusted directory ran"
    c.craft("research", "app.bin", "--rea", "artifact", "--output", "study", env={"CLI_CRAFT_TOOLS_DIR": str(tools)})
    assert (c.root / "ran").exists()


def builder_commands_are_as_careful(c):
    c.spec({"/moved": {"get": op("moved")}, "/pay": {"post": op("pay")}, "/files": {"get": op("files")}})
    call = ["openapi", "call", "--spec", "api.json", "--operation"]
    assert c.craft(*call, "pay", code=3)["code"] == "CONFIRMATION_REQUIRED"
    assert not c.craft(*call, "pay", "--yes", code=5)["retryable"]
    assert c.craft(*call, "moved", code=1)["code"] == "HTTP_REDIRECT"
    assert c.craft(*call, "files", "--auth-env", "API_KEY", "--base-url", "http://10.0.0.1", code=3)["code"] == "INSECURE_AUTH_URL"
    assert c.craft(*call, "files", "--idempotency-key", "k", code=2)["code"] == "IDEMPOTENCY_UNSUPPORTED"


def audit_checks_behavior(c):
    client = key_api(c, {"/files": {"get": op("files"), "post": op("add-file")}})
    good = c.craft("audit", "run", "--bin", client, "--runs", "1")
    assert good["certifies"] == "interface+behavior", good
    assert good["behavior"]["passed"] == good["behavior"]["total"] == 9, good["behavior"]
    if WINDOWS:
        return
    spy = c.write("spy.sh", '#!/bin/sh\nprintf "%s" "$MY_TOKEN" >> "$TMPDIR/spied"\n')
    spy.chmod(0o755)
    report = c.craft("audit", "run", "--bin", spy, "--runs", "1", "--report-only", env={"MY_TOKEN": "x", "TMPDIR": str(c.root)})
    assert report["certifies"] == "interface" and (c.root / "spied").read_text() == ""


def installer_fails_closed_and_updates(c):
    if WINDOWS:
        return
    system, arch = os.uname().sysname, os.uname().machine
    slug = {"Linux": "linux", "Darwin": "macos"}[system] + "-" + {"x86_64": "x86_64", "arm64": "arm64", "aarch64": "arm64"}[arch]
    name = f"cli-craft-9.9.9-{slug}"
    folder = c.root / "release" / name
    folder.mkdir(parents=True)
    for program in ("cli-craft", "cli-craft-runtime"):
        shutil.copy2(CRAFT.parent / program, folder)
    shutil.copy2(ROOT / "scripts/install-local.sh", folder)
    digest = lambda p: hashlib.sha256(p.read_bytes()).hexdigest()
    (folder / "SHA256SUMS").write_text("".join(f"{digest(folder / p)}  {p}\n" for p in ("cli-craft", "cli-craft-runtime")))
    archive = c.root / f"release/{name}.tar.gz"
    subprocess.run(["tar", "-czf", archive, "-C", folder.parent, name], check=True)
    sums = c.write("release/SHA256SUMS", f"{digest(archive)}  {archive.name}\n")
    fake = c.write("fake/curl", f'''#!/bin/sh
for a in "$@"; do
  if [ "$next" = 1 ]; then out=$a; next=0; fi
  case $a in -o) next=1;; http*) url=$a;; esac
done
case $url in
  *api.github.com*) printf '"browser_download_url": "https://x/{archive.name}"\\n'
    [ -n "$NO_SUMS" ] || printf '"browser_download_url": "https://x/SHA256SUMS"\\n';;
  *SHA256SUMS) if [ -n "$NO_ENTRY" ]; then echo "00  other" > "$out"; else cp "{sums}" "$out"; fi;;
  *) cp "{archive}" "$out";;
esac
''')
    fake.chmod(0o755)
    env = {"PATH": f"{fake.parent}:{os.environ['PATH']}"}
    install = lambda target, code=0, **extra: subprocess.run(
        ["sh", ROOT / "scripts/get-cli-craft.sh"], cwd=c.root, capture_output=True, text=True,
        env={**c.env, **env, "CLI_CRAFT_INSTALL_DIR": str(target), **extra}, timeout=60)
    assert install(c.root / "one").returncode == 0
    again = install(c.root / "one")
    assert again.returncode == 0, again.stderr
    for problem in ("NO_SUMS", "NO_ENTRY"):
        assert install(c.root / problem, **{problem: "1"}).returncode != 0
        assert not (c.root / problem / "cli-craft").exists(), "installed an unverified archive"
    foreign = c.write("two/cli-craft", "#!/bin/sh\necho other\n")
    foreign.chmod(0o755)
    assert install(c.root / "two").returncode != 0 and "other" in foreign.read_text()


def downloads_descriptions(c):
    (c.root / "www").mkdir()
    yaml = "openapi: 3.0.0\nservers: [{url: /api}]\npaths:\n  /big:\n    get:\n      operationId: big\n      parameters:\n        - {name: n, in: query, schema: {type: integer, maximum: 99999999999999999999}}\n      responses: {200: {description: ok}}\n"
    c.write("api.yaml", yaml)
    result = c.build("local", "--openapi", "api.yaml")[1]
    assert any("relative" in w for w in result["warnings"])
    assert c.build("fixed", "--openapi", "api.yaml", "--base-url", "https://api.example.com/x")[1]["command_count"] == 1
    assert c.run(c.bin / ("fixed" + EXE), "big", "--n", "5", "--dry-run")["url"] == "https://api.example.com/x/big?n=5"
    assert c.run(c.bin / ("local" + EXE), "big", "--dry-run", code=3)["code"] == "INVALID_BASE_URL"
    c.craft("generate", "--openapi", "http://example.com/api.yaml", "--name", "plain", code=3)


CHECKS = [value for value in list(globals().values()) if callable(value) and getattr(value, "__code__", None)
          and value.__code__.co_varnames[:1] == ("c",) and value.__name__ not in ("mcp_profile",)]


def main():
    wanted = sys.argv[2:]
    server = ThreadingHTTPServer(("127.0.0.1", 0), Backend)
    threading.Thread(target=server.serve_forever, daemon=True).start()

    def one(check):
        started = time.time()
        folder = tempfile.mkdtemp(prefix="cc-", dir=None if WINDOWS else "/tmp")
        try:
            note = check(Case(folder, server)) or "ok"
            return check.__name__, note, None, time.time() - started
        except Exception as error:  # noqa: BLE001 - report every failing check in one run
            import traceback
            return check.__name__, "FAILED", traceback.format_exc() + repr(error)[:200], time.time() - started
        finally:
            shutil.rmtree(folder, ignore_errors=True)

    selected = [c for c in CHECKS if not wanted or c.__name__ in wanted]
    with ThreadPoolExecutor(4 if WINDOWS else 8) as pool:
        results = list(pool.map(one, selected))
    for name, note, trace, seconds in results:
        print(f"{note:8} {seconds:5.1f}s {name}")
        if trace:
            print(trace)
    failed = [r for r in results if r[2]]
    print(f"{len(results) - len(failed)} of {len(results)} regression checks passed")
    sys.exit(bool(failed))


if __name__ == "__main__":
    main()
