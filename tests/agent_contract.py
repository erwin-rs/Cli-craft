"""Offline behavioral checks against local programs and an HTTP fixture."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

generator = Path(sys.argv[1]).resolve()
requests = []


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_GET(self):
        requests.append(self.path)
        auth = self.headers.get("Authorization")
        accepted = {
            "/status": self.headers.get("X-Riot-Token") == "demo-only",
            "/basic": auth == "Basic dTpw",
            "/bearer": auth == "Bearer demo-only",
            "/query?key=demo-only": True,
        }
        code = 429 if self.path == "/busy" else 200 if accepted.get(self.path) else 401
        self.send_response(code)
        self.end_headers()
        self.wfile.write(b'{"ok":true}' if code == 200 else b'demo-only')

    def do_POST(self):
        requests.append(self.path)
        self.send_response(201)
        self.end_headers()
        self.wfile.write(json.dumps({"id":27,"message":"ok"*200}).encode())

    do_PATCH = do_GET
    do_DELETE = do_GET
    do_PUT = do_GET


def run(*args, status=0, stdin=None, env=None):
    p = subprocess.run(args, env=env, cwd=root, input=stdin, text=True,
                       capture_output=True, timeout=600)
    assert p.returncode == status, (args, p.returncode, p.stderr[-2000:])
    assert "demo-only" not in p.stdout + p.stderr
    return json.loads((p.stderr if status else p.stdout).splitlines()[-1])


with tempfile.TemporaryDirectory() as tmp, ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
    root = Path(tmp)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    env = {"HOME": tmp, "PATH": "/usr/bin:/bin", "DEMO_KEY": "demo-only", "DEMO_BASIC": "u:p"}
    spec = {"openapi": "3.1.0", "servers": [{"url": f"http://127.0.0.1:{server.server_port}"}],
            "components": {"securitySchemes": {
                "riot": {"type": "apiKey", "in": "header", "name": "X-Riot-Token"},
                "query": {"type": "apiKey", "in": "query", "name": "key"},
                "basic": {"type": "http", "scheme": "basic"},
                "bearer": {"type": "http", "scheme": "bearer"},
                "unknown": {"type": "http", "scheme": "digest"}}}, "security": [{"riot": []}], "paths": {}}
    for name in ("status", "denied", "busy", "bearer", "query", "basic", "unknown"):
        op = {"operationId": name}
        if name in spec["components"]["securitySchemes"]:
            op["security"] = [{name: []}]
        spec["paths"]["/" + name] = {"get": op}
    spec["paths"]["/write"] = {m: {"operationId": "do-" + m} for m in ("post", "put", "patch", "delete")}
    (root / "api.json").write_text(json.dumps(spec))
    common = ["--install", "--bin-dir", root / "bin"]
    result = run(generator, "generate", "--openapi", "api.json", "--header-env", "X-Riot-Token=DEMO_KEY",
                 "--name", "fixture", "--output", "project", *common)
    assert result["gap_details"][0]["id"] == "GET /unknown"
    client = root / "bin/fixture"
    assert run(client, "status", "--base-url", "http://example.invalid", env=env, status=3)["error"]["code"] == "INSECURE_AUTH_URL"
    run(client, "status", env=dict(env, DEMO_KEY=""), status=4)
    for method in spec["paths"]["/write"]:
        run(client, "do-" + method, env=env, status=3)
    for bad in (["--max-bytes","10"],["--max-bytes","63"],["--items-path","bad"],["--fields",","]):
        run(client,"do-post","--yes",*bad,env=env,status=3)
    assert not requests
    for flag,value in [("--items-path","/missing"),("--fields","missing")]:
        error=run(client,"do-post","--yes",flag,value,env=env,status=1)["error"]
        assert error["code"]=="OUTPUT_AFTER_SUCCESS" and not error["retryable"]
        assert error["details"]["backend_succeeded"] and error["details"]["id"]==27
        assert not error["next_actions"]
    receipt=run(client,"do-post","--yes","--max-bytes","80",env=env)
    assert receipt["backend_succeeded"] and receipt["id"]==27 and not receipt["retryable"]
    assert requests==["/write"]*3
    requests.clear()
    for args in (["schema"],["schema","generate"],["--describe"]):
        for fmt in ("json","ndjson","plain","toon"):
            for size in (19,80,120,320,512):
                p=subprocess.run([generator,*args,"--format",fmt,"--max-bytes",str(size)],capture_output=True,check=True)
                assert 0<len(p.stdout)<=size
                if fmt in ("json","ndjson"):
                    for line in p.stdout.splitlines():json.loads(line)
    assert run(generator,"schema","--max-bytes","18",status=3)["error"]["code"]=="OUTPUT_BUDGET_TOO_SMALL"

    assert run(client, "status", env=env)["ok"]
    for name in ("basic", "query", "bearer"):
        assert run(client, name, "--auth-env", "DEMO_BASIC" if name == "basic" else "DEMO_KEY", env=env)["ok"]
    run(client, "denied", env=env, status=4)
    assert run(client, "busy", env=env, status=5)["error"]["retryable"]
    assert requests == ["/status", "/basic", "/query?key=demo-only", "/bearer", "/denied", "/busy"]
    (root / "adapter.py").write_text("""
