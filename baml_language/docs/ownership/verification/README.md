# Checking the ownership rules

## What was found

The rules in `../ownership.md` hold up in a model of the language. There is no compiler support yet, so none of this has run on real BAML.

| Check | Result |
| --- | --- |
| Every snippet in the doc, through a checker written from the rules | 161 snippets. All 98 error lines are rejected, and nothing else is. |
| Every program of up to 4 statements, built from 77 kinds of statement | 2,305,226 tried and 525,116 accepted. None went wrong when run. |
| Every program of up to 3 statements, from 90 kinds built around `match`, `if` patterns, list patterns, spreads, optionals, `break`, `continue`, `return` and linked lists, on several choices of path | 1,150,470 tried and 220,547 accepted. None went wrong when run. |
| Random larger programs | 10,066 accepted, about 108,000 statements. None went wrong when run. |
| Small and random programs with tasks, in **every order** the tasks could run, with and without a cancel | 24,861 accepted, and none went wrong. 24,797 were tried in every order. The other 64 have too many orders, so they were cut off after a fixed number of states. The 3,331 without locks, channels, errors or background tasks each gave one result, whatever the order. |
| Each rule switched off in turn | For 27 of 29 rules, some accepted program then goes wrong. Writing `mut` and `own` at a call is there for the reader. Not copying a future rests on the proof below. |
| Every program of up to 3 statements, from 110 kinds built around classes with a `drop`, with `x.drop()` among them | 1,835,130 tried and 146,790 accepted. None went wrong when run. |
| Every program of up to 3 statements, from 92 kinds built around `AnyFunction`, its three kinds and `match` | 927,080 tried and 211,707 accepted. None went wrong when run. With programs of up to 2 statements, some do go wrong without the check at run time, or if `match` ignores the kind. |
| `binding_lifetime`, asked after 211,707 accepted programs | It always said what the checker then allowed. |
| 695 programs with a known answer, in `t.py`, `tdefer.py`, `tnew.py`, `tflow.py`, `treflect.py`, `torder.py` and `schedules/tests.py` | All accepted or rejected as expected, with cleanup in the right order. |
| Every snippet rewritten in Rust | All 161 compile once the error lines are taken out or fixed. Rust rejects 85 of the 98 error lines for the same reason. In 10 this design is stricter, and 3 have no Rust equivalent. |
| Five machine-checked proofs, in Lean | See below. |

"Went wrong" means a separate interpreter saw a dead value used, a value with two owners, something changed while another name held it, or a data race.

Each proof covers its own small language:

- **Ownership.** No dead value is used, nothing has two owners, and nothing changes while someone looks at it.
- **Scopes.** No data races. The result doesn't depend on the order or the number of workers. Nothing outlives its scope.
- **Background tasks.** They never touch anything borrowed from outside, and globals stay safe. It also shows why `await` must use up the future, and why nobody may change a global.
- **Cleanup.** Every `defer` runs exactly once, newest first, also after an error or a cancel, and finds its values alive.
- **Closures.** Each kind is safe to call as often as its type says.

### What isn't covered

- The five proofs aren't joined into one, and nothing ties them to the checker or to a future compiler.
- No proof covers lists built from borrows. That rule rests on the programs above.
- No proof covers full types, or cleanup together with a `Mutex` or a channel. The programs above do combine them.
- Patterns inside patterns weren't tried.
- The model doesn't work out the type of an empty list from what is put in it later. The same goes for a closure's parameter with no type, as in `(g) -> { g(); g(); }`. So it can accept calling a one-time function twice, if it came out of a list written as `own a = [];` or was given to such a closure. A real compiler knows both types.
- The checker is stricter than the rules in one place: it rejects a `throw` written directly in a `defer`.
- `interp.py` doesn't run channels or loops over an iterator. The checker does check them, and `schedules/` runs channels.
- Maps were only tried on small examples, and interfaces not at all. `unknown` was checked for `clone` only. Calls on an `AnyFunction` were tried with positions and with maps, but not with names, defaults or coercion. The rest of reflection is written down but not tried.
- Leaving early was never combined with every order of tasks, or with errors.
- Finding stuck tasks, the exit messages and Ctrl-C are designs. They were only tried in a small experiment that isn't kept here.
- The interpreter runs each class's own `drop`, but the separate one that tries every order of tasks doesn't.
- Wider types, and the sections on unions, reflection and the host were mostly checked by hand.
- The test in the section on `binding_lifetime` was written by hand. The model has no `test` or `assert`. It does check the snippets around it, and the levels in their comments were compared with its answers once.

## How to run it

| Folder | What it does | Run |
| --- | --- | --- |
| `model/` | `checker.py` applies the rules, and `syntax.py` parses. Everything below uses these two. `interp.py` runs programs one statement at a time and watches memory, sharing only the parser. | `python3 doc_test.py`, `python3 dyn_doc.py`, `python3 t.py`, `python3 tdefer.py`, `python3 tnew.py`, `python3 tflow.py`, `python3 treflect.py` |
| `model/` | Every small program with `match`, early exits and linked lists | `python3 tflow.py small 3` |
| `model/` | The same for classes with a `drop`. Add a rule's name to switch it off | `python3 tflow.py drops 3`, `python3 tflow.py drops 2 drop-owns` |
| `model/` | Calls on an `AnyFunction`, and whether `binding_lifetime x` agrees with the checker | `python3 treflect.py small 3`, `python3 treflect.py perm 3` |
| `model/` | The order in which an object and its fields run their `drop` | `python3 torder.py` |
| `model/` | Every small program, then each rule switched off | `python3 evidence.py small 4`, `python3 evidence.py knock` |
| `model/` | Random programs on four cores | `BASE=900 ./run4.sh 75` |
| `schedules/` | `sched.py` runs a program under every order its tasks could take, up to a fixed number of states, with and without a cancel | `python3 tests.py`, `python3 run.py small 3 0/6`, `python3 run.py random 811 60`, `python3 run.py knock` |
| `rust/` | The snippets rewritten in Rust | `python3 run.py` |
| `lean/` | Five separate proofs, Lean 4.24.0, no dependencies | `lean Ownership.lean`, and the same for the others |

The code still calls a `lends` clause `loans` in places, and a background task `detached`.
