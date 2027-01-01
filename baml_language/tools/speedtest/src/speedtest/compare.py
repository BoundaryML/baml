
import sys

from speedtest.fmt import fmt_ms, sig_marker
from speedtest.storage import resolve_ref, results_dir


def _cli_vcs(run_data):
    cli = run_data.get("cli", {}) or {}
    return cli.get("vcs") or cli.get("git") or {}


def cmd_compare(args):
    rdir = results_dir(args)
    a = resolve_ref(rdir, args.a)
    b = resolve_ref(rdir, args.b)

    if not a:
        print(f"ERROR: '{args.a}' not found in {rdir}", file=sys.stderr)
        sys.exit(1)
    if not b:
        print(f"ERROR: '{args.b}' not found in {rdir}", file=sys.stderr)
        sys.exit(1)

    _render_md(args, a, b)


def _render_md(args, a, b):
    a_vcs = _cli_vcs(a)
    b_vcs = _cli_vcs(b)
    a_commit = a_vcs.get("commit", "?")[:7]
    b_commit = b_vcs.get("commit", "?")[:7]

    b_by_name = {w["name"]: w for w in b.get("workloads", [])}

    categories = {}
    for w in [*a.get("workloads", []), *b.get("workloads", [])]:
        cat = w.get("category", "other")
        if cat not in categories:
            categories[cat] = {}
        categories[cat][w["name"]] = None
    cat_workloads = {}
    for cat in categories:
        cat_workloads[cat] = []
        seen = set()
        for w in [*a.get("workloads", []), *b.get("workloads", [])]:
            if w.get("category") == cat and w["name"] not in seen:
                seen.add(w["name"])
                cat_workloads[cat].append(w)

    print(f"## speedtest: `{args.a}` ({a_commit}) → `{args.b}` ({b_commit})")
    if a_vcs.get("message"):
        print(f"> before: {a_vcs['message'][:80]}")
    if b_vcs.get("message"):
        print(f"> after: {b_vcs['message'][:80]}")
    print()

    faster = slower = unch = 0

    for cat, workloads in cat_workloads.items():
        if args.filter and not any(
            any(f.lower() in w["name"].lower() for f in args.filter) for w in workloads
        ):
            continue

        print(f"### {cat}")
        print()
        extra_runners = []
        for runner in ("python", "node", "bun"):
            has_it = any(
                (w.get("results") or {}).get(runner) is not None
                for w in [*a.get("workloads", []), *b.get("workloads", [])]
                if w.get("category") == cat
            )
            if has_it:
                extra_runners.append(runner)

        extra_hdrs = "".join(f" {r} | vs baml |" for r in extra_runners)
        extra_seps = "".join(" -------:| -------:|" for _ in extra_runners)
        print(f"| Workload | {args.a} | {args.b} | Change |{extra_hdrs}")
        print(f"|----------|-------:|-------:|-------:|{extra_seps}")

        for wA in workloads:
            name = wA["name"]
            if args.filter and not any(f.lower() in name.lower() for f in args.filter):
                continue
            wB = b_by_name.get(name)
            display = name

            a_baml = (wA.get("results") or {}).get("baml")
            b_baml = (wB.get("results") or {}).get("baml") if wB else None

            a_med = a_baml["med"] if a_baml else None
            b_med = b_baml["med"] if b_baml else None
            a_sd = a_baml.get("sd", 0) if a_baml else 0
            b_sd = b_baml.get("sd", 0) if b_baml else 0

            a_str = fmt_ms(a_med) if a_med else "—"
            b_str = fmt_ms(b_med) if b_med else "—"

            is_sig = sig_marker(b_med, b_sd, a_med, a_sd) if (a_med and b_med) else False
            pct_val = ((b_med - a_med) / a_med * 100) if (a_med and b_med and a_med > 0) else None
            abs_pct = abs(pct_val) if pct_val is not None else 0
            notable = is_sig or abs_pct > 5

            if pct_val is not None:
                sign = "+" if pct_val >= 0 else ""
                pct_str = f"{sign}{pct_val:.1f}%"
                if notable:
                    if pct_val < 0:
                        pct_str = f"**{pct_str}** :arrow_down:"
                        faster += 1
                    else:
                        pct_str = f"**{pct_str}** :arrow_up:"
                        slower += 1
                else:
                    unch += 1
            else:
                pct_str = "—"
                unch += 1

            if args.threshold and abs_pct < args.threshold:
                continue

            extra_cells = ""
            for runner in extra_runners:
                r_data = (wB.get("results") or {}).get(runner) if wB else None
                if not r_data:
                    r_data = (wA.get("results") or {}).get(runner)
                r_ms = fmt_ms(r_data["med"]) if r_data else "—"
                baml_med = b_med if b_med else a_med
                r_med = r_data["med"] if r_data else None
                if baml_med and r_med and r_med > 0:
                    ratio = baml_med / r_med
                    ratio_str = f"{ratio:.1f}x" if ratio < 10 else f"{ratio:.0f}x"
                else:
                    ratio_str = "—"
                extra_cells += f" {r_ms} | {ratio_str} |"

            print(f"| {display} | {a_str} | {b_str} | {pct_str} |{extra_cells}")

        print()

    parts = []
    if faster:
        parts.append(f"**{faster} faster**")
    if slower:
        parts.append(f"**{slower} slower**")
    if unch:
        parts.append(f"{unch} unchanged")
    print(f"Summary: {', '.join(parts)}")
