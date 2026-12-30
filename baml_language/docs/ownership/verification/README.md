# Checking the ownership rules

Results are in `../ownership.md`, under "How this was checked".

| Folder | What it does | Run |
| --- | --- | --- |
| `model/` | `checker.py` applies the rules. `interp.py` runs programs and watches memory, sharing only the parser. | `python3 doc_test.py`, `python3 dyn_doc.py`, `python3 t.py`, `python3 tdefer.py` |
| `model/` | Every small program, then each rule switched off | `python3 evidence.py small 4`, `python3 evidence.py knock` |
| `model/` | Random programs on four cores | `BASE=900 ./run4.sh 240` |
| `rust/` | The snippets rewritten in Rust | `python3 run.py` |
| `lean/` | Proof of the core, Lean 4.24.0, no dependencies | `lean Ownership.lean` |
