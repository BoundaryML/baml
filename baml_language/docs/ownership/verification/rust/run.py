#!/usr/bin/env python3
"""Check every ```baml snippet of ownership.md against rustc's borrow checker.

snippets/NAME.rs       NAME comes from the question or heading above the snippet.
    `code //~ ERR <code> [@earlier] [ELSE replacement]` marks the line the doc calls an error.
    `ERR accepted:<why>` = rustc is known to accept that line.
    Each file is compiled once without its ERR lines (must pass) and once per ERR line (must fail there).
adversarial/[ab]NN.rs  programs that are not in the doc, with the doc's verdict by the letter.
`// doc: <hash> <first line>` ties a case to its snippet; any edit to the snippet is reported. After checking that the
Rust still says the same thing, run with --accept to record the new text.
Exit status is 1 if anything is not as recorded.
"""
import hashlib, json, os, re, subprocess, sys, tempfile, time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
DOC = HERE.parent.parent / "ownership.md"
T0 = time.time()


def doc_blocks():
    """each snippet is named after the question (or heading) above it, so moving it around changes nothing"""
    out, cur, head, sub, seen = {}, None, "start", "", {}
    for i, l in enumerate(DOC.read_text().splitlines(), 1):
        if cur is None:
            m = re.match(r"\*\*(.+?)\*\*", l)
            if l.startswith("#"):
                head, sub = re.sub(r"^#+ [\d. ]*", "", l), ""
            elif m and not l.startswith("**`mut`"):
                sub = m[1]
            if l.startswith("```baml"):
                cur = {"line": i, "first": None, "errs": [], "text": ""}
        elif l.startswith("```"):
            k = head if sub.rstrip(".") in ("", "Simplest form", "The idea") else sub
            k = re.sub(r"[^a-z0-9]+", "_", k.lower()).strip("_")
            k = re.sub(r"^you_want_(to_|the_|a_)?", "", k)[:48].strip("_")
            seen[k] = seen.get(k, 0) + 1
            k += f"_{seen[k]}" if seen[k] > 1 else ""
            if k in out:
                sys.exit(f"lines {out[k]['line']} and {cur['line']} of the doc both give the name {k}: reword one heading")
            out[k], cur = cur, None
        else:
            cur["first"] = cur["first"] or l.strip()
            cur["text"] += " ".join(l.split()) + "\n"
            if "// error" in l:
                cur["errs"].append(i)
    return out


def stamp(b):
    return f"// doc: {hashlib.sha1(b['text'].encode()).hexdigest()[:8]} {b['first']}"


def rustc(src, tmp, name):
    f = Path(tmp) / f"{name}.rs"
    f.write_text(src.replace("../prelude.rs", str(HERE / "prelude.rs")))
    p = subprocess.run(["rustc", "--edition=2021", "--crate-type=lib", "--crate-name=c", "--emit=metadata", "-Awarnings",
                        "--error-format=json", "-o", f"{f}.rmeta", str(f)], capture_output=True, text=True)
    errs = []
    for l in p.stderr.splitlines():
        d = json.loads(l)
        if d.get("level") != "error" or not d["spans"]:
            continue
        code = (d.get("code") or {}).get("code") or ("lifetime" if "lifetime" in d["message"] else "?")
        errs.append((code, [s["line_start"] for s in d["spans"] if s["is_primary"]], d["message"]))
    if (p.returncode != 0) != bool(errs):
        sys.exit(f"{name}: rustc failed oddly:\n{p.stderr}")
    return errs


MARK = re.compile(r"^(?P<code>.*?)\s*//~ ERR (?P<exp>\S+)(?P<early> @earlier)?(?: ELSE (?P<alt>.*))?$")


