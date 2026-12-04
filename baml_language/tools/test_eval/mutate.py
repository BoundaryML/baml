#!/usr/bin/env python3
"""List mutation sites in a BAML project's production code, as JSONL.

    mutate.py PROJECT_DIR GRAPH_JSON > sites.jsonl

Tokens come from the real lexer (`lex_dump`), so strings and comments are
never mutated. GRAPH_JSON is `baml testquality --dump-graph` output: each site
is attributed to the innermost declaration containing it, and sites inside
tests, or in `*_test.baml` / `ns_oracle/` files (test infrastructure), are
skipped. Operators (test-shadowing-evaluation-plan.md, Step 1):

  rel    ==<->!=, <<-><=, ><->>=
  logic  &&<->||
  arith  +<->-, +=<->-=, *<->/
  const  integer n -> n+1, n-1, 0; true<->false
  neg    if/while condition -> !(cond)
  del    delete a one-line statement ending in `;`

ponytail: token- and line-level, no tree. Sites that don't type-check are
cheap to discard (`baml check`, ~2 s), so precision here isn't worth a parser
walk. Return-value replacement is left out: without types most replacements
wouldn't compile, and `true<->false` already covers boolean returns.

Each site: {id, file, start, end, original, replacement, op, decl, decl_kind}.
`apply(text, site)` is the only way the driver edits a file.
"""
import hashlib
import json
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
LEX = os.path.join(HERE, "lex_dump", "target", "release", "lex_dump")
TRIVIA = {"Whitespace", "Newline", "LineComment", "BlockComment", "DocComment"}
SWAP = {
    "EqualsEquals": ("==", "!=", "rel"), "NotEquals": ("!=", "==", "rel"),
    "LessEquals": ("<=", "<", "rel"),
    "AndAnd": ("&&", "||", "logic"), "OrOr": ("||", "&&", "logic"),
    "Plus": ("+", "-", "arith"), "Minus": ("-", "+", "arith"),
    "PlusEquals": ("+=", "-=", "arith"), "MinusEquals": ("-=", "+=", "arith"),
    "Star": ("*", "/", "arith"), "Slash": ("/", "*", "arith"),
    "True": ("true", "false", "const"), "False": ("false", "true", "const"),
}
OPEN, CLOSE = {"LParen", "LBracket", "LBrace"}, {"RParen", "RBracket", "RBrace"}


def apply(data, site):
    """File bytes `data` with `site` applied (offsets are bytes); checks the
    site still matches."""
    a, b = site["start"], site["end"]
    if data[a:b] != site["original"].encode():
        raise ValueError(f"site {site['id']} no longer matches {site['file']}")
    return data[:a] + site["replacement"].encode() + data[b:]


def is_production(rel):
    return not rel.endswith("_test.baml") and "/ns_oracle/" not in "/" + rel


def sites_in(data, toks):
    """(start, end, original, replacement, op) for one file's bytes and tokens."""
    text = _Bytes(data)
    code = [t for t in toks if t[0] not in TRIVIA]
    for i, (kind, a, b) in enumerate(code):
        nxt = code[i + 1] if i + 1 < len(code) else None
        prev = code[i - 1] if i else None
        if kind in SWAP:
            orig, rep, op = SWAP[kind]
            yield a, b, orig, rep, op
        elif kind == "Less":
            yield a, b, "<", "<=", "rel"
        elif kind == "Greater":
            # `>=` lexes as `>` `=` (generics); `>` alone can close one.
            if nxt and nxt[0] == "Equals" and nxt[1] == b:
                yield a, nxt[2], ">=", ">", "rel"
            elif not (prev and prev[0] == "Greater" and prev[2] == a):
                yield a, b, ">", ">=", "rel"
        elif kind == "Integer":
            s = text[a:b]
            try:
                n = int(s.replace("_", ""), 0)
            except ValueError:
                continue
            for m in {n + 1, n - 1, 0} - {n}:
                if m >= 0:
                    yield a, b, s, str(m), "const"
        elif kind in ("If", "While") and nxt and nxt[0] != "Let":
            # The condition runs to the `{` at depth 0.
            depth, j = 0, i + 1
            while j < len(code):
                k = code[j][0]
                if k == "LBrace" and depth == 0:
                    break
                depth += (k in OPEN) - (k in CLOSE)
                j += 1
            if j < len(code) and j > i + 1:
                ca, cb = code[i + 1][1], code[j - 1][2]
                yield ca, cb, text[ca:cb], f"!({text[ca:cb]})", "neg"
    # One-line statements: `x = …;`, `f(…);`, never `let`/`return`.
    line_start = 0
    for line in data.splitlines(keepends=True):
        body = line.strip()
        if (body.endswith(b";") and not body.startswith((b"let ", b"return", b"//", b"}"))
                and body.count(b"(") == body.count(b")") and body.count(b"{") == body.count(b"}")):
            a = line_start + line.index(body)
            yield a, a + len(body), body.decode(), "", "del"
        line_start += len(line)


class _Bytes:
    """Byte-offset slicing that yields str, so `text[a:b]` reads naturally."""
    def __init__(self, data):
        self.data = data

    def __getitem__(self, s):
        return self.data[s].decode()


def main(project, graph_path):
    graph = json.load(open(graph_path))
    src = os.path.join(project, "baml_src")
    by_file = {}
    for n in graph["nodes"]:
        by_file.setdefault(n["file"], []).append(n)
    files = sorted(
        os.path.relpath(os.path.join(d, f), project)
        for d, _, fs in os.walk(src) for f in fs if f.endswith(".baml"))
    files = [f for f in files if is_production(os.path.relpath(f, "baml_src"))]
    out = subprocess.run([LEX, *(os.path.join(project, f) for f in files)],
                         check=True, capture_output=True, text=True).stdout
    for rel, line in zip(files, out.splitlines()):
        toks = json.loads(line)["tokens"]
        data = open(os.path.join(project, rel), "rb").read()
        for a, b, orig, rep, op in sites_in(data, toks):
            inside = [n for n in by_file.get(rel, []) if n["start"] <= a and b <= n["end"]]
            if not inside:
                continue  # outside every declaration
            decl = min(inside, key=lambda n: n["end"] - n["start"])
            if decl["kind"] in ("test", "testset"):
                continue
            ident = hashlib.sha1(f"{rel}:{a}:{b}:{rep}".encode()).hexdigest()[:12]
            print(json.dumps({
                "id": ident, "file": rel, "start": a, "end": b,
                "original": orig, "replacement": rep, "op": op,
                "decl": decl["key"], "decl_kind": decl["kind"],
            }))


if __name__ == "__main__":
    main(*sys.argv[1:3])
