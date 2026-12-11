#!/usr/bin/env python3
"""Reference baseline HTTP server for cli-craft preview-bundle/v1 verification."""

from __future__ import annotations

import argparse
import http.server
import json
import mimetypes
import os
import posixpath
import sys
import urllib.parse
from pathlib import Path

HEALTH_BODY = json.dumps(
    {
        "status": "ok",
        "protocol": "preview-bundle/v1",
        "viewer": "cli-craft-viewer",
    },
    separators=(",", ":"),
).encode("utf-8")

EMPTY_TRAJECTORY_BODY = b'{"entries":[]}'

JSON_CT = "application/json; charset=utf-8"
HTML_CT = "text/html; charset=utf-8"

EXT_CONTENT_TYPES = {
    ".txt": "text/plain; charset=utf-8",
    ".json": "application/json; charset=utf-8",
    ".html": "text/html; charset=utf-8",
    ".htm": "text/html; charset=utf-8",
    ".css": "text/css; charset=utf-8",
    ".js": "text/javascript; charset=utf-8",
    ".mjs": "text/javascript; charset=utf-8",
    ".md": "text/markdown; charset=utf-8",
    ".svg": "image/svg+xml",
    ".png": "image/png",
    ".jpg": "image/jpeg",
    ".jpeg": "image/jpeg",
    ".webp": "image/webp",
    ".gif": "image/gif",
    ".pdf": "application/pdf",
}

INDEX_HTML_PATH = Path(__file__).resolve().parent.parent / "static" / "index.html"


def json_error(code: str, message: str) -> bytes:
    return json.dumps({"error": code, "message": message}, separators=(",", ":")).encode("utf-8")


def has_forbidden_raw_artifact_pattern(raw_path: str) -> bool:
    lower = raw_path.lower()
    if any(ord(ch) < 0x20 or ord(ch) == 0x7F for ch in raw_path):
        return True
    for needle in ("\\", "%5c", "%2e", "%2f", "%25", "%00"):
        if needle in lower:
            return True
    rest = raw_path[len("/artifacts/") :]
    if not rest or rest.endswith("/") or "//" in rest:
        return True
    for seg in rest.split("/"):
        if seg in ("", ".", ".."):
            return True
    return False


def content_type_for(filename: str) -> str:
    ext = Path(filename).suffix.lower()
    if ext in EXT_CONTENT_TYPES:
        return EXT_CONTENT_TYPES[ext]
    guessed, _ = mimetypes.guess_type(filename)
    if guessed:
        if guessed.startswith("text/"):
            return f"{guessed}; charset=utf-8"
        return guessed
    return "application/octet-stream"


def safe_resolve_under(base_real: Path, rel_posix: str) -> tuple[Path | None, str]:
    """Return (resolved_path, status) where status is 'ok', 'not_found', or 'escape'."""
    parts = rel_posix.split("/")
    candidate = base_real.joinpath(*parts)
    if not candidate.exists() and not candidate.is_symlink():
        return None, "not_found"
    try:
        resolved = candidate.resolve(strict=True)
    except OSError:
        return None, "not_found"
    try:
        resolved.relative_to(base_real)
    except ValueError:
        return None, "escape"
    return resolved, "ok"


