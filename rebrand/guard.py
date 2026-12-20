#!/usr/bin/env python3
"""Refuses an automatic update that got through by dropping tests. The same file is in every fork.

    python3 rebrand/guard.py BASE HEAD     # BASE is our branch before the update, HEAD after it

Refused: a test that both we and upstream still had is gone, a test we ran is now ignored, a test
was added to the skip list, or the update changed the fixer's scripts or how it is verified.
It cannot tell whether an assertion was weakened. Standard library only.
"""
import collections
import json
import re
import subprocess
import sys

PROTECTED = ["apply.py", "fixer.sh", "guard.py", "nim_fix.py", "release.sh", "resolve.md", "upstream.py",
             "upstream_fails.py"]
FIXED_KEYS = ["repo", "branch", "follows", "runner", "conflicts", "verify"]
TEST = re.compile(
    r"^[ \t]*((?:#\[[^\n]*\]\s*|//[^\n]*\n\s*)+)(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+(\w+)", re.M)


def git(*args, data=None):
    return subprocess.run(["git", *args], input=data, capture_output=True, check=True).stdout


def tests(rev):
    """(how many tests of each name, how many of them are ignored) in every .rs file of rev."""
    blobs = []
    for line in git("ls-tree", "-r", rev).decode("utf-8", "replace").split("\n"):
        meta, _, path = line.partition("\t")
        if path.endswith(".rs"):
            blobs.append(meta.split()[2])
    out = git("cat-file", "--batch", data=("\n".join(blobs) + "\n").encode())
    found, ignored, at = collections.Counter(), collections.Counter(), 0
    for _ in blobs:
        end = out.index(b"\n", at)
        size = int(out[at:end].split()[2])
        text = out[end + 1:end + 1 + size].decode("utf-8", "replace")
        at = end + 2 + size
        for attrs, name in TEST.findall(text):
            lines = [a.strip() for a in attrs.split("\n") if a.strip().startswith("#[")]
            joined = " ".join(lines)
            if re.search(r"#\[(\w+::)?test\b", joined):
                found[name] += 1
                if "#[ignore" in joined:
                    ignored[name] += 1
    return found, ignored


def config(rev):
    return json.loads(git("show", f"{rev}:rebrand/upstream.json"))


def main(base, head):
    problems = []
    base = git("merge-base", base, head).decode().strip()  # main may have moved on
    changed = git("diff", "--name-only", base, head, "--", "rebrand", ".cargo/config.toml").decode().split()
    merges = git("rev-list", "--merges", "--reverse", "--first-parent", f"{base}..{head}").decode().split()
    if not merges:
        print("No upstream merge found to check.")
        return 1
    theirs = f"{merges[0]}^2"
    for f in changed:
        if f.startswith("rebrand/") and f.split("/", 1)[1] in PROTECTED:
            problems.append(f"{f} was changed")
    old, new = config(base), config(head)
    problems += [f"upstream.json: \"{k}\" was changed" for k in FIXED_KEYS if old.get(k) != new.get(k)]
    problems += [f"upstream.json: \"{s}\" was added to the skip list"
                 for s in new.get("skip", []) if s not in old.get("skip", [])]
    ours, ours_ignored = tests(base)
    up, up_ignored = tests(theirs)
    now, now_ignored = tests(head)
    for name in sorted(ours):
        if now[name] < min(ours[name], up[name]):
            problems.append(f"test removed: {name}")
        elif now_ignored[name] > max(ours_ignored[name], up_ignored[name]):
            problems.append(f"test newly ignored: {name}")
    for p in problems:
        print(f"- {p}")
    if not problems:
        print(f"No test dropped: {sum(now.values())} tests, {sum(now_ignored.values())} ignored.")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:3]))
