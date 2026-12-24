"""Compile the Rust project of every backend. Packed clients use the prebuilt runtime, so this
is the check that the emitted source still builds, passes its own tests and behaves the same.

Usage: python3 tests/compiled.py PATH_TO_CLI_CRAFT
"""
import json
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
CRAFT = Path(sys.argv[1]).resolve()
EXAMPLES = ROOT / "examples"

with tempfile.TemporaryDirectory() as tmp:
    work = Path(tmp)
    (work / "mcp.json").write_text(json.dumps({"command": "python3", "args": [str(EXAMPLES / "notes-server.py")]}))
    sources = {
        "api": ["--openapi", EXAMPLES / "petstore.json"],
        "notes": ["--mcp", work / "mcp.json"],
        "words": ["--app", EXAMPLES / "words.json"],
        "page": ["--app", EXAMPLES / "page-app.json", "--script", EXAMPLES / "page-adapter.py"],
        "wrapped": ["--cli", "git"],
        "scene": ["--app", "blender"],
    }
    env = {**os.environ, "HOME": tmp, "CARGO_HOME": os.environ.get("CARGO_HOME", str(Path.home() / ".cargo")),
           "RUSTUP_HOME": os.environ.get("RUSTUP_HOME", str(Path.home() / ".rustup"))}

    def build(item):
        name, args = item
        # Separate target directories let the builds run at the same time.
        out = subprocess.run([CRAFT, "generate", *args, "--name", name, "--output", work / name, "--bin-dir", work / "bin",
                              "--install", "--build-mode", "compile", "--json"], cwd=work, capture_output=True, text=True,
                             env={**env, "CARGO_TARGET_DIR": str(ROOT / "target/compiled" / name)}, timeout=900)
        assert out.returncode == 0, (name, out.stderr[-3000:])
        assert "warning" not in out.stderr, (name, out.stderr[-3000:])
        packed = subprocess.run([CRAFT, "generate", *args, "--name", name, "--output", work / (name + "-packed"), "--bin-dir",
                                 work / "packed", "--install", "--build-mode", "pack", "--json"], cwd=work, capture_output=True,
                                text=True, env=env, timeout=60)
        assert packed.returncode == 0, (name, packed.stderr[-3000:])
        first = json.loads((work / name / "commands.json").read_text())["commands"][0]["command"].split(" ")
        for call in (["schema"], ["schema", *first], ["version"], ["--help"], [*first, "--nope", "1"], [*first, "--dry-run"]):
            both = [subprocess.run([work / kind / name, *call], cwd=work, env=env, capture_output=True, text=True) for kind in ("bin", "packed")]
            assert (both[0].returncode, both[0].stdout, both[0].stderr) == (both[1].returncode, both[1].stdout, both[1].stderr), (name, call, both)
        return name

    with ThreadPoolExecutor(3) as pool:
        done = list(pool.map(build, sources.items()))
    print(f"{len(done)} compiled clients match their packed versions.")
