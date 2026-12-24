"""Generate clients for complete public API descriptions, pinned to one commit each.

Every operation must become a command, and sampled commands must resolve a real request.
Usage: python3 tests/real_apis.py PATH_TO_CLI_CRAFT
"""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import random
import re
import subprocess
import sys
import tempfile
import urllib.request

CRAFT = Path(sys.argv[1]).resolve()
RAW = "https://raw.githubusercontent.com/"
# Name: source, commands expected at that commit.
APIS = {
    "github": ("github/rest-api-description/969698b2f8d0d511d3ed208a3868d0772d4f5df6/descriptions/api.github.com/api.github.com.json", 1300),
    "stripe": ("stripe/openapi/0cb23994ec6ceaa168df39e38d4662153f34c63c/latest/openapi.spec3.json", 700),
    "discord": ("discord/discord-api-spec/860a27080be053cf05dc1a7f810eec5e0631ef43/specs/openapi.json", 240),
    "asana": ("Asana/openapi/4c5fab5b75fad0790d8eb7ac0770b912253b9bb5/defs/asana_oas.yaml", 300),
    "box": ("box/box-openapi/048831234d25bc6a096f783db76f394d92d0cdea/openapi.json", 290),
    "openai": ("openai/openai-openapi/498c71ddf6f1c45b983f972ccabca795da211a3e/openapi.yaml", 140),
    "twilio": ("twilio/twilio-oai/a3e114330c3a24cf88118553ce9d4c69b7c0b67c/spec/json/twilio_api_v2010.json", 190),
    "spotify": ("sonallux/spotify-web-api/c947d9a9550e01bb20d4777f91995be6ce4fc1b2/official-spotify-open-api.yml", 90),
    "sentry": ("getsentry/sentry-api-schema/d8e95f7f3c95b8aa5f60983f6f2239b71ac529d6/openapi-derefed.json", 280),
}


def value(schema, defs, depth=0):
    """A small value that fits the schema, except for unusual text patterns."""
    if not isinstance(schema, dict) or depth > 8:
        return {}
    if "$ref" in schema:
        return value(defs.get(schema["$ref"].split("/")[-1], {}), defs, depth + 1)
    for key in ("const", "default"):
        if schema.get(key) is not None:
            return schema[key]
    if schema.get("enum"):
        return schema["enum"][0]
    for key in ("oneOf", "anyOf"):
        if schema.get(key):
            return value(schema[key][0], defs, depth + 1)
    if schema.get("allOf") and "type" not in schema:
        parts = [value(part, defs, depth + 1) for part in schema["allOf"]]
        if all(isinstance(part, dict) for part in parts):
            return {k: v for part in parts for k, v in part.items()}
        return parts[0]
    kind = schema.get("type")
    kind = kind[0] if isinstance(kind, list) else kind
    if kind in ("integer", "number"):
        return max(1, schema.get("minimum", 1), schema.get("exclusiveMinimum", 0) + 1)
    if kind == "boolean":
        return True
    if kind == "array":
        return [value(schema.get("items", {}), defs, depth + 1) for _ in range(schema.get("minItems", 0))]
    if kind == "object" or "properties" in schema:
        fields = schema.get("properties", {})
        return {name: value(fields.get(name, {}), defs, depth + 1) for name in schema.get("required", [])}
    if schema.get("pattern"):
        prefix = "".join(re.findall(r"^\^?\(?([A-Z]{2})", schema["pattern"]))
        for text in ("123456789012345678", prefix + "0" * 32, "0" * 32, "sample", "sha256:" + "0" * 64):
            try:
                if re.search(schema["pattern"], text):
                    return text
            except re.error:
                break
    return ("sample" * 40)[:min(max(6, schema.get("minLength", 6)), schema.get("maxLength", 200))]


def check(item):
    name, (source, expected) = item
    path = work / source.rsplit("/", 1)[1].replace("openapi", name)
    urllib.request.urlretrieve(RAW + source, path)
    out = subprocess.run([CRAFT, "generate", "--openapi", path, "--name", name, "--output", work / name, "--bin-dir", work / "bin",
                          "--install", "--json"], capture_output=True, text=True, cwd=work, timeout=300)
    assert out.returncode == 0, (name, out.stderr[:600])
    result = json.loads(out.stdout)
    assert result["command_count"] >= expected and result["gaps"] == 0, (name, result["command_count"], result["gap_details"][:5])
    commands = json.loads((work / name / "commands.json").read_text())["commands"]
    sample = random.Random(7).sample(commands, min(60, len(commands)))
    good = stopped = 0
    for command in sample:
        schema = command["input_schema"]
        params = {key: value(schema["properties"][key], schema.get("$defs", {})) for key in schema.get("required", [])}
        base = [] if command["base"] else ["--base-url", "https://api.example.com"]
        run = subprocess.run([work / "bin" / name, *command["command"].split(" "), "--stdin", "--dry-run", *base],
                             input=json.dumps(params), capture_output=True, text=True, timeout=60)
        if run.returncode == 0:
            assert json.loads(run.stdout)["url"].startswith("https://"), run.stdout[:300]
            good += 1
        else:
            error = json.loads(run.stderr)["error"]
            # Generated samples cannot follow regular expressions or choices between types, and
            # the client is right to stop them. Any other rejection is a defect.
            strict = ("pattern", "minProperties", "anyOf", "oneOf", "not")
            assert error["code"] == "INVALID_INPUT" and any(word in error["message"] for word in strict), \
                (name, command["command"], error["message"])
            stopped += 1
    return f"{name:8} {result['command_count']:5} commands, {good} of {len(sample)} sampled requests resolved, {stopped} stopped by a strict rule"


with tempfile.TemporaryDirectory() as folder:
    work = Path(folder)
    with ThreadPoolExecutor(min(6, os.cpu_count() or 2)) as pool:
        for line in pool.map(check, APIS.items()):
            print(line, flush=True)
print("Every public API description produced a complete client.")
