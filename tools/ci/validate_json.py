#!/usr/bin/env python3
"""Parse repository JSON reports and CI-generated JSON without changing them."""
from pathlib import Path
import json
import sys

ROOT = Path(__file__).resolve().parents[2]
paths = [p for p in ROOT.rglob("*.json") if ".git" not in p.parts and "target" not in p.parts
         and "build" not in p.parts and "node_modules" not in p.parts]
failed = []
for path in paths:
    try:
        json.loads(path.read_text())
    except (OSError, UnicodeError, json.JSONDecodeError) as exc:
        failed.append({"path": str(path.relative_to(ROOT)), "error": str(exc)})
print(json.dumps({"files_checked": len(paths), "failures": failed}, indent=2))
raise SystemExit(1 if failed else 0)
