"""Fail when a branch drops, replaces or reorders an earlier DEFAULT_HASH_HISTORY entry."""

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SOURCE = "crates/genaimage-core/src/assistant/prompts.rs"
ENTRY = re.compile(r"\(\s*([A-Z][A-Z0-9_]*)\s*,\s*&\[(.*?)\]\s*,?\s*\)", re.DOTALL)
HASH = re.compile(r'"([0-9a-f]{64})"')


def parse_history(source):
    start = source.find("DEFAULT_HASH_HISTORY: &[")
    if start < 0:
        return None
    body = source[start:source.find("\n];", start)]
    return {name: HASH.findall(hashes) for name, hashes in ENTRY.findall(body)}


def git(root, *args):
    done = subprocess.run(["git", *args], cwd=root, capture_output=True, text=True, check=False)
    return done.stdout.strip() if done.returncode == 0 else None


def base_ref(root):
    for candidate in ("origin/main", "main"):
        if git(root, "rev-parse", "--verify", "--quiet", candidate) is None:
            continue
        merge_base = git(root, "merge-base", "HEAD", candidate)
        return merge_base or candidate
    return None


def compare(base, head):
    errors = []
    for name, earlier in base.items():
        current = head.get(name)
        if current is None:
            errors.append(f"template '{name}' lost its whole hash history")
            continue
        missing = [sha for sha in earlier if sha not in current]
        errors.extend(f"template '{name}' dropped earlier hash {sha}" for sha in missing)
        kept = [sha for sha in earlier if sha in current]
        if sorted(kept, key=current.index) != kept:
            errors.append(f"template '{name}' reordered earlier hashes; keep release order")
    return errors


def check(root=ROOT):
    ref = base_ref(root)
    if ref is None:
        print("DEFAULT_HASH_HISTORY guard skipped: no main or origin/main ref (shallow clone? fetch full history).")
        return []
    shown = git(root, "show", f"{ref}:{SOURCE}")
    base = parse_history(shown) if shown is not None else None
    if base is None:
        print(f"DEFAULT_HASH_HISTORY guard skipped: {SOURCE} has no history at {ref[:12]}.")
        return []
    head = parse_history((root / SOURCE).read_text(encoding="utf-8"))
    if head is None:
        return [f"{SOURCE}: DEFAULT_HASH_HISTORY is missing"]
    return [f"{SOURCE} against {ref[:12]}: {error}" for error in compare(base, head)]