def main():
    blocks, bad, jobs = doc_blocks(), [], []
    files = {p.stem: p.read_text().splitlines() for p in sorted((HERE / "snippets").glob("*.rs"))}
    for k in sorted(blocks.keys() ^ files.keys()):
        bad.append(f"{k}: in the doc or in snippets/, but not both")
    for k in blocks.keys() & files.keys():
        want = stamp(blocks[k])
        if want not in files[k]:
            if "--accept" in sys.argv:
                files[k] = [want if l.startswith("// doc: ") else l for l in files[k]]
                (HERE / "snippets" / f"{k}.rs").write_text("\n".join(files[k]) + "\n")
            else:
                bad.append(f"{k}: the doc changed, now starts {blocks[k]['first']!r}")
    for k, lines in files.items():
        marks = [(i, m) for i, l in enumerate(lines) if (m := MARK.match(l))]
        if k in blocks and len(marks) != len(blocks[k]["errs"]):
            bad.append(f"{k}: {len(marks)} ERR marks, the doc has {len(blocks[k]['errs'])} errors")
        for keep in [None] + [i for i, _ in marks]:
            src = list(lines)
            for i, m in marks:
                src[i] = m["code"] if i == keep else (m["alt"] or "")
            jobs.append((k, keep, "\n".join(src)))
    adv = {p.stem: p.read_text() for p in sorted((HERE / "adversarial").glob("[ab]*.rs"))}
    with tempfile.TemporaryDirectory() as tmp, ThreadPoolExecutor(os.cpu_count() or 4) as ex:
        res = list(ex.map(lambda j: rustc(j[2], tmp, f"{j[0]}_{j[1]}"), jobs))
        ares = dict(zip(adv, ex.map(lambda a: rustc(adv[a], tmp, a), adv)))

    tally, nerr = {}, 0
    print(f"{'snippet':50} {'doc line':>8}  {'doc says':8} {'rustc says':10} {'code':9} verdict")
    for (k, keep, _), errs in zip(jobs, res):
        b = blocks.get(k, {"line": 0, "errs": []})
        if keep is None:
            line, says, codes = b["line"], "ok", {e[0] for e in errs}
            v = "agree" if not errs else "DIFFERS"
        else:
            nerr += 1
            ks = [i for i, l in enumerate(files[k]) if MARK.match(l)]
            line = (b["errs"] + [0] * 9)[ks.index(keep)]
            m = MARK.match(files[k][keep])
            says, exp, codes = "error", m["exp"], {e[0] for e in errs}
            if exp.startswith("accepted:"):
                v = "DIFFERS, not as recorded" if errs else {"BAML-only": "not-expressible (BAML-only rule: frozen)",
                     "no-clause": "not-expressible (Rust has no lends clause)", "doc-stricter": "differs: doc stricter"}[exp[9:]]
            elif not errs:
                v = "DIFFERS"
            elif codes != {exp}:
                v = f"DIFFERS (wanted {exp})"
            elif m["early"]:
                v = "agree (rustc blames an earlier line)"
            else:
                v = "agree" if all(keep + 1 in e[1] for e in errs) else "DIFFERS (other line)"
        if "DIFFERS" in v:
            bad.append(f"{k}: {v} {errs}")
        tally[v] = tally.get(v, 0) + 1
        print(f"{k:50} {line:>8}  {says:8} {'error' if errs else 'ok':10} {' '.join(sorted(codes)) or '-':9} {v}")
    print(f"\n{len(files)} snippets, {nerr} error lines, {len(jobs)} compiles")
    for v, n in sorted(tally.items()):
        print(f"  {n:3} {v}")

    print(f"\nAdversarial programs\n{'id':4} {'doc':8} {'rustc':6} {'kind'}")
    for a, src in adv.items():
        h = dict(re.findall(r"^// (what|doc|rust|kind): (.*)$", src, re.M))
        got = " ".join(sorted({e[0] for e in ares[a]})) or "ok"
        print(f"{a:4} {h['doc']:8} {got:6} {h['kind']}\n{'':21}{h['what']}")
        if got != h["rust"]:
            bad.append(f"{a}: recorded {h['rust']}, rustc says {got} {ares[a]}")
    print(f"\n{len(adv)} adversarial programs. {time.time() - T0:.1f}s")
    for x in bad:
        print("PROBLEM", x)
    sys.exit(bool(bad))


main()