import sys,json,time
p=json.loads(sys.argv[2])
n=p['n']
if n==8:time.sleep(1)
if n==9:print('x'*17000000)
elif n:
    print('x'*200000+' LAST_EXCEPTION',file=sys.stderr)
    sys.exit(n)
else:print(json.dumps({'items':list(range(600)), 'cursor':'abc','size':len(p['data'])}))
""")
    manifest = {"binary": "python3", "commands": {"sample": {"argv": ["sample"], "params": {
        "n": {"type": "integer"}, "data": {"type": "string"}}}}}
    (root / "manifest.json").write_text(json.dumps(manifest))
    run(generator, "generate", "--app", "manifest.json", "--script", "adapter.py", "--output",
        "script-client", "--name", "adapter", *common)
    adapter = root / "bin/adapter"
    for n in (4, 5, 6):
        error = run(adapter, "sample", "--n", str(n), status=n, env=env)["error"]
        assert error["details"]["stderr_tail"].endswith("LAST_EXCEPTION")
    assert run(adapter, "sample", "--n", "8", "--deadline-ms", "100", env=env, status=5)["error"]["code"] == "BACKEND_TIMEOUT"
    assert run(adapter, "sample", "--n", "9", env=env, status=1)["error"]["code"] == "OUTPUT_TOO_LARGE"
    large=run(adapter,"sample","--n","9","--capture-bytes","18000000","--result-file","large.json","--max-bytes","80",env=env)
    assert large["saved"] and len(json.loads((root/"large.json").read_bytes())["stdout"])==17000000
    data = json.dumps({"data": "x" * 200000, "n": 0})
    assert run(adapter, "sample", "--stdin", "--page-size", "2", stdin=data, env=env) == {
        "items": [0, 1], "cursor": "abc", "size": 200000, "truncated": True, "total": 600, "next_offset": 2}
    assert run(adapter, "sample", "--stdin", "--result-file", "data.json", stdin=data, env=env)["saved"]
    assert len(json.loads((root / "data.json").read_text())["items"]) == 600
    run(adapter, "sample", "--stdin", "--result-file", "data.json", stdin=data, env=env, status=3)
    server.shutdown()
    print("Offline HTTP security, write gates, deadlines, adapter errors, stdin and output checks passed.")

    fake = root / "samplecmd"
    fake.write_text("""#!/usr/bin/env python3
import sys
if sys.argv[1]=='--help':
    print('Commands:')
    print('  first   Test')
    print('      Long description\\n'*3000,end='')
    print('  last   Test')
    print('Installation:')
    print('  brew install samplecmd')
else:
    print('{"ok":true}')
""")
    fake.chmod(0o700)
    run(generator, "generate", "--cli", fake, "--name", "bounded", "--output", "bounded", *common)
    bounded = root / "bin/bounded"
    names = [op["command"] for op in run(bounded, "schema", env=env)]
    assert "last" in names and "brew" not in names
    assert run(bounded, "run", "--native", "--", "first", env=env)["ok"]
    (root/"bounded/src/adapter.py").write_text("# local implementation")
    manifest=root/"bounded/Cargo.toml"
    manifest.write_text(manifest.read_text().replace('version = "0.1.0"','version = "1.7.9"'))
    previous = (root / "bounded/commands.json").read_bytes()
    run(generator, "generate", "--update", "bounded", "--output", "refresh")
    assert (root / "bounded/commands.json").read_bytes() == previous
    assert (root / "refresh/commands.json").read_bytes() == previous

    assert (root/"refresh/src/adapter.py").read_text()=="# local implementation"
    assert (root/"refresh/Cargo.toml").read_bytes()==manifest.read_bytes()
    run(generator, "generate", "--update","bounded","--output","bounded/nested",status=3)
    assert not (root/"bounded/nested").exists()
    pages = root / "pages.py"
    pages.write_text("""import json,sys
for line in sys.stdin:
    message = json.loads(line)
    if 'id' not in message:
        continue
    if message['method']=='initialize':
        result = {'protocolVersion':message['params']['protocolVersion'],
                  'capabilities':{'tools':{}}, 'serverInfo':{'name':'demo','version':'1'}}
    else:
        n = int(message['params'].get('cursor',1))
        result = {'tools':[{'name':f'page_{n}','inputSchema':{'type':'object'}}]}
        if n<51:
            result['nextCursor']=str(n+1)
    print(json.dumps({'jsonrpc':'2.0','id':message['id'],'result':result}),flush=True)
""")
    (root / "pages.json").write_text(json.dumps({"command":sys.executable,"args":[str(pages)]}))
    failure = run(generator, "generate", "--mcp", "pages.json", "--output", "incomplete", status=1)
    assert failure["error"]["code"] == "MCP_INCOMPLETE_DISCOVERY"
    assert not (root / "incomplete").exists()
    print("Long help, installation headings, native execution, staged refresh and partial MCP contracts passed.")