def make_handler(root_real: Path, index_bytes: bytes):
    artifacts_dir = root_real / "artifacts"

    class PreviewHandler(http.server.BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, format: str, *args: object) -> None:  # noqa: A002
            return

        def send_payload(
            self,
            status: int,
            content_type: str,
            body: bytes,
            head_only: bool = False,
            extra_headers: dict[str, str] | None = None,
        ) -> None:
            self.send_response(status)
            self.send_header("Content-Type", content_type)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("X-Content-Type-Options", "nosniff")
            self.send_header("Cache-Control", "no-store")
            if extra_headers:
                for k, v in extra_headers.items():
                    self.send_header(k, v)
            self.end_headers()
            if not head_only and body:
                self.wfile.write(body)

        def handle_json_file(self, filename: str, default_body: bytes | None, head_only: bool) -> None:
            resolved, status = safe_resolve_under(root_real, filename)
            if status == "escape":
                self.send_payload(400, JSON_CT, json_error("invalid_path", "invalid path"), head_only)
                return
            if status != "ok" or resolved is None or not resolved.is_file():
                if default_body is not None:
                    self.send_payload(200, JSON_CT, default_body, head_only)
                else:
                    self.send_payload(404, JSON_CT, json_error("not_found", f"{filename} not found"), head_only)
                return
            self.send_payload(200, JSON_CT, resolved.read_bytes(), head_only)

        def handle_artifact(self, raw_path: str, head_only: bool) -> None:
            if raw_path in ("/artifacts", "/artifacts/"):
                self.send_payload(400, JSON_CT, json_error("invalid_path", "invalid artifact path"), head_only)
                return
            if not raw_path.startswith("/artifacts/") or has_forbidden_raw_artifact_pattern(raw_path):
                self.send_payload(400, JSON_CT, json_error("invalid_path", "invalid artifact path"), head_only)
                return
            decoded = urllib.parse.unquote(raw_path[len("/artifacts/") :])
            if (
                not decoded
                or decoded.startswith("/")
                or decoded.endswith("/")
                or "\\" in decoded
                or any(ord(ch) < 0x20 or ord(ch) == 0x7F for ch in decoded)
            ):
                self.send_payload(400, JSON_CT, json_error("invalid_path", "invalid artifact path"), head_only)
                return
            parts = decoded.split("/")
            if any(p in ("", ".", "..") for p in parts):
                self.send_payload(400, JSON_CT, json_error("invalid_path", "invalid artifact path"), head_only)
                return
            if not artifacts_dir.is_dir():
                self.send_payload(404, JSON_CT, json_error("not_found", "artifact not found"), head_only)
                return
            artifacts_real = artifacts_dir.resolve()
            try:
                artifacts_real.relative_to(root_real)
            except ValueError:
                self.send_payload(400, JSON_CT, json_error("invalid_path", "invalid artifact path"), head_only)
                return
            resolved, status = safe_resolve_under(artifacts_real, posixpath.join(*parts))
            if status == "escape":
                self.send_payload(400, JSON_CT, json_error("invalid_path", "invalid artifact path"), head_only)
                return
            if status != "ok" or resolved is None or not resolved.is_file():
                self.send_payload(404, JSON_CT, json_error("not_found", "artifact not found"), head_only)
                return
            data = resolved.read_bytes()
            self.send_payload(200, content_type_for(resolved.name), data, head_only)

        def dispatch(self, head_only: bool) -> None:
            raw_path = self.path.split("?", 1)[0]
            if raw_path == "/artifacts" or raw_path.startswith("/artifacts/"):
                self.handle_artifact(raw_path, head_only)
                return
            if raw_path == "/":
                self.send_payload(200, HTML_CT, index_bytes, head_only)
                return
            if raw_path == "/healthz":
                self.send_payload(200, JSON_CT, HEALTH_BODY, head_only)
                return
            if raw_path == "/api/manifest":
                self.handle_json_file("manifest.json", None, head_only)
                return
            if raw_path == "/api/summary":
                self.handle_json_file("summary.json", None, head_only)
                return
            if raw_path == "/api/trajectory":
                self.handle_json_file("trajectory.json", EMPTY_TRAJECTORY_BODY, head_only)
                return
            self.send_payload(404, JSON_CT, json_error("not_found", "route not found"), head_only)

        def do_GET(self) -> None:  # noqa: N802
            self.dispatch(head_only=False)

        def do_HEAD(self) -> None:  # noqa: N802
            self.dispatch(head_only=True)

        def handle_disallowed(self) -> None:
            self.send_payload(
                405,
                "text/plain; charset=utf-8",
                b"Method Not Allowed\n",
                head_only=False,
                extra_headers={"Allow": "GET, HEAD"},
            )

        do_POST = handle_disallowed  # noqa: N815
        do_PUT = handle_disallowed  # noqa: N815
        do_DELETE = handle_disallowed  # noqa: N815
        do_PATCH = handle_disallowed  # noqa: N815

    return PreviewHandler


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(prog="baseline_server.py")
    parser.add_argument("--root", required=True, help="preview-bundle/v1 directory")
    parser.add_argument("--port", type=int, default=0, help="loopback TCP port (0 for ephemeral)")
    args = parser.parse_args(argv)

    if args.port < 0 or args.port > 65535:
        print("invalid --port: must be between 0 and 65535", file=sys.stderr)
        return 2

    root_path = Path(args.root)
    if not root_path.is_dir():
        print(f"invalid --root: directory does not exist: {args.root}", file=sys.stderr)
        return 2

    root_real = root_path.resolve()
    index_bytes = INDEX_HTML_PATH.read_bytes()

    server = http.server.ThreadingHTTPServer(
        ("127.0.0.1", args.port),
        make_handler(root_real, index_bytes),
    )
    bound_port = server.server_address[1]
    print(bound_port, flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
