#!/usr/bin/env python3
"""Checks the links to the documentation: those between its pages lead to a
file and a heading that exist, and those from outside (the program, the
packages, the issue form) go to main, the last release, not to dev, which
may describe what is not released yet."""
import pathlib
import re
import sys

root = pathlib.Path(__file__).resolve().parent.parent
skip = {"target", ".git", "dist"}
files = [p for p in root.rglob("*") if p.is_file() and not skip & set(p.relative_to(root).parts)]
bad = []


def anchors(page):
    text = re.sub(r"^```.*?^```", "", page.read_text(), flags=re.S | re.M)
    seen = {}
    for title in re.findall(r"^#+ +(.*?) *$", text, re.M):
        title = re.sub(r"\[([^]]*)\]\([^)]*\)", r"\1", title).lower()
        slug = re.sub(r"[^\w\- ]", "", title).replace(" ", "-")
        n = seen[slug] = seen.get(slug, -1) + 1
        yield f"{slug}-{n}" if n else slug


def check(source, link, target, base):
    path, _, anchor = target.partition("#")
    page = base / path if path else source
    if not page.exists():
        bad.append(f"{source.relative_to(root)}: {link}: no such file")
    elif anchor and page.suffix == ".md" and anchor not in anchors(page):
        bad.append(f"{source.relative_to(root)}: {link}: no such heading")


for f in files:
    try:
        text = f.read_text()
    except UnicodeDecodeError:
        continue
    for link, branch, target in re.findall(r"(github\.com/lomalkin/blessh/(?:blob|tree|raw)/([\w.-]+)/([\w./#-]*))", text):
        if branch == "main":
            check(f, link, target, root)
        elif branch == "dev":
            bad.append(f"{f.relative_to(root)}: {link}: link to main")
    if f.suffix == ".md":
        text = re.sub(r"^```.*?^```", "", text, flags=re.S | re.M)
        for link in re.findall(r"\]\(([^)\s]+)\)", text):
            if not re.match(r"[a-z]+:", link):
                check(f, link, link, f.parent)

print("\n".join(bad) or "links: ok")
sys.exit(bool(bad))
