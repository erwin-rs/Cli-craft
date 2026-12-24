"""Rebuild site/llms-full.txt from the guides. Use --check in CI to detect a stale copy."""
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[1]
PARTS = ["site/llms.txt", "site/get-started.md", "skills/cli-craft/SKILL.md", "guides/generation.md", "SKILL.md"]
text = "\n\n".join((ROOT / part).read_text(encoding="utf-8").strip() for part in PARTS) + "\n"
target = ROOT / "site/llms-full.txt"
if "--check" in sys.argv:
    sys.exit(0 if target.read_text(encoding="utf-8") == text else "site/llms-full.txt is stale. Run python3 scripts/build-llms.py")
target.write_text(text, encoding="utf-8")
