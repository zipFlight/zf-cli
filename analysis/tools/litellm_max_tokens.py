#!/usr/bin/env python3
"""litellm_max_tokens — give every model in the generated litellm_config.yaml a reply limit.

    python3 tools/litellm_max_tokens.py [litellm_config.yaml] [--max-tokens 16000]

The aiSlang runtime sends no `max_tokens`, so LiteLLM's default for the provider applies; for
Anthropic that is about 4,000 tokens, and a report with its citations can be longer. A reply cut
off in the middle is not JSON and the analysis fails. `litellm_params.max_tokens` becomes the
default per model. `aislang plan` and `aislang apply` write the file anew, so run this after them
and restart LiteLLM (`./stack.sh up` does all three). Running it twice changes nothing.

Works on the text, without a YAML library: it adds one line after each `model:` line.
"""
from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def patch(text: str, limit: int) -> tuple[str, int]:
    lines = text.splitlines()
    out: list[str] = []
    changed = 0
    i = 0
    while i < len(lines):
        line = lines[i]
        out.append(line)
        found = re.match(r"^(\s+)model:\s*\S+", line)
        if found and "embed" not in line:
            indent = found.group(1)
            # The entry's other parameters follow with the same indent.
            j = i + 1
            had = False
            while j < len(lines) and lines[j].startswith(indent) and not lines[j].lstrip().startswith("- "):
                if lines[j].strip().startswith("max_tokens:"):
                    had = True
                    if lines[j].strip() != f"max_tokens: {limit}":
                        lines[j] = f"{indent}max_tokens: {limit}"
                        changed += 1
                j += 1
            if not had:
                out.append(f"{indent}max_tokens: {limit}")
                changed += 1
        i += 1
    return "\n".join(out) + "\n", changed


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("config", nargs="?", default=str(ROOT / "litellm_config.yaml"))
    ap.add_argument("--max-tokens", type=int, default=16000)
    args = ap.parse_args()
    path = Path(args.config)
    if not path.exists():
        sys.exit(f"{path} not found: run `aislang apply .` first")
    text, changed = patch(path.read_text(encoding="utf-8"), args.max_tokens)
    if changed:
        path.write_text(text, encoding="utf-8")
    print(f"{path.name}: {changed} model(s) changed")


if __name__ == "__main__":
    main()
