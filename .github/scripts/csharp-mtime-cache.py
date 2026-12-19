#!/usr/bin/env python3

import hashlib
import json
import os
import shutil
import sys

ROOTS = [
    "baml_language/sdks/csharp",
    "baml_language/sdk_tests/crates/csharp",
    "baml_language/crates/bridge_ctypes/types",
]
EXCLUDED_DIR_NAMES = {"bin", "obj", ".baml"}
MANIFEST = os.path.expanduser("~/.baml-csharp-ci/manifest.json")
BACKDATED_MTIME = 946_684_800


def remove_build_outputs():
    removed = 0
    for root in ROOTS[:2]:
        for dirpath, dirnames, _ in os.walk(root, topdown=True):
            for name in list(dirnames):
                if name not in {"bin", "obj"}:
                    continue
                shutil.rmtree(os.path.join(dirpath, name))
                dirnames.remove(name)
                removed += 1
    print(f"removed {removed} cached bin/obj directories after input changes")


def tracked_files():
    for root in ROOTS:
        for dirpath, dirnames, filenames in os.walk(root):
            dirnames[:] = sorted(d for d in dirnames if d not in EXCLUDED_DIR_NAMES)
            for name in sorted(filenames):
                yield os.path.join(dirpath, name).replace(os.sep, "/")


def digest(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def record():
    manifest = {path: digest(path) for path in tracked_files()}
    os.makedirs(os.path.dirname(MANIFEST), exist_ok=True)
    with open(MANIFEST, "w") as f:
        json.dump(manifest, f, indent=0)
    print(f"recorded {len(manifest)} files")


def is_generated_fixture_client(path):
    prefix = ROOTS[1] + "/"
    if not path.startswith(prefix):
        return False
    parts = path[len(prefix):].split("/")
    return len(parts) >= 3 and parts[1] == "baml_sdk"


def restore(before_codegen=False):
    if not os.path.exists(MANIFEST):
        print("no manifest from a previous run; leaving all mtimes fresh")
        return
    with open(MANIFEST) as f:
        manifest = json.load(f)
    backdated = 0
    changed = []
    missing = []
    deferred = []
    for path, want in manifest.items():
        try:
            if digest(path) == want:
                os.utime(path, (BACKDATED_MTIME, BACKDATED_MTIME))
                backdated += 1
            else:
                changed.append(path)
        except FileNotFoundError:
            if before_codegen and is_generated_fixture_client(path):
                deferred.append(path)
            else:
                missing.append(path)
        except OSError:
            missing.append(path)
    new = [p for p in tracked_files() if p not in manifest]
    if changed or missing or new:
        remove_build_outputs()
    print(f"backdated {backdated}/{len(manifest)} unchanged files")
    if deferred:
        print(f"deferred {len(deferred)} missing generated client files until after codegen")
    for label, paths in (("changed", changed), ("missing", missing), ("new", new)):
        if not paths:
            continue
        by_prefix = {}
        for p in paths:
            prefix = "/".join(p.split("/")[:6])
            by_prefix[prefix] = by_prefix.get(prefix, 0) + 1
        print(f"{label}: {len(paths)} files")
        for prefix, count in sorted(by_prefix.items(), key=lambda kv: -kv[1])[:15]:
            print(f"  {count:5d}  {prefix}")
        for p in paths[:8]:
            print(f"    e.g. {p}")


def main():
    actions = {
        "record": record,
        "restore": restore,
        "restore-before-codegen": lambda: restore(before_codegen=True),
    }
    if len(sys.argv) != 2 or sys.argv[1] not in actions:
        sys.exit(f"usage: {sys.argv[0]} {{record|restore|restore-before-codegen}}")
    actions[sys.argv[1]]()


if __name__ == "__main__":
    main()
