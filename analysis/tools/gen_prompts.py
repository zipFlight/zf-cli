#!/usr/bin/env python3
"""gen_prompts — write prompts/*.md from prompts/src and schemas.

    python3 tools/gen_prompts.py          # write
    python3 tools/gen_prompts.py --check  # fail if a prompt is out of date

Every agent's system prompt carries its full reply schema, because the aiSlang runtime does not
enforce one. The schemas live once in schemas/*.schema.json; the specialists share one template
(prompts/src/specialist.md) and differ in their guide (prompts/src/groups/<id>.md). Edit those and
run this; do not edit prompts/*.md by hand.

The groups' ids, titles and coverage are read from crates/zf-store/src/analysis/groups.rs.
"""
from __future__ import annotations

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "prompts" / "src"

GROUPS_RS = ROOT.parent / "crates" / "zf-store" / "src" / "analysis" / "groups.rs"


def groups() -> list[tuple[str, str, str]]:
    """Id, title and coverage of every group, read from the Rust table so there is one source."""
    text = GROUPS_RS.read_text(encoding="utf-8")
    found = re.findall(r'id: "([a-z_]+)",\s*title: "([^"]+)",\s*covers: "([^"]+)"', text)
    if not found:
        sys.exit(f"no groups found in {GROUPS_RS}")
    return found


def compact(schema: dict) -> str:
    """The schema as text for a prompt: indented JSON without the `$schema`/`$id` lines."""
    slim = {k: v for k, v in schema.items() if k not in ("$schema", "$id")}
    return json.dumps(slim, indent=1, ensure_ascii=False)


def build() -> dict[str, str]:
    group_schema = json.loads((ROOT / "schemas" / "group_report.schema.json").read_text(encoding="utf-8"))
    report_schema = json.loads((ROOT / "schemas" / "analysis_report.schema.json").read_text(encoding="utf-8"))
    template = (SRC / "specialist.md").read_text(encoding="utf-8")
    out: dict[str, str] = {}
    for gid, title, covers in groups():
        guide = (SRC / "groups" / f"{gid}.md").read_text(encoding="utf-8").strip()
        text = (template.replace("@TITLE@", title).replace("@COVERS@", covers).replace("@GUIDE@", guide)
                .replace("@SCHEMA@", compact(group_schema)))
        out[f"{gid}.md"] = text
    defs = {"statement and citation, as used above": group_schema["$defs"]}
    analyzer = (SRC / "analyzer.md").read_text(encoding="utf-8")
    out["analyzer.md"] = analyzer.replace(
        "@SCHEMA@", compact(report_schema) + "\n\n" + json.dumps(defs, indent=1, ensure_ascii=False))
    for name, text in out.items():
        # aiSlang reads `{{name}}` in a prompt file as a variable.
        if "{{" in text or "@" + "SCHEMA@" in text or "@GUIDE@" in text:
            sys.exit(f"{name}: has '{{{{' or an unfilled placeholder")
    return out


def main() -> None:
    check = "--check" in sys.argv[1:]
    if check and not GROUPS_RS.exists():
        # A copy of this folder without the rest of the source: the prompts are used as they are.
        print("prompts not checked: the source tree is not beside this folder")
        return
    stale = []
    for name, text in build().items():
        path = ROOT / "prompts" / name
        if check:
            if not path.exists() or path.read_text(encoding="utf-8") != text:
                stale.append(name)
        else:
            path.write_text(text, encoding="utf-8")
            print(f"prompts/{name}: {len(text)} characters")
    if stale:
        sys.exit("out of date: " + ", ".join(stale) + " — run python3 tools/gen_prompts.py")


if __name__ == "__main__":
    main()
