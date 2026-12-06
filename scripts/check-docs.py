#!/usr/bin/env python3
"""Checks that the documents still point at what exists (docs/playbooks/workflow.md, "Done means checked").

- Every relative Markdown link goes to a file in the repository, and its #anchor to a heading in that file.
- Every file path written in backticks (`video/runtime.rs`, `scripts/macos-app.sh`, `platform/`) names a file
  or folder that exists. A path may be written from any folder (`hw/macos/ai.rs`), so it only has to be the
  end of a real path.

Decision records are history: their links are checked, their paths are not (they name code that was
replaced). Fails with the list of what is missing.
"""

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DOCS = ["README.md", "AGENTS.md", "CLAUDE.md", *sorted(str(p.relative_to(ROOT)) for p in (ROOT / "docs").rglob("*.md"))]
HISTORY = "docs/decisions/"

LINK = re.compile(r"\[[^\]]*\]\(([^)\s]+)\)")
CODE = re.compile(r"`([^`\n]+)`")
# a path: folders and a file with one of these extensions, or a folder ending in /
PATH = re.compile(r"^(?:[\w.-]+/)*[\w.-]+\.(?:rs|wgsl|sh|py|md|yml|toml|json)$|^(?:[\w.-]+/)+$")
# placeholders and things that look like paths but are not in the repository
NOT_PATHS = re.compile(r"[*<>{}]|^~|^\.\.|^/|^target/|^\.working/|\.pcap|settings\.json|profile\.json|\.psconnector|Library/")

# the repository's files, new ones not yet committed included (deleted ones are gone from the disk)
files = subprocess.run(["git", "ls-files", "--cached", "--others", "--exclude-standard"], cwd=ROOT, capture_output=True, text=True, check=True).stdout.split()
dirs = {str(Path(f).parent) + "/" for f in files}
for f in list(dirs):
    parts = f.rstrip("/").split("/")
    for i in range(1, len(parts)):
        dirs.add("/".join(parts[:i]) + "/")


def slug(heading: str) -> str:
    text = re.sub(r"[`*_]", "", heading.strip().lower())
    text = re.sub(r"[^\w\- ]", "", text)
    return text.replace(" ", "-")


def anchors(path: Path) -> set[str]:
    found = set()
    in_code = False
    for line in path.read_text(encoding="utf-8").splitlines():
        if line.startswith("```"):
            in_code = not in_code
        elif not in_code and line.startswith("#"):
            found.add(slug(line.lstrip("#")))
    return found


def exists_as_end(path: str) -> bool:
    if path.endswith("/"):
        return any(d == path or d.endswith("/" + path) for d in dirs)
    return any(f == path or f.endswith("/" + path) for f in files)


problems = []
for doc in DOCS:
    here = ROOT / doc
    if not here.exists():
        continue
    in_code = False
    for n, line in enumerate(here.read_text(encoding="utf-8").splitlines(), 1):
        if line.startswith("```"):
            in_code = not in_code
            continue
        if in_code:
            continue
        for target in LINK.findall(line):
            if re.match(r"^[a-z]+:", target):
                continue
            file_part, _, anchor = target.partition("#")
            dest = (here.parent / file_part).resolve() if file_part else here
            if not dest.exists():
                problems.append(f"{doc}:{n}: link to a missing file: {target}")
            elif anchor and dest.is_file() and dest.suffix == ".md" and anchor not in anchors(dest):
                problems.append(f"{doc}:{n}: link to a missing heading: {target}")
        if doc.startswith(HISTORY):
            continue
        for code in CODE.findall(line):
            for word in code.split():
                word = word.lstrip("(").rstrip(",.;:)")
                if PATH.match(word) and not NOT_PATHS.search(word) and not exists_as_end(word):
                    problems.append(f"{doc}:{n}: no such file or folder: {word}")

if problems:
    print("documents point at what does not exist (docs/playbooks/workflow.md, Done means checked):")
    print("\n".join(problems))
    sys.exit(1)
print(f"documents: links and paths in {len(DOCS)} files exist")
