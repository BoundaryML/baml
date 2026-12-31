# Checking the ownership rules

Results are in `../ownership.md`, under "How this was checked".

| Folder | What it does | Run |
| --- | --- | --- |
| `model/` | `checker.py` applies the rules, and `syntax.py` parses. Everything below uses these two. `interp.py` runs programs one statement at a time and watches memory, sharing only the parser. | `python3 doc_test.py`, `python3 dyn_doc.py`, `python3 t.py`, `python3 tdefer.py`, `python3 tnew.py`, `python3 tflow.py`, `python3 treflect.py` |
| `model/` | Every small program with `match`, early exits and linked lists | `python3 tflow.py small 3` |
| `model/` | The same for classes with a `drop`. Add a rule's name to switch it off | `python3 tflow.py drops 3`, `python3 tflow.py drops 2 drop-owns` |
| `model/` | Calls on an `AnyFunction`, and whether `binding_lifetime x` agrees with the checker | `python3 treflect.py small 3`, `python3 treflect.py perm 3` |
| `model/` | Every small program, then each rule switched off | `python3 evidence.py small 4`, `python3 evidence.py knock` |
| `model/` | Random programs on four cores | `BASE=900 ./run4.sh 75` |
| `schedules/` | `sched.py` runs a program under every order its tasks could take, with and without a cancel | `python3 tests.py`, `python3 run.py small 3 0/6`, `python3 run.py random 811 60`, `python3 run.py knock` |
| `rust/` | The snippets rewritten in Rust | `python3 run.py` |
| `lean/` | Five separate proofs, Lean 4.24.0, no dependencies | `lean Ownership.lean`, and the same for the others |

The code still calls a `lends` clause `loans` in places, and a background task `detached`.
