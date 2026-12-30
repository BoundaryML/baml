/-
  The escape hatch from structured concurrency: detached (background) tasks, `Mutex`, channels and
  `await`, on an M:N scheduler. Companion to `Ownership.lean`; rules from `../../ownership.md`.

  Lean 4 (v4.24.0), no Mathlib, no lake:   lean Background.lean

  Layout
    1. The runtime: a shared memory of places, tasks, workers, and what one step does.
       It copies references without asking whether that is wise. It knows no ownership rules.
    2. The compiler: a computable checker that looks at one task body at a time.
    3. What "goes wrong" means, said only in terms of the runtime.
    4. The invariant and its proof.
    5. Main theorems.
    6. Accepted programs, with runs; relaxed rules, each with a bad run.

  Both the runtime and the checker take a `Rules` record. `strict` is the design. Every
  counterexample is the same model with one switch flipped.

  How the doc's language maps to the statements here
    * A value passes from one owner to another through the task's "wire", so an operation can be
      cancelled halfway. `own x = y` is `load y; land x`. `c.send(own x)` is `load x; park c`.
      `own x = c.receive()` is `pull c; land x`. `own x = await f` is `join f; land x`.
      `own m = Mutex.new(y)` is `load y; mutex m`. `y.f = x` is `load x; store y`.
      `own x = y.remove(i)` is `pluck y; land x`.
    * No field paths. `borrow`, `acc`, `store`, `pluck`, `lock` ... name a variable, and the run may
      pick ANY place inside it. The checker locks whole variables. (Per-field locking: Ownership.lean.)
    * The end of a block is written out as `drop`s. A call is its body written out, so a function that
      loans out a lock is a borrow taken from a guard which stays alive behind it.
    * `scope { spawn |mut y| {..} }` is `borrow mut h y; spawn (some s) .. [h] ..; wait s; drop h`.
    * A detached task is attached to one process-wide scope: the program exits only when every task is
      over (`Step.exit`). Task 0 stands for the process. It runs nothing and its variables are the
      globals: `immortal g = x` is `load x; leak g`, done once, and `glob m x g` is `borrow x = g` in
      any body of any task, with nothing in a capture list or signature to show for it.
    * ASSUMED of the runtime: every capture gets a slot of its own in the new task's frame. If the task
      shared the spawner's slot, reusing the name in the spawner would change the task's value.
    * Any task may fail at any moment. That stands for cancellation, a panic (including locking a box
      you hold), a throw, a closed channel, or awaiting a task that failed.

  Not modelled: types (a statement whose value has the wrong shape just never runs), the contents of
  numbers and strings, views with several parts, `defer` code, `catch`, `once` closures, weak memory
  (steps interleave; `no_race` is what justifies that), termination, deadlock.
-/
set_option autoImplicit false
set_option linter.unusedVariables false
set_option linter.unusedSimpArgs false

namespace Bg

/-! ## 1. The runtime -/

abbrev Var := Nat
/-- a variable of a task: (task, name) -/
abbrev VId := Nat × Nat

inductive Mode | shr | mut
deriving DecidableEq, Repr

/-- A place in shared memory. -/
inductive Pos
  | var (v : VId)          -- a variable of a task's frame
  | fld (l i : Nat)        -- slot `i` of object `l`
  | box (b : Nat)          -- inside Mutex `b`
  | slot (c k : Nat)       -- the `k`-th message ever sent on channel `c`
  | res (f : Nat)          -- the result of task `f`, waiting in its future
  | wire (t : Nat)         -- a value task `t` is in the middle of handing over
deriving DecidableEq, Repr

/-- What a place holds. Everything but `nul` and `num` is a plain reference, freely copyable by the
    machine. -/
inductive Val
  | nul | num
  | obj (l : Nat) | fut (f : Nat)
  | mtx (b : Nat) | chan (c : Nat)
  | ref (m : Mode) (p : Pos)     -- a borrow of a place
  | grd (m : Mode) (b : Nat)     -- what `lock()` returned
deriving DecidableEq, Repr

inductive Stmt
  | skip
  | seq (a b : Stmt)
  | ite (a b : Stmt)
  | loop (b : Stmt)
  /-- look at (`shr`) or change (`mut`) something inside `y` -/
  | acc (m : Mode) (y : Var)
  | new (x : Var)
  /-- copy a number or a handle found inside `y` -/
  | copy (x y : Var)
  /-- `borrow x = y...`. If `y` holds a future this waits for the result and looks at it in place. -/
  | borrow (m : Mode) (x y : Var)
  | drop (x : Var)
  | load (x : Var) | land (x : Var) | store (y : Var) | pluck (y : Var)
  | mutex (x : Var) | chan (x : Var)
  | lock (m : Mode) (x y : Var)
  | park (y : Var) | pull (y : Var) | join (y : Var)
  /-- `own f = spawn |own ys, borrowed hs| { body; r }`.
      `d = none`: `spawn detached`. `d = some s`: a task of scope `s`. -/
  | spawn (d : Option Nat) (f : Var) (ys hs : List Var) (r : Var) (body : Stmt)
  /-- end of `scope s`: wait for its tasks -/
  | wait (s : Nat)
  /-- `immortal g = <the value on the wire>` -/
  | leak (g : Var)
  /-- `borrow x = g...`, `g` a global; waits until `g` has been initialised -/
  | glob (m : Mode) (x g : Var)
deriving DecidableEq, Repr

/-- What happens when a task locks a box it already holds. -/
inductive Relock
  | panic    -- the design
  | looks    -- allowed if every hold, old and new, is only a look
  | always   -- reentrant, like today's `baml.sync.atomic`
deriving DecidableEq

structure Rules where
  relock   : Relock
  /-- the lock remembers the worker thread instead of the task -/
  byWorker : Bool
  /-- `await` may be repeated and returns the same object each time -/
  again    : Bool
  /-- a detached task may capture a borrow -/
  capture  : Bool
  /-- a borrow may be sent on a channel or put in a Mutex -/
  payload  : Bool
  /-- a global may be borrowed for change -/
  globMut  : Bool

/-- the design in the doc -/
def strict : Rules := ⟨.panic, false, false, false, false, false⟩

/-- rule sets the safety proof covers -/
def Rules.OK (R : Rules) : Prop :=
  (R.relock = .panic ∨ (R.relock = .looks ∧ R.byWorker = false)) ∧
  R.again = false ∧ R.capture = false ∧ R.payload = false ∧ R.globMut = false

/-- `proc` is the process itself -/
inductive TSt | none | run | unwind | done | proc
deriving DecidableEq, Repr

def TSt.active : TSt → Prop | .run => True | .unwind => True | .proc => True | _ => False

abbrev Mem := Pos → Val

def upd {α β : Type} [DecidableEq α] (f : α → β) (a : α) (b : β) : α → β := fun x => if x = a then b else f x

structure State where
  mem   : Mem
  nxt   : Nat
  /-- lock table: which guards hold box `b`, and on which worker each was taken -/
  holds : Nat → List (VId × Nat)
  hd    : Nat → Nat
  tl    : Nat → Nat
  st    : Nat → TSt
  code  : Nat → List Stmt
  ret   : Nat → Var
  /-- the task whose scope waits for this one; `none` for a detached task -/
  par   : Nat → Option Nat
  tag   : Nat → Nat
  /-- family: a detached task starts a new one, a scoped task joins its parent's -/
  grp   : Nat → Nat
  /-- which task each worker thread is running -/
  on    : Nat → Option Nat

/-- `B` is directly inside `P`: a slot of the object there, or the result of the future there.
    Handles are not followed. -/
def Child (μ : Mem) (P B : Pos) : Prop :=
  (∃ l i, μ P = .obj l ∧ B = .fld l i) ∨ (∃ f, μ P = .fut f ∧ B = .res f)

inductive Inside (μ : Mem) (A : Pos) : Pos → Prop
  | refl : Inside μ A A
  | step {P B} : Inside μ A P → Child μ P B → Inside μ A B

/-- the place a variable stands for -/
def tgt (μ : Mem) (v : VId) : Pos :=
  match μ (.var v) with
  | .ref _ p => p
  | .grd _ b => .box b
  | _ => .var v

/-- the machine picks a place inside `y` that holds something -/
def Pick (σ : State) (t : Nat) (y : Var) (Q : Pos) : Prop :=
  Inside σ.mem (tgt σ.mem (t, y)) Q ∧ σ.mem Q ≠ .nul

def Val.lin : Val → Bool | .obj _ => true | .fut _ => true | _ => false
def Val.isRef : Val → Bool | .ref _ _ => true | .grd _ _ => true | _ => false

/-- hand the captured variables over, one at a time -/
def capMove (t c : Nat) : List Var → Mem → Mem
  | [], μ => μ
  | y :: ys, μ => capMove t c ys (upd (upd μ (.var (t, y)) .nul) (.var (c, y)) (μ (.var (t, y))))

/-- a scoped task gets a copy of the borrow; the parent's own copy stays, locked by the checker -/
def capLend (t c : Nat) : List Var → Mem → Mem
  | [], μ => μ
  | h :: hs, μ => capLend t c hs (upd μ (.var (c, h)) (μ (.var (t, h))))

/-- a frame is popped -/
def clear (t : Nat) (μ : Mem) : Mem
  | .var v => if v.1 = t then .nul else μ (.var v)
  | .wire t' => if t' = t then .nul else μ (.wire t')
  | P => μ P

def unlock (p : VId → Bool) (h : Nat → List (VId × Nat)) : Nat → List (VId × Nat) :=
  fun b => (h b).filter fun e => !p e.1

/-- does the lock table think that `t`, running on `w`, already has this hold? -/
def mine (R : Rules) (w t : Nat) (e : VId × Nat) : Prop := if R.byWorker then e.2 = w else e.1.1 = t

def mayRelock (R : Rules) (μ : Mem) (m : Mode) (b : Nat) (es : List (VId × Nat)) : Prop :=
  R.relock = .always ∨ (R.relock = .looks ∧ m = .shr ∧ ∀ e, e ∈ es → μ (.var e.1) = .grd .shr b)

/-- Task `t`, running on worker `w`, does its next statement. A statement that can't proceed (box held
    by another task, empty channel, future not ready, scope still busy) has no step: the task waits. -/
inductive Act (R : Rules) (w t : Nat) (σ : State) : State → Prop
  | skip {k} : σ.code t = .skip :: k → Act R w t σ { σ with code := upd σ.code t k }
  | seq {a b k} : σ.code t = .seq a b :: k → Act R w t σ { σ with code := upd σ.code t (a :: b :: k) }
  | iteL {a b k} : σ.code t = .ite a b :: k → Act R w t σ { σ with code := upd σ.code t (a :: k) }
  | iteR {a b k} : σ.code t = .ite a b :: k → Act R w t σ { σ with code := upd σ.code t (b :: k) }
  | loopOut {b k} : σ.code t = .loop b :: k → Act R w t σ { σ with code := upd σ.code t k }
  | loopIn {b k} : σ.code t = .loop b :: k → Act R w t σ { σ with code := upd σ.code t (b :: .loop b :: k) }
  | acc {m y k Q} : σ.code t = .acc m y :: k → Pick σ t y Q → Act R w t σ { σ with code := upd σ.code t k }
  | new {x k} : σ.code t = .new x :: k →
      Act R w t σ { σ with mem := upd σ.mem (.var (t, x)) (.obj σ.nxt), nxt := σ.nxt + 1, code := upd σ.code t k }
  | copy {x y k Q} : σ.code t = .copy x y :: k → Pick σ t y Q → (σ.mem Q).lin = false → (σ.mem Q).isRef = false →
      Act R w t σ { σ with mem := upd σ.mem (.var (t, x)) (σ.mem Q), code := upd σ.code t k }
  | borrow {m x y k Q} : σ.code t = .borrow m x y :: k → Pick σ t y Q →
      Act R w t σ { σ with mem := upd σ.mem (.var (t, x)) (.ref m Q), code := upd σ.code t k }
  /-- ending a guard opens its lock -/
  | drop {x k} : σ.code t = .drop x :: k →
      Act R w t σ { σ with mem := upd σ.mem (.var (t, x)) .nul,
                           holds := unlock (fun v => decide (v = (t, x))) σ.holds, code := upd σ.code t k }
  | load {x k} : σ.code t = .load x :: k →
      Act R w t σ { σ with mem := upd (upd σ.mem (.var (t, x)) .nul) (.wire t) (σ.mem (.var (t, x))),
                           code := upd σ.code t k }
  | land {x k} : σ.code t = .land x :: k →
      Act R w t σ { σ with mem := upd (upd σ.mem (.wire t) .nul) (.var (t, x)) (σ.mem (.wire t)),
                           code := upd σ.code t k }
  /-- the old value there is thrown away -/
  | store {y k Q} : σ.code t = .store y :: k → Pick σ t y Q →
      Act R w t σ { σ with mem := upd (upd σ.mem (.wire t) .nul) Q (σ.mem (.wire t)), code := upd σ.code t k }
  | pluck {y k Q} : σ.code t = .pluck y :: k → Pick σ t y Q →
      Act R w t σ { σ with mem := upd (upd σ.mem Q .num) (.wire t) (σ.mem Q), code := upd σ.code t k }
  | mutex {x k} : σ.code t = .mutex x :: k →
      Act R w t σ { σ with mem := upd (upd (upd σ.mem (.wire t) .nul) (.box σ.nxt) (σ.mem (.wire t)))
                                    (.var (t, x)) (.mtx σ.nxt),
                           nxt := σ.nxt + 1, code := upd σ.code t k }
  | chan {x k} : σ.code t = .chan x :: k →
      Act R w t σ { σ with mem := upd σ.mem (.var (t, x)) (.chan σ.nxt), nxt := σ.nxt + 1,
                           hd := upd σ.hd σ.nxt 0, tl := upd σ.tl σ.nxt 0, code := upd σ.code t k }
  | lockFree {m x y k Q b} : σ.code t = .lock m x y :: k → Pick σ t y Q → σ.mem Q = .mtx b → σ.holds b = [] →
      Act R w t σ { σ with mem := upd σ.mem (.var (t, x)) (.grd m b), holds := upd σ.holds b [((t, x), w)],
                           code := upd σ.code t k }
  | lockAgain {m x y k Q b} : σ.code t = .lock m x y :: k → Pick σ t y Q → σ.mem Q = .mtx b →
      (∀ e, e ∈ σ.holds b → mine R w t e) → mayRelock R σ.mem m b (σ.holds b) →
      Act R w t σ { σ with mem := upd σ.mem (.var (t, x)) (.grd m b),
                           holds := upd σ.holds b (((t, x), w) :: σ.holds b), code := upd σ.code t k }
  | park {y k Q c} : σ.code t = .park y :: k → Pick σ t y Q → σ.mem Q = .chan c →
      Act R w t σ { σ with mem := upd (upd σ.mem (.wire t) .nul) (.slot c (σ.tl c)) (σ.mem (.wire t)),
                           tl := upd σ.tl c (σ.tl c + 1), code := upd σ.code t k }
  /-- closed, full or timed out, and the sender handled the error: the value is thrown away -/
  | parkLost {y k} : σ.code t = .park y :: k →
      Act R w t σ { σ with mem := upd σ.mem (.wire t) .nul, code := upd σ.code t k }
  | pull {y k Q c} : σ.code t = .pull y :: k → Pick σ t y Q → σ.mem Q = .chan c → σ.hd c < σ.tl c →
      Act R w t σ { σ with mem := upd (upd σ.mem (.slot c (σ.hd c)) .nul) (.wire t) (σ.mem (.slot c (σ.hd c))),
                           hd := upd σ.hd c (σ.hd c + 1), code := upd σ.code t k }
  /-- `await` uses up the future -/
  | join {y k f} : R.again = false → σ.code t = .join y :: k → σ.mem (.var (t, y)) = .fut f → σ.mem (.res f) ≠ .nul →
      Act R w t σ { σ with mem := upd (upd (upd σ.mem (.var (t, y)) .nul) (.res f) .nul) (.wire t) (σ.mem (.res f)),
                           code := upd σ.code t k }
  /-- relaxed: the future keeps the result and hands out the same reference -/
  | joinAgain {y k f} : R.again = true → σ.code t = .join y :: k → σ.mem (.var (t, y)) = .fut f →
      σ.mem (.res f) ≠ .nul →
      Act R w t σ { σ with mem := upd σ.mem (.wire t) (σ.mem (.res f)), code := upd σ.code t k }
  | spawn {d f ys hs r body k} : σ.code t = .spawn d f ys hs r body :: k →
      Act R w t σ { σ with
        mem := upd (capLend t σ.nxt hs (capMove t σ.nxt ys σ.mem)) (.var (t, f)) (.fut σ.nxt)
        nxt := σ.nxt + 1
        st := upd σ.st σ.nxt .run
        code := upd (upd σ.code σ.nxt [body]) t k
        ret := upd σ.ret σ.nxt r
        par := upd σ.par σ.nxt (d.map fun _ => t)
        tag := upd σ.tag σ.nxt (d.getD 0)
        grp := upd σ.grp σ.nxt (d.elim σ.nxt fun _ => σ.grp t) }
  | wait {s k} : σ.code t = .wait s :: k → (∀ c, σ.par c = some t → σ.tag c = s → ¬ (σ.st c).active) →
      Act R w t σ { σ with code := upd σ.code t k }
  /-- a global is initialised once -/
  | leak {g k} : σ.code t = .leak g :: k → σ.mem (.var (0, g)) = .nul →
      Act R w t σ { σ with mem := upd (upd σ.mem (.wire t) .nul) (.var (0, g)) (σ.mem (.wire t)),
                           code := upd σ.code t k }
  | glob {m x g k Q} : σ.code t = .glob m x g :: k → Inside σ.mem (.var (0, g)) Q → σ.mem Q ≠ .nul →
      Act R w t σ { σ with mem := upd σ.mem (.var (t, x)) (.ref m Q), code := upd σ.code t k }
  /-- the body is over: the result goes into the future, the frame is popped, its locks open -/
  | finish : σ.code t = [] →
      Act R w t σ { σ with mem := upd (clear t σ.mem) (.res t) (σ.mem (.var (t, σ.ret t))),
                           holds := unlock (fun v => decide (v.1 = t)) σ.holds, st := upd σ.st t .done }

inductive Step (R : Rules) (σ : State) : State → Prop
  /-- worker `w` runs one statement of the task it has -/
  | act {w t σ'} : σ.on w = some t → σ.st t = .run → Act R w t σ σ' → Step R σ σ'
  /-- worker `w` puts its task down and picks up another, or none. Any task that no other worker has may
      be picked up, at any moment, so a task can continue on a worker other than the one it began on. -/
  | sched {w o} : (∀ t w', o = some t → σ.on w' = some t → w' = w) → Step R σ { σ with on := upd σ.on w o }
  /-- cancelled, panicked or threw -/
  | fail {t} : σ.st t = .run → Step R σ { σ with st := upd σ.st t .unwind }
  /-- a failed task first waits for the tasks of its scopes, then its frame goes -/
  | reap {t} : σ.st t = .unwind → (∀ c, σ.par c = some t → ¬ (σ.st c).active) →
      Step R σ { σ with mem := clear t σ.mem, holds := unlock (fun v => decide (v.1 = t)) σ.holds,
                        st := upd σ.st t .done }
  /-- the program waits for every task, detached ones too; only then do the globals go -/
  | exit : σ.st 0 = .proc → (∀ t, t ≠ 0 → ¬ (σ.st t).active) →
      Step R σ { σ with mem := clear 0 σ.mem, holds := unlock (fun v => decide (v.1 = 0)) σ.holds,
                        st := upd σ.st 0 .done }

inductive Reach (R : Rules) (σ₀ : State) : State → Prop
  | refl : Reach R σ₀ σ₀
  | step {σ σ'} : Reach R σ₀ σ → Step R σ σ' → Reach R σ₀ σ'

/-- The process, and one task, number 1, about to run `p`. -/
def start (p : Stmt) (r : Var) : State where
  mem | .fld _ _ => .num | _ => .nul
  nxt := 2
  holds := fun _ => []
  hd := fun _ => 0
  tl := fun _ => 0
  st := fun t => if t = 0 then .proc else if t = 1 then .run else .none
  code := fun t => if t = 1 then [p] else []
  ret := fun _ => r
  par := fun _ => none
  tag := fun _ => 0
  grp := fun t => t
  on := fun _ => none

/-! ## 2. The compiler

  It sees one body at a time and only names. A name is dead, an owner, a borrow of another name, a
  borrow lent to a scoped task, a borrow captured from outside, or a lock guard. -/

inductive SK
  | dead | own
  | bor (m : Mode) (y : Var)
  | lent (m : Mode) (y : Var) (s : Nat)
  | ext (m : Mode)
  | grd (m : Mode)
  /-- a borrow of a global -/
  | imm (m : Mode)
deriving DecidableEq, Repr

structure Ctx where
  v    : List SK
  wire : Bool
deriving DecidableEq, Repr

def look (Γ : Ctx) (x : Var) : SK := Γ.v.getD x .dead
def setv (Γ : Ctx) (x : Var) (k : SK) : Ctx := { Γ with v := Γ.v.set x k }

def SK.src : SK → Option Var | .bor _ y => some y | .lent _ y _ => some y | _ => none
def SK.mode : SK → Mode | .bor m _ => m | .lent m _ _ => m | .ext m => m | .grd m => m | .imm m => m | _ => .mut

def req {α : Type} (b : Bool) (o : Option α) : Option α := if b then o else none

/-- Rule 2: to look at `y`, all borrows of `y` must be looks; to change it, there must be none. -/
def kidsOK (Γ : Ctx) (m : Mode) (y : Var) : Bool :=
  Γ.v.all fun k => decide (k.src = some y → m = .shr ∧ k.mode = .shr)

def allows : SK → Mode → Bool
  | .own, _ => true
  | .bor m' _, m | .ext m', m | .grd m', m | .imm m', m => decide (m' = .mut ∨ m = .shr)
  | _, _ => false

def canUse (Γ : Ctx) (m : Mode) (y : Var) : Bool := allows (look Γ y) m && kidsOK Γ m y

/-- `y` is an owner and nothing borrows from it -/
def canGive (Γ : Ctx) (y : Var) : Bool := decide (look Γ y = .own) && kidsOK Γ .mut y

def SK.isBor : SK → Bool | .bor _ _ => true | _ => false

/-- a borrow of a global, free of borrows itself: any task may have it -/
def canShare (Γ : Ctx) (y : Var) : Bool :=
  (match look Γ y with | .imm _ => true | _ => false) && kidsOK Γ .mut y

def decl (Γ : Ctx) (x : Var) (k : SK) : Option Ctx :=
  req (decide (x < Γ.v.length) && decide (look Γ x = .dead)) (some (setv Γ x k))

def SK.captured : SK → SK | .bor m _ => .ext m | k => k

def chkMove (R : Rules) : List Var → Ctx × Ctx → Option (Ctx × Ctx)
  | [], p => some p
  | y :: ys, (Γ, Δ) =>
    req (canGive Γ y || canShare Γ y || (R.capture && (look Γ y).isBor && kidsOK Γ .mut y))
      ((decl Δ y (look Γ y).captured).bind fun Δ' => chkMove R ys (setv Γ y .dead, Δ'))

def chkLend (s : Nat) : List Var → Ctx × Ctx → Option (Ctx × Ctx)
  | [], p => some p
  | h :: hs, (Γ, Δ) =>
    match look Γ h with
    | .bor m y => req (kidsOK Γ .mut h)
        ((decl Δ h (.ext m)).bind fun Δ' => chkLend s hs (setv Γ h (.lent m y s), Δ'))
    | _ => none

/-- at the end of a body only the result is left -/
def final (r : Var) (Γ : Ctx) : Bool :=
  decide (look Γ r = .own) && (List.range Γ.v.length).all (fun x => decide (x = r ∨ look Γ x = .dead)) && !Γ.wire

def SK.unlend (s : Nat) : SK → SK | .lent m y s' => if s' = s then .bor m y else .lent m y s' | k => k

def check (R : Rules) : Stmt → Ctx → Option Ctx
  | .skip, Γ => some Γ
  | .seq a b, Γ => (check R a Γ).bind (check R b)
  | .ite a b, Γ => (check R a Γ).bind fun A => (check R b Γ).bind fun B => req (decide (A = B)) (some A)
  | .loop b, Γ => (check R b Γ).bind fun B => req (decide (B = Γ)) (some Γ)
  | .acc m y, Γ => req (canUse Γ m y) (some Γ)
  | .new x, Γ => decl Γ x .own
  | .chan x, Γ => decl Γ x .own
  | .copy x y, Γ => req (canUse Γ .shr y) (decl Γ x .own)
  | .borrow m x y, Γ => req (canUse Γ m y) (decl Γ x (.bor m y))
  | .drop x, Γ => req (allows (look Γ x) .shr && kidsOK Γ .mut x) (some (setv Γ x .dead))
  | .load x, Γ => req (!Γ.wire && (canGive Γ x || (R.payload && (look Γ x).isBor && kidsOK Γ .mut x)))
      (some { setv Γ x .dead with wire := true })
  | .land x, Γ => req Γ.wire (decl { Γ with wire := false } x .own)
  | .mutex x, Γ => req Γ.wire (decl { Γ with wire := false } x .own)
  | .store y, Γ => req (Γ.wire && canUse Γ .mut y) (some { Γ with wire := false })
  | .pluck y, Γ => req (!Γ.wire && canUse Γ .mut y) (some { Γ with wire := true })
  | .lock m x y, Γ => req (canUse Γ .shr y) (decl Γ x (.grd m))
  | .park y, Γ => req (Γ.wire && canUse Γ .shr y) (some { Γ with wire := false })
  | .pull y, Γ => req (!Γ.wire && canUse Γ .shr y) (some { Γ with wire := true })
  | .join y, Γ => req (!Γ.wire && canGive Γ y)
      (some { (if R.again then Γ else setv Γ y .dead) with wire := true })
  | .spawn d f ys hs r body, Γ =>
      -- a detached task may capture no borrow: `hs` must be empty
      req (decide (d = none → hs = []) && decide (f < Γ.v.length) && decide (look Γ f = .dead))
        ((chkMove R ys (Γ, ⟨List.replicate Γ.v.length .dead, false⟩)).bind fun p =>
          (chkLend (d.getD 0) hs p).bind fun p =>
            (check R body p.2).bind fun E => req (final r E) (decl p.1 f .own))
  | .leak _, Γ => req Γ.wire (some { Γ with wire := false })
  | .glob m x _, Γ => req (decide (m = .shr) || R.globMut) (decl Γ x (.imm m))
  | .wait s, Γ => some { Γ with v := Γ.v.map (SK.unlend s) }

def checkL (R : Rules) : List Stmt → Ctx → Option Ctx
  | [], Γ => some Γ
  | s :: k, Γ => (check R s Γ).bind (checkL R k)

/-- The whole program: `n` names, result in `r`. -/
def accepts (R : Rules) (n : Nat) (p : Stmt) (r : Var) : Bool :=
  match check R p ⟨List.replicate n .dead, false⟩ with
  | some Γ => final r Γ
  | none => false

/-! ## 3. Going wrong -/

/-- the place `Q` is inside a global -/
def InGlobal (σ : State) (Q : Pos) : Prop := ∃ g, Inside σ.mem (.var (0, g)) Q

/-- the place `Q` can be reached from task `t` right now, without locking or receiving anything.
    Every task reaches every global. -/
def Reaches (σ : State) (t : Nat) (Q : Pos) : Prop :=
  InGlobal σ Q ∨ (∃ x, σ.mem (.var (t, x)) ≠ .nul ∧ Inside σ.mem (tgt σ.mem (t, x)) Q) ∨ Inside σ.mem (.wire t) Q

/-- as `Inside`, but going through Mutex and channel handles too -/
inductive InsideAny (μ : Mem) (A : Pos) : Pos → Prop
  | refl : InsideAny μ A A
  | child {P B} : InsideAny μ A P → Child μ P B → InsideAny μ A B
  | mtx {P b} : InsideAny μ A P → μ P = .mtx b → InsideAny μ A (.box b)
  | chan {P c k} : InsideAny μ A P → μ P = .chan c → InsideAny μ A (.slot c k)

/-- reachable by any means at all, handles included -/
def ReachesAny (σ : State) (t : Nat) (Q : Pos) : Prop :=
  (∃ g, InsideAny σ.mem (.var (0, g)) Q) ∨ (∃ x, σ.mem (.var (t, x)) ≠ .nul ∧ InsideAny σ.mem (tgt σ.mem (t, x)) Q) ∨ InsideAny σ.mem (.wire t) Q

/-- a borrow in a live frame whose target is gone, or belongs to no live frame and no Mutex -/
def Dangling (σ : State) : Prop := ∃ t x m p, (σ.st t).active ∧ σ.mem (.var (t, x)) = .ref m p ∧
  (σ.mem p = .nul ∨ ∀ H, ((∃ b, H = .box b) ∨ ∃ v : VId, H = .var v ∧ (σ.st v.1).active) → ¬ Inside σ.mem H p)

/-- one object, or one future, referred to from two places -/
def TwoOwners (σ : State) : Prop := ∃ P Q, P ≠ Q ∧ (σ.mem P).lin = true ∧ σ.mem P = σ.mem Q

/-- places a statement is about to look at or change -/
inductive Touch (σ : State) (t : Nat) : Stmt → Mode → Pos → Prop
  | acc {m y Q} : Inside σ.mem (tgt σ.mem (t, y)) Q → Touch σ t (.acc m y) m Q
  | copy {x y Q} : Inside σ.mem (tgt σ.mem (t, y)) Q → Touch σ t (.copy x y) .shr Q
  | borrow {m x y Q} : Inside σ.mem (tgt σ.mem (t, y)) Q → Touch σ t (.borrow m x y) .shr Q
  | store {y Q} : Inside σ.mem (tgt σ.mem (t, y)) Q → Touch σ t (.store y) .mut Q
  | pluck {y Q} : Inside σ.mem (tgt σ.mem (t, y)) Q → Touch σ t (.pluck y) .mut Q
  | lock {m x y Q} : Inside σ.mem (tgt σ.mem (t, y)) Q → Touch σ t (.lock m x y) .shr Q
  | park {y Q} : Inside σ.mem (tgt σ.mem (t, y)) Q → Touch σ t (.park y) .shr Q
  | pull {y Q} : Inside σ.mem (tgt σ.mem (t, y)) Q → Touch σ t (.pull y) .shr Q
  | load {y Q} : Inside σ.mem (tgt σ.mem (t, y)) Q → Touch σ t (.load y) .mut Q
  | join {y Q} : Inside σ.mem (tgt σ.mem (t, y)) Q → Touch σ t (.join y) .mut Q
  | glob {m x g Q} : Inside σ.mem (.var (0, g)) Q → σ.mem Q ≠ .nul → Touch σ t (.glob m x g) .shr Q
  /-- dropping an owner destroys the value; dropping a borrow touches nothing -/
  | drop {y Q} : (σ.mem (.var (t, y))).isRef = false → Inside σ.mem (tgt σ.mem (t, y)) Q → Touch σ t (.drop y) .mut Q

/-- two tasks could, at this very moment, touch one place, and one of them changes it -/
def Race (σ : State) : Prop := ∃ t₁ t₂ s₁ k₁ s₂ k₂ m₁ m₂ Q, t₁ ≠ t₂ ∧ σ.st t₁ = .run ∧ σ.st t₂ = .run ∧
  σ.code t₁ = s₁ :: k₁ ∧ σ.code t₂ = s₂ :: k₂ ∧ Touch σ t₁ s₁ m₁ Q ∧ Touch σ t₂ s₂ m₂ Q ∧ (m₁ = .mut ∨ m₂ = .mut)

/-! ## 4. The invariant -/

section basics
variable {α β : Type} [DecidableEq α]
@[simp] theorem upd_same (f : α → β) (a : α) (b : β) : upd f a b a = b := by simp [upd]
theorem upd_ne (f : α → β) {a x : α} (b : β) (h : x ≠ a) : upd f a b x = f x := by simp [upd, h]
theorem upd_upd (f : α → β) (a : α) (b c : β) : upd (upd f a b) a c = upd f a c := by
  funext x; by_cases h : x = a <;> simp [upd, h]
end basics

/-! ### paths -/

theorem Child.lin {μ P B} (h : Child μ P B) : (μ P).lin = true := by
  rcases h with ⟨l, i, h, _⟩ | ⟨f, h, _⟩ <;> simp [h, Val.lin]

theorem Child.congr {μ μ' : Mem} {P B} (h : Child μ P B) (e : μ' P = μ P) : Child μ' P B := by
  unfold Child; rw [e]; exact h

theorem Inside.trans {μ A B C} (h : Inside μ A B) (g : Inside μ B C) : Inside μ A C := by
  induction g with
  | refl => exact h
  | step _ c ih => exact ih.step c

/-- `P` is strictly above `B` -/
def Above (μ : Mem) (P B : Pos) : Prop := ∃ P', Child μ P P' ∧ Inside μ P' B

theorem Above.lin {μ P B} (h : Above μ P B) : (μ P).lin = true := h.elim fun _ h => h.1.lin
theorem Above.inside {μ P B} (h : Above μ P B) : Inside μ P B :=
  h.elim fun _ h => (Inside.refl.step h.1).trans h.2

theorem inside_cases {μ A B} (h : Inside μ A B) : A = B ∨ Above μ A B := by
  induction h with
  | refl => exact .inl rfl
  | step _ c ih =>
    rcases ih with rfl | ⟨P', c', i⟩
    · exact .inr ⟨_, c, .refl⟩
    · exact .inr ⟨P', c', i.step c⟩

theorem inside_frame {μ μ' : Mem} {A B} (h : Inside μ A B)
    (hf : ∀ P, Inside μ A P → Above μ P B → μ' P = μ P) : Inside μ' A B := by
  induction h with
  | refl => exact .refl
  | step hi c ih =>
    refine (ih fun P h1 ⟨P', c', i⟩ => hf P h1 ⟨P', c', i.step c⟩).step (c.congr (hf _ hi ⟨_, c, .refl⟩))

/-- an object or future is referred to from one place -/
def Uniq (μ : Mem) : Prop := ∀ P Q, (μ P).lin = true → μ P = μ Q → P = Q

/-- a place that is not a part of another place -/
def Pos.top : Pos → Prop | .fld _ _ => False | .res _ => False | _ => True

theorem Child.top {μ P B} (h : Child μ P B) : ¬ B.top := by
  rcases h with ⟨_, _, _, rfl⟩ | ⟨_, _, rfl⟩ <;> exact id

theorem Child.parent {μ P P' B} (u : Uniq μ) (h : Child μ P B) (h' : Child μ P' B) : P = P' := by
  have hl := h.lin
  rcases h with ⟨_, _, h, rfl⟩ | ⟨_, h, rfl⟩ <;> rcases h' with ⟨_, _, h', e⟩ | ⟨_, h', e⟩ <;>
    first | cases e | skip
  all_goals exact u _ _ hl (h.trans h'.symm)

theorem comparable {μ A B C} (u : Uniq μ) (h : Inside μ A C) : Inside μ B C → Inside μ A B ∨ Inside μ B A := by
  induction h with
  | refl => exact .inr
  | step hi c ih =>
    intro g
    cases g with
    | refl => exact .inl (hi.step c)
    | step g c' => cases c.parent u c'; exact ih g

theorem inside_top {μ A B} (h : Inside μ A B) (hB : B.top) : A = B := by
  cases h with
  | refl => rfl
  | step _ c => exact absurd hB c.top

theorem no_cycle {μ A B} (u : Uniq μ) (hA : A.top) (h : Inside μ A B) : ¬ Above μ B B := by
  induction h with
  | refl => rintro ⟨P, c, i⟩; rw [inside_top i hA] at c; exact c.top hA
  | step hi c ih =>
    rintro ⟨P', c', i⟩
    apply ih
    cases i with
    | refl => cases c.parent u c'; exact ⟨_, c, .refl⟩
    | step i c'' => cases c.parent u c''; exact ⟨_, c, (Inside.refl.step c').trans i⟩

/-! ### the borrow forest

  Ghost data: what every variable of every task is, with borrows naming the variable they were taken
  from. A captured borrow names the parent's variable. -/

inductive K
  | dead | own | bor (m : Mode) (u : VId) | grd (m : Mode)

def K.mode : K → Mode | .bor m _ => m | .grd m => m | _ => .mut
def K.isRoot : K → Prop | .own => True | .grd _ => True | _ => False

inductive Rooted (G : VId → K) : VId → Prop
  | root {v} : (G v).isRoot → Rooted G v
  | bor {v m u} : G v = .bor m u → Rooted G u → Rooted G v

/-- `u` is `v`, or `v` was borrowed from it through some steps -/
inductive Anc (G : VId → K) (u : VId) : VId → Prop
  | refl : Anc G u u
  | step {w v m} : Anc G u w → G v = .bor m w → Anc G u v

structure Core (μ : Mem) (G : VId → K) : Prop where
  uniq  : Uniq μ
  noref : ∀ P, (∀ v, P ≠ .var v) → (μ P).isRef = false
  vdead : ∀ v, G v = .dead → μ (.var v) = .nul
  vown  : ∀ v, G v = .own → μ (.var v) ≠ .nul ∧ (μ (.var v)).isRef = false
  vgrd  : ∀ v m, G v = .grd m → ∃ b, μ (.var v) = .grd m b
  vbor  : ∀ v m u, G v = .bor m u → ∃ Q, μ (.var v) = .ref m Q ∧ Inside μ (tgt μ u) Q ∧ μ Q ≠ .nul
  src   : ∀ v m u, G v = .bor m u → m = .mut → (G u).mode = .mut
  excl  : ∀ v w m m' u, G v = .bor m u → G w = .bor m' u → v ≠ w → m = .shr ∧ m' = .shr
  rooted : ∀ v, G v ≠ .dead → Rooted G v
  boxes : ∀ v w m m' b, μ (.var v) = .grd m b → μ (.var w) = .grd m' b → v ≠ w → m = .shr ∧ m' = .shr

theorem tgt_ref {μ v m p} (h : μ (.var v) = .ref m p) : tgt μ v = p := by simp [tgt, h]
theorem tgt_grd {μ v m b} (h : μ (.var v) = .grd m b) : tgt μ v = .box b := by simp [tgt, h]
theorem tgt_own {μ v} (h : (μ (.var v)).isRef = false) : tgt μ v = .var v := by
  unfold tgt; cases h' : μ (.var v) <;> simp_all [Val.isRef]
theorem tgt_congr {μ μ' : Mem} {v} (h : μ' (.var v) = μ (.var v)) : tgt μ' v = tgt μ v := by simp [tgt, h]

namespace Core
variable {μ : Mem} {G : VId → K}

theorem alive_src (h : Core μ G) {v m u} (e : G v = .bor m u) : G u ≠ .dead := by
  intro hd
  have := h.rooted v (by simp [e])
  cases this with
  | root r => rw [e] at r; exact r
  | bor e' r =>
    rw [e] at e'; cases e'
    cases r with
    | root r => rw [hd] at r; exact r
    | bor e'' _ => rw [hd] at e''; cases e''

theorem root_top (h : Core μ G) {r} (hr : (G r).isRoot) : (tgt μ r).top := by
  cases e : G r with
  | own => rw [tgt_own (h.vown r e).2]; trivial
  | grd m => obtain ⟨b, hb⟩ := h.vgrd r m e; rw [tgt_grd hb]; trivial
  | _ => rw [e] at hr; exact hr.elim

theorem has_root (h : Core μ G) {v} (hv : G v ≠ .dead) :
    ∃ r, (G r).isRoot ∧ Anc G r v ∧ Inside μ (tgt μ r) (tgt μ v) := by
  have := h.rooted v hv
  induction this with
  | root hr => exact ⟨_, hr, .refl, .refl⟩
  | bor e hu ih =>
    obtain ⟨r, hr, ha, hi⟩ := ih (h.alive_src e)
    obtain ⟨Q, hq, hi', _⟩ := h.vbor _ _ _ e
    exact ⟨r, hr, ha.step e, hi.trans (by rw [tgt_ref hq]; exact hi')⟩

theorem tgt_nonnul (h : Core μ G) {v} (hv : G v ≠ .dead) : (∃ b, tgt μ v = .box b) ∨ μ (tgt μ v) ≠ .nul := by
  cases e : G v with
  | dead => exact absurd e hv
  | own => rw [tgt_own (h.vown v e).2]; exact .inr (h.vown v e).1
  | grd m => obtain ⟨b, hb⟩ := h.vgrd v m e; exact .inl ⟨b, tgt_grd hb⟩
  | bor m u => obtain ⟨Q, hq, _, hn⟩ := h.vbor v m u e; rw [tgt_ref hq]; exact .inr hn

theorem mode_mono (h : Core μ G) {u v} (a : Anc G u v) : (G u).mode = .shr → (G v).mode = .shr := by
  induction a with
  | refl => exact id
  | step _ e ih =>
    intro hu
    cases hm : (G _).mode with
    | shr => rfl
    | «mut» =>
      rw [e] at hm
      have := h.src _ _ _ e hm
      rw [ih hu] at this; cases this

theorem anc_split {u v} (a : Anc G u v) : u = v ∨ ∃ w m, G w = .bor m u ∧ Anc G w v := by
  induction a with
  | refl => exact .inl rfl
  | step a e ih =>
    rcases ih with rfl | ⟨w, m, h1, h2⟩
    · exact .inr ⟨_, _, e, .refl⟩
    · exact .inr ⟨w, m, h1, h2.step e⟩

def Overlap (μ : Mem) (A B : Pos) : Prop := Inside μ A B ∨ Inside μ B A
theorem Overlap.symm {A B} (h : Overlap μ A B) : Overlap μ B A := h.elim .inr .inl

theorem overlap_up (h : Core μ G) {v m u C} (e : G v = .bor m u) (o : Overlap μ (tgt μ v) C) :
    Overlap μ (tgt μ u) C := by
  obtain ⟨Q, hq, hi, _⟩ := h.vbor v m u e
  rw [tgt_ref hq] at o
  exact o.elim (fun o => .inl (hi.trans o)) (fun o => comparable h.uniq hi o)

theorem sep_root (h : Core μ G) {v w} (hv : (G v).isRoot) (hw : G w ≠ .dead)
    (o : Overlap μ (tgt μ v) (tgt μ w)) :
    Anc G v w ∨ Anc G w v ∨ ((G v).mode = .shr ∧ (G w).mode = .shr) := by
  have hr := h.rooted w hw
  induction hr with
  | @root w hw' =>
    have e : tgt μ v = tgt μ w :=
      o.elim (fun o => inside_top o (h.root_top hw')) (fun o => (inside_top o (h.root_top hv)).symm)
    by_cases hvw : v = w
    · subst hvw; exact .inl .refl
    cases ev : G v with
    | own =>
      rw [tgt_own (h.vown v ev).2] at e
      cases ew : G w with
      | own => rw [tgt_own (h.vown w ew).2] at e; cases e; exact absurd rfl hvw
      | grd m => obtain ⟨b, hb⟩ := h.vgrd w m ew; rw [tgt_grd hb] at e; cases e
      | _ => rw [ew] at hw'; exact hw'.elim
    | grd m =>
      obtain ⟨b, hb⟩ := h.vgrd v m ev; rw [tgt_grd hb] at e
      cases ew : G w with
      | own => rw [tgt_own (h.vown w ew).2] at e; cases e
      | grd m' =>
        obtain ⟨b', hb'⟩ := h.vgrd w m' ew; rw [tgt_grd hb'] at e; cases e
        have := h.boxes _ _ _ _ _ hb hb' hvw
        exact .inr (.inr this)
      | _ => rw [ew] at hw'; exact hw'.elim
    | _ => rw [ev] at hv; exact hv.elim
  | bor e hu ih =>
    rcases ih (h.alive_src e) (h.overlap_up e o.symm).symm with a | a | ⟨a, b⟩
    · exact .inl (a.step e)
    · cases a with
      | refl => exact .inl (Anc.refl.step e)
      | step _ e' => rw [e'] at hv; exact hv.elim
    · exact .inr (.inr ⟨a, h.mode_mono (Anc.refl.step e) b⟩)

/-- Two live names whose places overlap: one was borrowed from the other, or both only look. -/
theorem sep (h : Core μ G) {v w} (hv : G v ≠ .dead) (hw : G w ≠ .dead)
    (o : Overlap μ (tgt μ v) (tgt μ w)) :
    Anc G v w ∨ Anc G w v ∨ ((G v).mode = .shr ∧ (G w).mode = .shr) := by
  have hr := h.rooted v hv
  induction hr with
  | root hr => exact h.sep_root hr hw o
  | @bor v m u e hu ih =>
    rcases ih (h.alive_src e) (h.overlap_up e o) with a | a | ⟨a, b⟩
    · rcases anc_split a with rfl | ⟨w', m', e', a'⟩
      · exact .inr (.inl (Anc.refl.step e))
      · by_cases hh : v = w'
        · subst hh; exact .inl a'
        · have := h.excl _ _ _ _ _ e e' hh
          refine .inr (.inr ⟨by rw [e]; exact this.1, h.mode_mono a' (by rw [e']; exact this.2)⟩)
    · exact .inr (.inl (a.step e))
    · exact .inr (.inr ⟨h.mode_mono (Anc.refl.step e) a, b⟩)

theorem anc_inside (h : Core μ G) {u v} (a : Anc G u v) : Inside μ (tgt μ u) (tgt μ v) := by
  induction a with
  | refl => exact .refl
  | step _ e ih => obtain ⟨Q, hq, i, _⟩ := h.vbor _ _ _ e; rw [tgt_ref hq]; exact ih.trans i

theorem anc_nokids {u v} (a : Anc G u v) (hk : ∀ w m, G w ≠ .bor m u) : v = u :=
  (anc_split a).elim Eq.symm fun ⟨w, m, e, _⟩ => absurd e (hk w m)

/-- if a variable's place is reached from a live name, that variable is an owner and the name comes from it -/
theorem at_var (h : Core μ G) {v z} (hv : G v ≠ .dead) (hi : Inside μ (tgt μ v) (.var z)) :
    G z = .own ∧ Anc G z v := by
  obtain ⟨r, hr, ha, hr'⟩ := h.has_root hv
  have e := inside_top (hr'.trans hi) trivial
  cases er : G r with
  | own => rw [tgt_own (h.vown r er).2] at e; cases e; exact ⟨er, ha⟩
  | grd m => obtain ⟨b, hb⟩ := h.vgrd r m er; rw [tgt_grd hb] at e; cases e
  | _ => rw [er] at hr; exact hr.elim

/-- nothing live points into a place that belongs to no variable and no Mutex -/
theorem orphan (h : Core μ G) {v P} (hv : G v ≠ .dead) (h1 : ∀ z, P ≠ .var z) (h2 : ∀ b, P ≠ .box b)
    (hp : ∀ P', ¬ Child μ P' P) : ¬ Inside μ P (tgt μ v) := by
  intro hi
  obtain ⟨r, hr, ha, hr'⟩ := h.has_root hv
  have e : tgt μ r = P := by
    rcases comparable h.uniq hr' hi with g | g
    · cases g with
      | refl => rfl
      | step _ c => exact absurd c (hp _)
    · exact (inside_top g (h.root_top hr)).symm
  cases er : G r with
  | own => rw [tgt_own (h.vown r er).2] at e; exact h1 _ e.symm
  | grd m => obtain ⟨b, hb⟩ := h.vgrd r m er; rw [tgt_grd hb] at e; exact h2 _ e.symm
  | _ => rw [er] at hr; exact hr.elim

/-! ### the primitive changes of memory -/

/-- L0: everything about old names survives a change that keeps the variables of live names apart from
    owners, and touches nothing on the way to a live borrow. -/
theorem vbor_keep (h : Core μ G) {μ' : Mem} {v m u} (e : G v = .bor m u)
    (h1 : μ' (.var v) = μ (.var v)) (h2 : tgt μ' u = tgt μ u)
    (h3 : ∀ P, Inside μ (tgt μ u) P → Above μ P (tgt μ v) → μ' P = μ P)
    (h4 : μ (tgt μ v) ≠ .nul → μ' (tgt μ v) ≠ .nul) :
    ∃ Q, μ' (.var v) = .ref m Q ∧ Inside μ' (tgt μ' u) Q ∧ μ' Q ≠ .nul := by
  obtain ⟨Q, hq, hi, hn⟩ := h.vbor v m u e
  rw [tgt_ref hq] at h3 h4
  exact ⟨Q, h1.trans hq, by rw [h2]; exact inside_frame hi h3, h4 hn⟩

theorem uniq_nonlin (hu : Uniq μ) {P e} (he : e.lin = false) : Uniq (upd μ P e) := by
  intro A B hl hab
  by_cases hA : A = P
  · subst hA; simp [he] at hl
  by_cases hB : B = P
  · subst hB; rw [hab] at hl; simp [he] at hl
  rw [upd_ne _ _ hA] at hl hab; rw [upd_ne _ _ hB] at hab
  exact hu _ _ hl hab

theorem uniq_fill (hu : Uniq μ) {P v} (hv : ∀ A, μ A = v → v.lin = false) : Uniq (upd μ P v) := by
  intro A B hl hab
  by_cases hA : A = P <;> by_cases hB : B = P
  · rw [hA, hB]
  · subst hA; rw [upd_ne _ _ hB] at hab; simp only [upd_same] at hl hab
    rw [hv _ hab.symm] at hl; cases hl
  · subst hB; rw [upd_ne _ _ hA] at hab hl; simp only [upd_same] at hab
    rw [hab, hv _ hab] at hl; cases hl
  · rw [upd_ne _ _ hA] at hl hab; rw [upd_ne _ _ hB] at hab; exact hu _ _ hl hab

/-- L1: a hole appears inside `y`, which may be changed and has no borrows -/
theorem hole (h : Core μ G) {y Q} (hy : G y ≠ .dead) (hm : (G y).mode = .mut) (hk : ∀ w m, G w ≠ .bor m y)
    (hi : Inside μ (tgt μ y) Q) : Core (upd μ Q .num) G := by
  have hvar : ∀ z, Q = .var z → G z = .own := fun z e => (h.at_var hy (e ▸ hi)).1
  have hne : ∀ z, G z ≠ .own → upd μ Q .num (.var z) = μ (.var z) :=
    fun z hz => upd_ne _ _ fun e => hz (hvar z e.symm)
  have ht : ∀ z, tgt (upd μ Q .num) z = tgt μ z := by
    intro z
    by_cases e : Pos.var z = Q
    · have ho := hvar z e.symm
      rw [tgt_own (h.vown z ho).2]; subst e; simp [tgt]
    · exact tgt_congr (upd_ne _ _ e)
  refine ⟨uniq_nonlin h.uniq rfl, ?_, ?_, ?_, ?_, ?_, h.src, h.excl, h.rooted, ?_⟩
  · intro P hP
    by_cases e : P = Q
    · subst e; simp [Val.isRef]
    · rw [upd_ne _ _ e]; exact h.noref P hP
  · intro v e; rw [hne v (by simp [e])]; exact h.vdead v e
  · intro v e
    by_cases e' : Pos.var v = Q
    · subst e'; simp [Val.isRef]
    · rw [upd_ne _ _ e']; exact h.vown v e
  · intro v m e; rw [hne v (by simp [e])]; exact h.vgrd v m e
  · intro v m u e
    refine h.vbor_keep e (hne v (by simp [e])) (ht u) ?_ ?_
    · intro P _ hab
      refine upd_ne _ _ ?_
      rintro rfl
      have hv : G v ≠ .dead := by simp [e]
      have hin := hi.trans hab.inside
      obtain ⟨r, hr, _, hr'⟩ := h.has_root hy
      have cyc := no_cycle h.uniq (h.root_top hr) (hr'.trans hi)
      rcases h.sep hv hy (.inr hin) with a | a | a
      · apply cyc
        have := h.anc_inside a
        obtain ⟨P', c, i⟩ := hab
        exact ⟨P', c, i.trans (this.trans hi)⟩
      · cases anc_nokids a hk
        obtain ⟨P', c, i⟩ := hab
        exact cyc ⟨P', c, i.trans hi⟩
      · rw [hm] at a; cases a.2
    · intro hn
      by_cases e' : tgt μ v = Q
      · rw [e']; simp
      · rwa [upd_ne _ _ e']
  · intro v w m m' b h1 h2
    have : ∀ z k, upd μ Q .num (.var z) = .grd k b → μ (.var z) = .grd k b := by
      intro z k hz
      by_cases e : Pos.var z = Q
      · rw [e] at hz; simp at hz
      · rwa [upd_ne _ _ e] at hz
    exact h.boxes v w m m' b (this _ _ h1) (this _ _ h2)

theorem anc_closed {S : VId → Prop} (hc : ∀ v m u, G v = .bor m u → S u → S v) {u v} (a : Anc G u v) :
    S u → S v := by
  induction a with
  | refl => exact id
  | step _ e ih => exact fun hu => hc _ _ _ e (ih hu)

/-- L2: a set of names ends, with everything borrowed from them -/
theorem kill (h : Core μ G) {μ' : Mem} {G' : VId → K} (S : VId → Prop)
    (hc : ∀ v m u, G v = .bor m u → S u → S v)
    (g1 : ∀ v, S v → G' v = .dead) (g2 : ∀ v, ¬ S v → G' v = G v)
    (m1 : ∀ v, S v → μ' (.var v) = .nul) (m2 : ∀ P, (∀ v, P = .var v → ¬ S v) → μ' P = μ P) : Core μ' G' := by
  have m3 : ∀ v, ¬ S v → μ' (.var v) = μ (.var v) := fun v hv => m2 _ fun z e => by cases e; exact hv
  have back : ∀ P, μ' P ≠ .nul → μ' P = μ P := fun P hP => m2 P fun v e hv => hP (e ▸ m1 v hv)
  have live : ∀ v, G' v ≠ .dead → ¬ S v ∧ G v = G' v := fun v hv =>
    ⟨fun hs => hv (g1 v hs), (g2 v fun hs => hv (g1 v hs)).symm⟩
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro A B hl hab
    have hA : μ' A ≠ .nul := by intro e; rw [e] at hl; cases hl
    have hB : μ' B ≠ .nul := hab ▸ hA
    rw [back _ hA] at hl hab; rw [back _ hB] at hab; exact h.uniq _ _ hl hab
  · intro P hP; rw [m2 P fun v e => absurd e (hP v)]; exact h.noref P hP
  · intro v e
    by_cases hs : S v
    · exact m1 v hs
    · rw [m3 v hs]; exact h.vdead v (by rw [← g2 v hs]; exact e)
  · intro v e; obtain ⟨hs, e'⟩ := live v (by simp [e]); rw [m3 v hs]; exact h.vown v (e'.trans e)
  · intro v m e; obtain ⟨hs, e'⟩ := live v (by simp [e]); rw [m3 v hs]; exact h.vgrd v m (e'.trans e)
  · intro v m u e
    obtain ⟨hs, e'⟩ := live v (by simp [e])
    have e := e'.trans e
    have hu : ¬ S u := fun hu => hs (hc _ _ _ e hu)
    refine h.vbor_keep e (m3 v hs) (tgt_congr (m3 u hu)) ?_ ?_
    · intro P hi _
      exact m2 P fun z hz sz => hu (anc_closed hc (h.at_var (h.alive_src e) (hz ▸ hi)).2 sz)
    · intro hn
      rw [m2 _ fun z hz sz => hs (anc_closed hc (h.at_var (by simp [e]) (hz ▸ .refl)).2 sz)]; exact hn
  · intro v m u e hm
    obtain ⟨hs, e'⟩ := live v (by simp [e])
    have e := e'.trans e
    rw [g2 u fun hu => hs (hc _ _ _ e hu)]; exact h.src v m u e hm
  · intro v w m m' u e1 e2
    exact h.excl v w m m' u ((live v (by simp [e1])).2.trans e1) ((live w (by simp [e2])).2.trans e2)
  · intro v hv
    obtain ⟨hs, e⟩ := live v hv
    have hr := h.rooted v (e ▸ hv)
    clear hv e
    induction hr with
    | root hr => exact .root (by rw [g2 _ hs]; exact hr)
    | bor e _ ih => exact .bor ((g2 _ hs).trans e) (ih fun hu => hs (hc _ _ _ e hu))
  · intro v w m m' b h1 h2
    exact h.boxes v w m m' b (by rw [← back _ (by simp [h1])]; exact h1) (by rw [← back _ (by simp [h2])]; exact h2)

theorem kill1 (h : Core μ G) {x} (hk : ∀ w m, G w ≠ .bor m x) :
    Core (upd μ (.var x) .nul) (upd G x .dead) :=
  h.kill (· = x) (fun v m u e hu => absurd (hu ▸ e) (hk v m)) (fun v hv => by subst hv; simp)
    (fun v hv => upd_ne _ _ hv) (fun v hv => by subst hv; simp)
    (fun P hP => upd_ne _ _ fun e => hP x e rfl)

/-- L3: a place nobody can point into is emptied -/
theorem empty (h : Core μ G) {P} (h1 : ∀ z, P ≠ .var z) (h2 : ∀ b, P ≠ .box b) (hp : ∀ P', ¬ Child μ P' P) :
    Core (upd μ P .nul) G := by
  have hv : ∀ v, upd μ P .nul (.var v) = μ (.var v) := fun v => upd_ne _ _ fun e => h1 v e.symm
  refine ⟨uniq_nonlin h.uniq rfl, ?_, ?_, ?_, ?_, ?_, h.src, h.excl, h.rooted, ?_⟩
  · intro A hA
    by_cases e : A = P
    · subst e; simp [Val.isRef]
    · rw [upd_ne _ _ e]; exact h.noref A hA
  · intro v; rw [hv]; exact h.vdead v
  · intro v; rw [hv]; exact h.vown v
  · intro v; rw [hv]; exact h.vgrd v
  · intro v m u e
    have ho := h.orphan (v := v) (by simp [e]) h1 h2 hp
    refine h.vbor_keep e (hv v) (tgt_congr (hv u)) ?_ ?_
    · intro A _ ha; exact upd_ne _ _ fun e => ho (e ▸ ha.inside)
    · intro hn; rwa [upd_ne _ _ fun e => ho (by rw [e]; exact .refl)]
  · intro v w m m' b; rw [hv, hv]; exact h.boxes v w m m' b

/-- L4: a place holding no object gets a value that is nowhere else -/
theorem fill (h : Core μ G) {P v} (h1 : ∀ z, P ≠ .var z ∨ G z = .own) (h0 : (μ P).lin = false)
    (hv : ∀ A, μ A = v → v.lin = false) (hr : v.isRef = false) (hn : v ≠ .nul) : Core (upd μ P v) G := by
  have hne : ∀ z, G z ≠ .own → upd μ P v (.var z) = μ (.var z) := fun z hz =>
    upd_ne _ _ fun e => (h1 z).elim (fun h => h e.symm) hz
  have ht : ∀ z, tgt (upd μ P v) z = tgt μ z := by
    intro z
    by_cases e : Pos.var z = P
    · subst e
      have ho : G z = .own := (h1 z).elim (fun h => absurd rfl h) id
      rw [tgt_own (h.vown z ho).2, tgt_own (by simpa using hr)]
    · exact tgt_congr (upd_ne _ _ e)
  refine ⟨uniq_fill h.uniq hv, ?_, ?_, ?_, ?_, ?_, h.src, h.excl, h.rooted, ?_⟩
  · intro A hA
    by_cases e : A = P
    · subst e; simpa using hr
    · rw [upd_ne _ _ e]; exact h.noref A hA
  · intro z e; rw [hne z (by simp [e])]; exact h.vdead z e
  · intro z e
    by_cases e' : Pos.var z = P
    · subst e'; simpa using ⟨hn, hr⟩
    · rw [upd_ne _ _ e']; exact h.vown z e
  · intro z m e; rw [hne z (by simp [e])]; exact h.vgrd z m e
  · intro z m u e
    refine h.vbor_keep e (hne z (by simp [e])) (ht u) ?_ ?_
    · intro A _ ha; refine upd_ne _ _ ?_; rintro rfl; rw [ha.lin] at h0; cases h0
    · intro hn'
      by_cases e' : tgt μ z = P
      · rw [e']; simpa using hn
      · rwa [upd_ne _ _ e']
  · intro a b m m' c h1 h2
    have : ∀ z k, upd μ P v (.var z) = .grd k c → μ (.var z) = .grd k c := by
      intro z k hz
      by_cases e : Pos.var z = P
      · rw [e] at hz; simp at hz; rw [hz] at hr; cases hr
      · rwa [upd_ne _ _ e] at hz
    exact h.boxes a b m m' c (this _ _ h1) (this _ _ h2)

/-- what a freshly declared name must hold -/
def NewOK (μ : Mem) (G : VId → K) (v : Val) : K → Prop
  | .dead => False
  | .own => v ≠ .nul ∧ v.isRef = false
  | .grd m => ∃ b, v = .grd m b ∧ ∀ w m', μ (.var w) = .grd m' b → m = .shr ∧ m' = .shr
  | .bor m u => ∃ Q, v = .ref m Q ∧ Inside μ (tgt μ u) Q ∧ μ Q ≠ .nul ∧ G u ≠ .dead ∧
      (m = .mut → (G u).mode = .mut) ∧ ∀ w m', G w = .bor m' u → m = .shr ∧ m' = .shr

/-- L5: a dead name comes to life -/
theorem declare (h : Core μ G) {x v k} (hx : G x = .dead) (hv : ∀ A, μ A = v → v.lin = false)
    (hk : NewOK μ G v k) : Core (upd μ (.var x) v) (upd G x k) := by
  have h0 : μ (.var x) = .nul := h.vdead x hx
  have hne : ∀ {z}, G z ≠ .dead → z ≠ x := fun hz e => hz (e ▸ hx)
  have hm : ∀ z, z ≠ x → upd μ (.var x) v (.var z) = μ (.var z) := fun z hz => upd_ne _ _ (by simpa using hz)
  have fr : ∀ {A B}, Inside μ A B → Inside (upd μ (.var x) v) A B := fun hi =>
    inside_frame hi fun P _ ha => upd_ne _ _ (by rintro rfl; have := ha.lin; rw [h0] at this; cases this)
  have nn : ∀ {A}, μ A ≠ .nul → upd μ (.var x) v A ≠ .nul := fun {A} hA => by
    rwa [upd_ne _ _ (by rintro rfl; exact hA h0)]
  have hr : ∀ z, Rooted G z → Rooted (upd G x k) z := by
    intro z hz
    induction hz with
    | root hr => exact .root (by rwa [upd_ne _ _ (hne (by intro e; rw [e] at hr; exact hr))])
    | bor e _ ih => exact .bor (by rwa [upd_ne _ _ (hne (by simp [e]))]) ih
  refine ⟨uniq_fill h.uniq hv, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro P hP; rw [upd_ne _ _ (hP x)]; exact h.noref P hP
  · intro z e
    by_cases hz : z = x
    · subst hz; simp at e; subst e; exact hk.elim
    · rw [upd_ne _ _ hz] at e; rw [hm z hz]; exact h.vdead z e
  · intro z e
    by_cases hz : z = x
    · subst hz; simp at e; subst e; simpa using hk
    · rw [upd_ne _ _ hz] at e; rw [hm z hz]; exact h.vown z e
  · intro z m e
    by_cases hz : z = x
    · subst hz; simp at e; subst e; obtain ⟨b, hb, _⟩ := hk; exact ⟨b, by simpa using hb⟩
    · rw [upd_ne _ _ hz] at e; rw [hm z hz]; exact h.vgrd z m e
  · intro z m u e
    by_cases hz : z = x
    · subst hz; simp at e; subst e; obtain ⟨Q, hq, hi, hn, hu, _⟩ := hk
      refine ⟨Q, by simpa using hq, ?_, nn hn⟩
      rw [tgt_congr (hm u (hne hu))]; exact fr hi
    · rw [upd_ne _ _ hz] at e; rw [hm z hz]
      obtain ⟨Q, hq, hi, hn⟩ := h.vbor z m u e
      refine ⟨Q, hq, ?_, nn hn⟩
      rw [tgt_congr (hm u (hne (h.alive_src e)))]; exact fr hi
  · intro z m u e
    by_cases hz : z = x
    · subst hz; simp at e; subst e; obtain ⟨Q, _, _, _, hu, hs, _⟩ := hk
      rw [upd_ne _ _ (hne hu)]; exact hs
    · rw [upd_ne _ _ hz] at e; rw [upd_ne _ _ (hne (h.alive_src e))]; exact h.src z m u e
  · intro a b m m' u ea eb hab
    by_cases hza : a = x
    · subst hza
      rw [upd_ne _ _ (Ne.symm hab)] at eb; simp at ea; subst ea
      obtain ⟨_, _, _, _, _, _, h'⟩ := hk; exact h' _ _ eb
    · rw [upd_ne _ _ hza] at ea
      by_cases hzb : b = x
      · subst hzb; simp at eb; subst eb
        obtain ⟨_, _, _, _, _, _, h'⟩ := hk; exact (h' _ _ ea).symm
      · rw [upd_ne _ _ hzb] at eb; exact h.excl a b m m' u ea eb hab
  · intro z hz
    by_cases hzx : z = x
    · subst hzx
      cases k with
      | dead => exact hk.elim
      | own => exact .root (by simp [K.isRoot])
      | grd m => exact .root (by simp [K.isRoot])
      | bor m u =>
        obtain ⟨_, _, _, _, hu, _⟩ := hk
        exact .bor (m := m) (by simp) (hr u (h.rooted u hu))
    · rw [upd_ne _ _ hzx] at hz; exact hr z (h.rooted z hz)
  · have hgv : ∀ m b, v = .grd m b → ∀ w m', μ (.var w) = .grd m' b → m = .shr ∧ m' = .shr := by
      rintro m b rfl
      cases k with
      | dead => exact hk.elim
      | own => exact absurd hk.2 (by simp [Val.isRef])
      | grd m => obtain ⟨b', e, h'⟩ := hk; cases e; exact h'
      | bor m u => obtain ⟨_, e, _⟩ := hk; cases e
    intro a c m m' b ha hc hac
    by_cases hza : a = x
    · subst hza
      rw [hm c (Ne.symm hac)] at hc; simp at ha
      exact hgv _ _ ha _ _ hc
    · rw [hm a hza] at ha
      by_cases hzc : c = x
      · subst hzc; simp at hc; exact (hgv _ _ hc _ _ ha).symm
      · rw [hm c hzc] at hc; exact h.boxes a c m m' b ha hc hac

/-- after a value has been taken out of `P`, it is nowhere -/
theorem gone (h : Uniq μ) {P e} (he : e.lin = false) : ∀ A, upd μ P e A = μ P → (μ P).lin = false := by
  intro A hA
  by_cases hp : A = P
  · subst hp; simp at hA; rw [← hA]; exact he
  · rw [upd_ne _ _ hp] at hA
    cases hl : (μ P).lin with
    | false => rfl
    | true => exact absurd (h _ _ (hA ▸ hl) hA) hp

end Core

/-! ### names the checker knows, and what they are at run time -/

theorem look_set {Γ : Ctx} {x k} (hx : x < Γ.v.length) (y : Var) :
    look (setv Γ x k) y = if y = x then k else look Γ y := by
  unfold look setv
  by_cases h : y = x
  · subst h; simp [List.getD_eq_getElem?_getD, List.getElem?_set, hx]
  · simp [List.getD_eq_getElem?_getD, List.getElem?_set, h, Ne.symm h]

theorem look_kill {Γ : Ctx} {x} (y : Var) : look (setv Γ x .dead) y = if y = x then .dead else look Γ y := by
  by_cases hx : x < Γ.v.length
  · exact look_set hx y
  · have e : setv Γ x .dead = Γ := by
      unfold setv; rw [List.set_eq_of_length_le (Nat.le_of_not_lt hx)]
    rw [e]; split
    · next h => subst h; simp [look, List.getD_eq_getElem?_getD, List.getElem?_eq_none (Nat.le_of_not_lt hx)]
    · rfl

theorem kids_sound {Γ m y} (h : kidsOK Γ m y = true) {z} (hz : (look Γ z).src = some y) :
    m = .shr ∧ (look Γ z).mode = .shr := by
  by_cases hl : z < Γ.v.length
  · have := List.all_eq_true.1 h (Γ.v[z]) (List.getElem_mem hl)
    have e : look Γ z = Γ.v[z] := by simp [look, List.getD_eq_getElem?_getD, hl]
    rw [e] at hz ⊢; exact of_decide_eq_true this hz
  · simp [look, List.getD_eq_getElem?_getD, List.getElem?_eq_none (Nat.le_of_not_lt hl), SK.src] at hz

/-- a name's static kind describes its real situation `k` -/
def KM (t : Nat) : SK → K → Prop
  | .dead, k => k = .dead
  | .own, k => k = .own
  | .bor m y, k => k = .bor m (t, y)
  | .lent m y _, k => k = .bor m (t, y)
  | .ext m, k => ∃ u : VId, k = .bor m u ∧ u.1 ≠ t
  | .grd m, k => k = .grd m
  | .imm m, k => m = .shr ∧ t ≠ 0 ∧ ∃ g, k = .bor m (0, g)

def Match (t : Nat) (Γ : Ctx) (G : VId → K) : Prop := ∀ x, KM t (look Γ x) (G (t, x))

/-- other tasks borrow only from names this task has locked for its scope -/
def KidsIn (t : Nat) (Γ : Ctx) (G : VId → K) : Prop :=
  ∀ v m x, G v = .bor m (t, x) → v.1 ≠ t → ∃ m' y s, look Γ x = .lent m' y s

theorem kids_none {t Γ G m y} (ma : Match t Γ G) (ki : KidsIn t Γ G) (hl : ∀ m y' s, look Γ y ≠ .lent m y' s)
    (hk : kidsOK Γ m y = true) {v m'} (e : G v = .bor m' (t, y)) : m = .shr ∧ m' = .shr := by
  by_cases hv : v.1 = t
  · obtain ⟨t', z⟩ := v; cases hv
    have hz := ma z
    rw [e] at hz
    cases hs : look Γ z with
    | bor m1 y1 => rw [hs] at hz; cases hz; have := kids_sound hk (z := z) (by simp [hs, SK.src]); simpa [hs, SK.mode] using this
    | lent m1 y1 s => rw [hs] at hz; cases hz; have := kids_sound hk (z := z) (by simp [hs, SK.src]); simpa [hs, SK.mode] using this
    | ext m1 => rw [hs] at hz; obtain ⟨u, e', hu⟩ := hz; cases e'; exact absurd rfl hu
    | imm m1 => rw [hs] at hz; obtain ⟨_, h0, g, e'⟩ := hz; cases e'; exact absurd rfl h0
    | _ => rw [hs] at hz; cases hz
  · obtain ⟨m', y', s, h'⟩ := ki v m' y e hv; exact absurd h' (hl _ _ _)

theorem use_ok {t Γ G m y} (ma : Match t Γ G) (ki : KidsIn t Γ G) (h : canUse Γ m y = true) :
    G (t, y) ≠ .dead ∧ (m = .mut → (G (t, y)).mode = .mut) ∧
      ∀ v m', G v = .bor m' (t, y) → m = .shr ∧ m' = .shr := by
  simp only [canUse, Bool.and_eq_true] at h
  have hy := ma y
  have key : G (t, y) ≠ .dead ∧ (m = .mut → (G (t, y)).mode = .mut) := by
    obtain ⟨h, _⟩ := h
    cases hs : look Γ y <;> rw [hs] at hy h
    case dead => cases h
    case lent => cases h
    case own => rw [show G (t, y) = _ from hy]; exact ⟨by simp, fun _ => rfl⟩
    case bor m' y' =>
      rw [show G (t, y) = _ from hy]
      exact ⟨by simp, by rintro rfl; simpa [allows, K.mode] using h⟩
    case grd m' =>
      rw [show G (t, y) = _ from hy]
      exact ⟨by simp, by rintro rfl; simpa [allows, K.mode] using h⟩
    case ext m' =>
      obtain ⟨u, e, _⟩ := hy; rw [e]
      exact ⟨by simp, by rintro rfl; simpa [allows, K.mode] using h⟩
    case imm m' =>
      obtain ⟨_, _, g, e⟩ := hy; rw [e]
      exact ⟨by simp, by rintro rfl; simpa [allows, K.mode] using h⟩
  exact ⟨key.1, key.2, fun v m' e => kids_none ma ki (by intro m y' s e; simp [e, allows] at h) h.2 e⟩

theorem give_ok {t Γ G y} (ma : Match t Γ G) (ki : KidsIn t Γ G) (h : canGive Γ y = true) :
    G (t, y) = .own ∧ ∀ w m, G w ≠ .bor m (t, y) := by
  simp only [canGive, Bool.and_eq_true, decide_eq_true_eq] at h
  have hy := ma y; rw [h.1] at hy
  refine ⟨hy, fun w m e => ?_⟩
  have := kids_none ma ki (by simp [h.1]) h.2 e
  cases this.1

theorem Match.set {t Γ G x k k'} (ma : Match t Γ G) (hx : x < Γ.v.length) (hk : KM t k k') :
    Match t (setv Γ x k) (upd G (t, x) k') := by
  intro z; rw [look_set hx]
  by_cases h : z = x
  · subst h; simpa using hk
  · rw [if_neg h, upd_ne _ _ (by simpa using h)]; exact ma z

theorem Match.kill {t Γ G x} (ma : Match t Γ G) : Match t (setv Γ x .dead) (upd G (t, x) .dead) := by
  intro z; rw [look_kill]
  by_cases h : z = x
  · subst h; simp [KM]
  · rw [if_neg h, upd_ne _ _ (by simpa using h)]; exact ma z

theorem Match.other {t Γ G v k} (ma : Match t Γ G) (hv : v.1 ≠ t) : Match t Γ (upd G v k) := by
  intro z; rw [upd_ne _ _ (by rintro rfl; exact hv rfl)]; exact ma z

/-! ### the rest of the state -/

def Pos.id : Pos → Nat | .var v => v.1 | .fld l _ => l | .box b => b | .slot c _ => c | .res f => f | .wire t => t
def Val.lt (n : Nat) : Val → Prop
  | .obj l => l < n | .fut f => f < n | .mtx b => b < n | .chan c => c < n | .grd _ b => b < n | .ref _ p => p.id < n
  | _ => True
def blank : Mem | .fld _ _ => .num | _ => .nul

/-- names of objects, boxes and tasks not handed out yet are unused -/
structure Fresh (μ : Mem) (n : Nat) : Prop where
  new : ∀ P, n ≤ P.id → μ P = blank P
  old : ∀ P, (μ P).lt n

theorem Val.lt_mono {v : Val} {n m} (h : v.lt n) (hm : n ≤ m) : v.lt m := by
  cases v <;> simp_all [Val.lt] <;> omega

theorem Fresh.mono {μ n m} (h : Fresh μ n) (hm : n ≤ m) : Fresh μ m :=
  ⟨fun P hP => h.new P (Nat.le_trans hm hP), fun P => Val.lt_mono (h.old P) hm⟩

theorem Fresh.upd {μ n P v} (h : Fresh μ n) (hP : P.id < n) (hv : v.lt n) : Fresh (upd μ P v) n := by
  constructor
  · intro Q hQ; rw [upd_ne _ _ (by rintro rfl; omega)]; exact h.new Q hQ
  · intro Q; by_cases e : Q = P
    · subst e; simpa using hv
    · rw [upd_ne _ _ e]; exact h.old Q

theorem Fresh.absent {μ n v} (h : Fresh μ n) (hv : ¬ v.lt n) : ∀ A, μ A = v → v.lin = false :=
  fun A e => absurd (e ▸ h.old A) hv

theorem Fresh.inside {μ n A Q} (h : Fresh μ n) (hi : Inside μ A Q) (hA : A.id < n) : Q.id < n := by
  induction hi with
  | refl => exact hA
  | @step P B _ c ih =>
    have := h.old P
    rcases c with ⟨l, i, e, rfl⟩ | ⟨f, e, rfl⟩ <;> rw [e] at this <;> exact this

theorem Fresh.tgt {μ n v} (h : Fresh μ n) (hv : v.1 < n) : (tgt μ v).id < n := by
  have := h.old (.var v)
  unfold Bg.tgt; split <;> simp_all [Val.lt, Pos.id]

def Val.isGrd : Val → Bool | .grd _ _ => true | _ => false
theorem Val.not_grd {v : Val} (h : v.isRef = false) : v.isGrd = false := by cases v <;> simp_all [Val.isRef, Val.isGrd]

/-- the same guards exist -/
def SameG (μ μ' : Mem) : Prop := ∀ v m b, μ' (.var v) = .grd m b ↔ μ (.var v) = .grd m b
theorem SameG.refl {μ} : SameG μ μ := fun _ _ _ => Iff.rfl
theorem SameG.upd {μ μ' : Mem} {P v} (h : SameG μ μ') (h0 : (μ' P).isGrd = false ∨ ∀ z, P ≠ .var z)
    (h1 : v.isGrd = false ∨ ∀ z, P ≠ .var z) : SameG μ (upd μ' P v) := by
  intro z m b
  rw [← h z m b]
  by_cases e : Pos.var z = P
  · subst e
    rcases h0 with h0 | h0
    · rcases h1 with h1 | h1
      · constructor <;> intro e <;> simp_all [Val.isGrd]
      · exact absurd rfl (h1 z)
    · exact absurd rfl (h0 z)
  · rw [upd_ne _ _ e]

structure HoldOK (R : Rules) (μ : Mem) (holds : Nat → List (VId × Nat)) : Prop where
  /-- every guard is in the lock table, and the other way round -/
  h1 : ∀ v m b, μ (.var v) = .grd m b → ∃ w, (v, w) ∈ holds b
  h2 : ∀ v w b, (v, w) ∈ holds b → ∃ m, μ (.var v) = .grd m b
  h3 : ∀ v v' m m' b, μ (.var v) = .grd m b → μ (.var v') = .grd m' b →
    v.1 = v'.1 ∧ (R.relock = .panic → v = v')

theorem HoldOK.same {R μ μ' hs} (h : HoldOK R μ hs) (g : SameG μ μ') : HoldOK R μ' hs :=
  ⟨fun v m b e => h.h1 v m b ((g _ _ _).1 e), fun v w b e => (h.h2 v w b e).imp fun m e => (g _ _ _).2 e,
   fun v v' m m' b e e' => h.h3 v v' m m' b ((g _ _ _).1 e) ((g _ _ _).1 e')⟩

theorem HoldOK.unlock {R μ μ' hs} (h : HoldOK R μ hs) (p : VId → Bool)
    (h1 : ∀ v, p v = true → μ' (.var v) = .nul) (h2 : ∀ v, p v = false → μ' (.var v) = μ (.var v)) :
    HoldOK R μ' (unlock p hs) := by
  have back : ∀ v m b, μ' (.var v) = .grd m b → p v = false ∧ μ (.var v) = .grd m b := by
    intro v m b e
    cases hp : p v with
    | true => rw [h1 v hp] at e; cases e
    | false => exact ⟨rfl, (h2 v hp).symm.trans e⟩
  refine ⟨fun v m b e => ?_, fun v w b e => ?_, fun v v' m m' b e e' =>
    h.h3 v v' m m' b (back _ _ _ e).2 (back _ _ _ e').2⟩
  · obtain ⟨hp, e⟩ := back _ _ _ e
    obtain ⟨w, hw⟩ := h.h1 v m b e
    exact ⟨w, List.mem_filter.2 ⟨hw, by simp [hp]⟩⟩
  · obtain ⟨hm, hp⟩ := List.mem_filter.1 e
    obtain ⟨m, e⟩ := h.h2 v w b hm
    exact ⟨m, (h2 v (by simpa using hp)).trans e⟩

structure InvG (R : Rules) (σ : State) (G : VId → K) (Γ : Nat → Ctx) : Prop where
  core  : Core σ.mem G
  hold  : HoldOK R σ.mem σ.holds
  fresh : Fresh σ.mem σ.nxt
  run   : ∀ t, σ.st t = .run → Match t (Γ t) G ∧ ((Γ t).wire = true → σ.mem (.wire t) ≠ .nul) ∧
            ((Γ t).wire = false → σ.mem (.wire t) = .nul) ∧
            ∃ E, checkL R (σ.code t) (Γ t) = some E ∧ final (σ.ret t) E = true
  act   : ∀ v, G v ≠ .dead → (σ.st v.1).active
  /-- a borrow that crosses tasks looks at a global, or comes from the scope that waits for the task -/
  cross : ∀ v m u, G v = .bor m u → v.1 ≠ u.1 → (u.1 = 0 ∧ m = .shr) ∨ (u.1 ≠ 0 ∧ σ.par v.1 = some u.1 ∧
            (σ.st u.1 = .run → ∃ m' y, look (Γ u.1) u.2 = .lent m' y (σ.tag v.1)))
  fam   : ∀ v m u, G v = .bor m u → u.1 = 0 ∨ σ.grp v.1 = σ.grp u.1
  resn  : ∀ t, (σ.st t).active → σ.mem (.res t) = .nul
  chan  : ∀ c k, σ.hd c ≤ k → k < σ.tl c → σ.mem (.slot c k) ≠ .nul
  born  : ∀ t, σ.st t ≠ .none → t < σ.nxt
  globs : ∀ g, G (0, g) = .dead ∨ G (0, g) = .own
  proc  : σ.st 0 = .proc ∨ (σ.st 0 = .done ∧ ∀ t, ¬ (σ.st t).active)

def Inv (R : Rules) (σ : State) : Prop := ∃ G Γ, InvG R σ G Γ

theorem InvG.nz {R σ G Γ} (h : InvG R σ G Γ) {t} (ht : σ.st t = .run) : t ≠ 0 := by
  rintro rfl; rcases h.proc with e | ⟨e, _⟩ <;> rw [e] at ht <;> cases ht

theorem InvG.proc_run {R σ G Γ} (h : InvG R σ G Γ) {t} (ht : σ.st t = .run) : σ.st 0 = .proc :=
  h.proc.elim id fun ⟨_, h'⟩ => absurd (show (σ.st t).active by rw [ht]; trivial) (h' t)

/-- everybody only looks at globals -/
theorem InvG.gshr {R σ G Γ} (h : InvG R σ G Γ) {v m g} (e : G v = .bor m (0, g)) : m = .shr := by
  by_cases hv : v.1 = 0
  · obtain ⟨a, x⟩ := v; cases hv
    rcases h.globs x with e' | e' <;> rw [e'] at e <;> cases e
  · rcases h.cross v m _ e hv with ⟨_, a⟩ | ⟨a, _⟩
    · exact a
    · exact absurd rfl a

theorem InvG.kidsIn {R σ G Γ} (h : InvG R σ G Γ) {t} (ht : σ.st t = .run) : KidsIn t (Γ t) G := by
  intro v m x e hv
  rcases h.cross v m _ e hv with ⟨a, _⟩ | ⟨_, _, b⟩
  · exact absurd a (h.nz ht)
  · obtain ⟨m', y, e'⟩ := b ht
    exact ⟨m', y, _, e'⟩

theorem InvG.pick {R σ G Γ} (h : InvG R σ G Γ) {t} (ht : σ.st t = .run) {y Q} (hp : Pick σ t y Q) : Q.id < σ.nxt :=
  h.fresh.inside hp.1 (h.fresh.tgt (h.born t (by simp [ht])))

/-- One step of task `t` that changes only its own names, and perhaps brings a global to life. -/
theorem InvG.local0 {R σ G Γ} (h : InvG R σ G Γ) {t} (ht : σ.st t = .run) {μ' n' hs' hd' tl' G' Γt k}
    (core' : Core μ' G') (hold' : HoldOK R μ' hs') (fr' : Fresh μ' n') (hn : σ.nxt ≤ n')
    (oth : ∀ v, v.1 ≠ t → v.1 ≠ 0 → G' v = G v) (zo : ∀ g, G' (0, g) = .dead ∨ G' (0, g) = .own)
    (wo : ∀ t', t' ≠ t → μ' (.wire t') = σ.mem (.wire t'))
    (ma : Match t Γt G') (w1 : Γt.wire = true → μ' (.wire t) ≠ .nul) (w2 : Γt.wire = false → μ' (.wire t) = .nul)
    (ck : ∃ E, checkL R k Γt = some E ∧ final (σ.ret t) E = true)
    (le : ∀ x m y s, look (Γ t) x = .lent m y s → (∀ c, σ.par c = some t → σ.tag c = s → ¬ (σ.st c).active) ∨
      look Γt x = .lent m y s)
    (src : ∀ x m u, G' (t, x) = .bor m u → (u.1 = t ∨ (u.1 = 0 ∧ m = .shr)) ∨ G (t, x) = .bor m u)
    (rs : ∀ t', (σ.st t').active → σ.mem (.res t') = .nul → μ' (.res t') = .nul)
    (chn : ∀ c k, hd' c ≤ k → k < tl' c → μ' (.slot c k) ≠ .nul) :
    Inv R { σ with mem := μ', nxt := n', holds := hs', hd := hd', tl := tl', code := upd σ.code t k } := by
  have zb : ∀ {v : VId} {m u}, G' v = .bor m u → v.1 ≠ 0 := by
    rintro ⟨a, x⟩ m u e rfl
    rcases zo x with e' | e' <;> rw [e'] at e <;> cases e
  refine ⟨G', upd Γ t Γt, core', hold', fr', ?_, ?_, ?_, ?_, ?_, chn, ?_, zo, h.proc⟩
  · intro t' ht'
    by_cases e : t' = t
    · subst e; simpa using ⟨ma, w1, w2, ck⟩
    · obtain ⟨a, b, c, d⟩ := h.run t' ht'
      simp only [upd_ne _ _ e, wo t' e]
      exact ⟨fun x => by rw [oth _ e (h.nz ht')]; exact a x, b, c, d⟩
  · intro v hv
    by_cases e : v.1 = t
    · show (σ.st v.1).active; rw [e, ht]; trivial
    · by_cases e0 : v.1 = 0
      · show (σ.st v.1).active; rw [e0, h.proc_run ht]; trivial
      · exact h.act v (oth v e e0 ▸ hv)
  · intro v m u e hv
    by_cases hvt : v.1 = t
    · obtain ⟨t', x⟩ := v; cases hvt
      rcases src x m u e with (e' | e') | e'
      · exact absurd e'.symm hv
      · exact .inl e'
      · rcases h.cross _ m u e' hv with g | ⟨z, a, b⟩
        · exact .inl g
        refine .inr ⟨z, a, fun hu => ?_⟩
        rw [upd_ne _ _ (Ne.symm hv)]; exact b hu
    · rw [oth v hvt (zb e)] at e
      rcases h.cross v m u e hv with g | ⟨z, a, b⟩
      · exact .inl g
      refine .inr ⟨z, a, fun hu => ?_⟩
      by_cases hut : u.1 = t
      · obtain ⟨m', y, e'⟩ := b hu
        rw [hut] at e' ⊢; simp only [upd_same]
        rcases le _ _ _ _ e' with g | g
        · exact absurd (h.act v (by simp [e])) (g _ (hut ▸ a) rfl)
        · exact ⟨m', y, g⟩
      · rw [upd_ne _ _ hut]; exact b hu
  · intro v m u e
    by_cases hvt : v.1 = t
    · obtain ⟨t', x⟩ := v; cases hvt
      rcases src x m u e with (e' | e') | e'
      · right; show σ.grp _ = σ.grp _; rw [e']
      · exact .inl e'.1
      · exact h.fam _ m u e'
    · exact h.fam v m u (oth v hvt (zb e) ▸ e)
  · intro t' ht'; exact rs t' ht' (h.resn t' ht')
  · intro t' ht'; exact Nat.lt_of_lt_of_le (h.born t' ht') hn

theorem InvG.local_ {R σ G Γ} (h : InvG R σ G Γ) {t} (ht : σ.st t = .run) {μ' n' hs' hd' tl' G' Γt k}
    (core' : Core μ' G') (hold' : HoldOK R μ' hs') (fr' : Fresh μ' n') (hn : σ.nxt ≤ n')
    (oth : ∀ v, v.1 ≠ t → G' v = G v) (wo : ∀ t', t' ≠ t → μ' (.wire t') = σ.mem (.wire t'))
    (ma : Match t Γt G') (w1 : Γt.wire = true → μ' (.wire t) ≠ .nul) (w2 : Γt.wire = false → μ' (.wire t) = .nul)
    (ck : ∃ E, checkL R k Γt = some E ∧ final (σ.ret t) E = true)
    (le : ∀ x m y s, look (Γ t) x = .lent m y s → (∀ c, σ.par c = some t → σ.tag c = s → ¬ (σ.st c).active) ∨
      look Γt x = .lent m y s)
    (src : ∀ x m u, G' (t, x) = .bor m u → (u.1 = t ∨ (u.1 = 0 ∧ m = .shr)) ∨ G (t, x) = .bor m u)
    (rs : ∀ t', (σ.st t').active → σ.mem (.res t') = .nul → μ' (.res t') = .nul)
    (chn : ∀ c k, hd' c ≤ k → k < tl' c → μ' (.slot c k) ≠ .nul) :
    Inv R { σ with mem := μ', nxt := n', holds := hs', hd := hd', tl := tl', code := upd σ.code t k } :=
  h.local0 ht core' hold' fr' hn (fun v h1 _ => oth v h1)
    (fun g => by rw [oth (0, g) (Ne.symm (h.nz ht))]; exact h.globs g) wo ma w1 w2 ck le src rs chn

/-! ### each statement -/

theorem req_some {α} {b : Bool} {o : Option α} {a} (h : req b o = some a) : b = true ∧ o = some a := by
  cases b <;> simp_all [req]

theorem decl_some {Γ x k Γ'} (h : decl Γ x k = some Γ') : x < Γ.v.length ∧ look Γ x = .dead ∧ Γ' = setv Γ x k := by
  obtain ⟨a, b⟩ := req_some h; cases b; simpa using a

theorem Match.dead {t Γ G x} (ma : Match t Γ G) (h : look Γ x = .dead) : G (t, x) = .dead := by
  have := ma x; rwa [h] at this

theorem lent_kill {Γ₀ : Ctx} {x} (hx : ∀ m y s, look Γ₀ x ≠ .lent m y s) {z m y s} (e : look Γ₀ z = .lent m y s) :
    look (setv Γ₀ x .dead) z = .lent m y s := by
  rw [look_kill]; split
  · next e' => subst e'; exact absurd e (hx _ _ _)
  · exact e

theorem src_kill {G : VId → K} {t x z m u} (e : upd G (t, x) .dead (t, z) = .bor m u) : G (t, z) = .bor m u := by
  by_cases hz : z = x
  · subst hz; simp at e
  · rwa [upd_ne _ _ (by simpa using hz)] at e

theorem give_own {Γ₀ : Ctx} {x} (h : canGive Γ₀ x = true) : ∀ m y s, look Γ₀ x ≠ .lent m y s := by
  simp only [canGive, Bool.and_eq_true, decide_eq_true_eq] at h; simp [h.1]

theorem wire_orphan {μ : Mem} {t P} : ¬ Child μ P (.wire t) := fun c => c.top trivial
theorem slot_orphan {μ : Mem} {c j P} : ¬ Child μ P (.slot c j) := fun h => h.top trivial

theorem kids_gone {G : VId → K} {u : VId} (h : ∀ v m', G v = .bor m' u → Mode.mut = .shr ∧ m' = .shr) :
    ∀ w m, G w ≠ .bor m u := fun w m e => by cases (h w m e).1

theorem Core.no_wire {μ G v t Q} (h : Core μ G) (hv : G v ≠ .dead) (hi : Inside μ (Bg.tgt μ v) Q) : Q ≠ .wire t := by
  rintro rfl
  obtain ⟨r, hr, _, hr'⟩ := h.has_root hv
  have e := inside_top (hr'.trans hi) trivial
  cases er : G r with
  | own => rw [tgt_own (h.vown r er).2] at e; cases e
  | grd m => obtain ⟨b, hb⟩ := h.vgrd r m er; rw [tgt_grd hb] at e; cases e
  | _ => rw [er] at hr; exact hr.elim

section ops
variable {R : Rules} {σ : State} {G : VId → K} {Γ : Nat → Ctx} {t : Nat} {k : List Stmt} {s : Stmt}

theorem InvG.split (h : InvG R σ G Γ) (ht : σ.st t = .run) (hc : σ.code t = s :: k) :
    ∃ Γ₁, check R s (Γ t) = some Γ₁ ∧ ∃ E, checkL R k Γ₁ = some E ∧ final (σ.ret t) E = true := by
  obtain ⟨_, _, _, E, h1, h2⟩ := h.run t ht
  rw [hc] at h1
  obtain ⟨Γ₁, a, b⟩ := Option.bind_eq_some_iff.1 h1
  exact ⟨Γ₁, a, E, b, h2⟩

/-- a step that changes only the program counter -/
theorem InvG.code_ (h : InvG R σ G Γ) (ht : σ.st t = .run) {k' : List Stmt} {Γt : Ctx}
    (hl : ∀ x, KM t (look (Γ t) x) (G (t, x)) → KM t (look Γt x) (G (t, x))) (hw : Γt.wire = (Γ t).wire)
    (le : ∀ x m y s, look (Γ t) x = .lent m y s → (∀ c, σ.par c = some t → σ.tag c = s → ¬ (σ.st c).active) ∨
      look Γt x = .lent m y s)
    (ck : ∃ E, checkL R k' Γt = some E ∧ final (σ.ret t) E = true) :
    Inv R { σ with code := upd σ.code t k' } := by
  obtain ⟨a, b, c, _⟩ := h.run t ht
  exact h.local_ ht (hs' := σ.holds) (hd' := σ.hd) (tl' := σ.tl) (n' := σ.nxt) h.core h.hold h.fresh (Nat.le_refl _)
    (fun _ _ => rfl) (fun _ _ => rfl) (fun x => hl x (a x)) (hw ▸ b) (hw ▸ c) ck le (fun _ _ _ e => .inr e)
    (fun _ _ e => e) h.chan

theorem InvG.code' (h : InvG R σ G Γ) (ht : σ.st t = .run) {k' : List Stmt}
    (ck : ∃ E, checkL R k' (Γ t) = some E ∧ final (σ.ret t) E = true) : Inv R { σ with code := upd σ.code t k' } :=
  h.code_ ht (fun _ => id) rfl (fun _ _ _ _ e => .inr e) ck

/-- `x` gets a new value, taken from nowhere -/
theorem InvG.decl_ (h : InvG R σ G Γ) (ht : σ.st t = .run) {x k₀ k₁ Γ₁ v n' hs' hd' tl'}
    (hd : decl (Γ t) x k₀ = some Γ₁) (hkm : KM t k₀ k₁) (hk : Core.NewOK σ.mem G v k₁)
    (hv : ∀ A, σ.mem A = v → v.lin = false)
    (hold' : HoldOK R (upd σ.mem (.var (t, x)) v) hs') (hn : σ.nxt ≤ n') (hvn : v.lt n')
    (src : ∀ m u, k₁ = .bor m u → u.1 = t ∨ (u.1 = 0 ∧ m = .shr))
    (chn : ∀ c k, hd' c ≤ k → k < tl' c → σ.mem (.slot c k) ≠ .nul)
    (ck : ∃ E, checkL R k Γ₁ = some E ∧ final (σ.ret t) E = true) :
    Inv R { σ with mem := upd σ.mem (.var (t, x)) v, nxt := n', holds := hs', hd := hd', tl := tl',
                   code := upd σ.code t k } := by
  obtain ⟨a, b, c, _⟩ := h.run t ht
  obtain ⟨hx, hx', rfl⟩ := decl_some hd
  have hP : ∀ {P : Pos}, (∀ z, P ≠ .var z) → upd σ.mem (.var (t, x)) v P = σ.mem P := fun hP => upd_ne _ _ (hP _)
  have hG : ∀ v, v ≠ (t, x) → upd G (t, x) k₁ v = G v := fun v hv => upd_ne _ _ hv
  refine h.local_ ht (h.core.declare (a.dead hx') hv hk) hold'
    ((h.fresh.mono hn).upd (Nat.lt_of_lt_of_le (h.born t (by simp [ht])) hn) hvn) hn
    (fun v hv => hG v (by rintro rfl; exact hv rfl)) (fun t' _ => hP (by simp)) (a.set hx hkm)
    ?_ ?_ ck ?_ ?_ ?_ ?_
  · intro e; rw [hP (by simp)]; exact b e
  · intro e; rw [hP (by simp)]; exact c e
  · intro z m y s e
    refine .inr ?_
    rw [look_set hx]; split
    · next e' => subst e'; rw [hx'] at e; cases e
    · exact e
  · intro z m u e
    by_cases hz : z = x
    · subst hz; simp at e; exact .inl (src m u e)
    · rw [hG _ (by simpa using hz)] at e; exact .inr e
  · intro t' _ e; rw [hP (by simp)]; exact e
  · intro c k h1 h2; rw [hP (by simp)]; exact chn c k h1 h2

theorem InvG.dead_nul (h : InvG R σ G Γ) (ht : σ.st t = .run) {x} (hx : look (Γ t) x = .dead) :
    σ.mem (.var (t, x)) = .nul := h.core.vdead _ ((h.run t ht).1.dead hx)

theorem step_new (h : InvG R σ G Γ) (ht : σ.st t = .run) {x} (hc : σ.code t = .new x :: k) :
    Inv R { σ with mem := upd σ.mem (.var (t, x)) (.obj σ.nxt), nxt := σ.nxt + 1, code := upd σ.code t k } := by
  obtain ⟨Γ₁, c1, ck⟩ := h.split ht hc
  have hx := (decl_some c1).2.1
  exact h.decl_ ht (hs' := σ.holds) (hd' := σ.hd) (tl' := σ.tl) (k₁ := .own) c1 rfl ⟨by simp, rfl⟩
    (h.fresh.absent (by simp [Val.lt]))
    (h.hold.same (SameG.refl.upd (.inl (by rw [h.dead_nul ht hx]; rfl)) (.inl rfl))) (Nat.le_succ _)
    (by simp [Val.lt]) (by simp) h.chan ck

theorem step_copy (h : InvG R σ G Γ) (ht : σ.st t = .run) {x y Q} (hc : σ.code t = .copy x y :: k)
    (hp : Pick σ t y Q) (hl : (σ.mem Q).lin = false) (hr : (σ.mem Q).isRef = false) :
    Inv R { σ with mem := upd σ.mem (.var (t, x)) (σ.mem Q), code := upd σ.code t k } := by
  obtain ⟨Γ₁, c1, ck⟩ := h.split ht hc
  have c1 := (req_some c1).2
  have hx := (decl_some c1).2.1
  exact h.decl_ ht (n' := σ.nxt) (hs' := σ.holds) (hd' := σ.hd) (tl' := σ.tl) (k₁ := .own) c1 rfl ⟨hp.2, hr⟩
    (fun _ _ => hl) (h.hold.same (SameG.refl.upd (.inl (by rw [h.dead_nul ht hx]; rfl)) (.inl (Val.not_grd hr))))
    (Nat.le_refl _) (h.fresh.old _) (by simp) h.chan ck

theorem step_chan (h : InvG R σ G Γ) (ht : σ.st t = .run) {x} (hc : σ.code t = .chan x :: k) :
    Inv R { σ with mem := upd σ.mem (.var (t, x)) (.chan σ.nxt), nxt := σ.nxt + 1,
                   hd := upd σ.hd σ.nxt 0, tl := upd σ.tl σ.nxt 0, code := upd σ.code t k } := by
  obtain ⟨Γ₁, c1, ck⟩ := h.split ht hc
  have hx := (decl_some c1).2.1
  refine h.decl_ ht (hs' := σ.holds) (k₁ := .own) c1 rfl ⟨by simp, rfl⟩ (fun _ _ => rfl)
    (h.hold.same (SameG.refl.upd (.inl (by rw [h.dead_nul ht hx]; rfl)) (.inl rfl))) (Nat.le_succ _)
    (by simp [Val.lt]) (by simp) ?_ ck
  intro c j h1 h2
  by_cases e : c = σ.nxt
  · subst e; simp at h2
  · rw [upd_ne _ _ e] at h1 h2; exact h.chan c j h1 h2

theorem step_borrow (h : InvG R σ G Γ) (ht : σ.st t = .run) {m x y Q} (hc : σ.code t = .borrow m x y :: k)
    (hp : Pick σ t y Q) :
    Inv R { σ with mem := upd σ.mem (.var (t, x)) (.ref m Q), code := upd σ.code t k } := by
  obtain ⟨Γ₁, c1, ck⟩ := h.split ht hc
  obtain ⟨c0, c1⟩ := req_some c1
  have hx := (decl_some c1).2.1
  obtain ⟨u1, u2, u3⟩ := use_ok (h.run t ht).1 (h.kidsIn ht) c0
  exact h.decl_ ht (n' := σ.nxt) (hs' := σ.holds) (hd' := σ.hd) (tl' := σ.tl) (k₁ := .bor m (t, y)) c1 rfl
    ⟨Q, rfl, hp.1, hp.2, u1, u2, u3⟩ (fun _ _ => rfl)
    (h.hold.same (SameG.refl.upd (.inl (by rw [h.dead_nul ht hx]; rfl)) (.inl rfl))) (Nat.le_refl _)
    (h.pick ht hp) (by rintro m u e; cases e; exact .inl rfl) h.chan ck

/-- a global that holds something is an owner -/
theorem InvG.glob_own (h : InvG R σ G Γ) {g Q} (hi : Inside σ.mem (.var (0, g)) Q) (hn : σ.mem Q ≠ .nul) :
    G (0, g) = .own ∧ tgt σ.mem (0, g) = .var (0, g) := by
  have e : G (0, g) = .own := by
    refine (h.globs g).resolve_left fun hd => ?_
    have e0 := h.core.vdead _ hd
    rcases inside_cases hi with rfl | ha
    · exact hn e0
    · have := ha.lin; rw [e0] at this; cases this
  exact ⟨e, tgt_own (h.core.vown _ e).2⟩

theorem step_glob (hR : R.OK) (h : InvG R σ G Γ) (ht : σ.st t = .run) {m x g Q} (hc : σ.code t = .glob m x g :: k)
    (hi : Inside σ.mem (.var (0, g)) Q) (hn : σ.mem Q ≠ .nul) :
    Inv R { σ with mem := upd σ.mem (.var (t, x)) (.ref m Q), code := upd σ.code t k } := by
  obtain ⟨Γ₁, c1, ck⟩ := h.split ht hc
  obtain ⟨c0, c1⟩ := req_some c1
  simp only [hR.2.2.2.2, Bool.or_false, decide_eq_true_eq] at c0
  subst c0
  have hx := (decl_some c1).2.1
  obtain ⟨go, gt⟩ := h.glob_own hi hn
  exact h.decl_ ht (n' := σ.nxt) (hs' := σ.holds) (hd' := σ.hd) (tl' := σ.tl) (k₁ := .bor .shr (0, g)) c1
    ⟨rfl, h.nz ht, g, rfl⟩
    ⟨Q, rfl, by rw [gt]; exact hi, hn, by simp [go], by simp, fun w m' e => ⟨rfl, h.gshr e⟩⟩ (fun _ _ => rfl)
    (h.hold.same (SameG.refl.upd (.inl (by rw [h.dead_nul ht hx]; rfl)) (.inl rfl))) (Nat.le_refl _)
    (h.fresh.inside hi (Nat.lt_of_le_of_lt (Nat.zero_le _) (h.born t (by simp [ht]))))
    (by rintro m u e; cases e; exact .inr ⟨rfl, rfl⟩) h.chan ck

/-- the new guard, whichever rule let it through -/
theorem step_lock (h : InvG R σ G Γ) (ht : σ.st t = .run) {m x y Q b w} (hc : σ.code t = .lock m x y :: k)
    (hp : Pick σ t y Q) (hb : σ.mem Q = .mtx b)
    (hs : ∀ v m', σ.mem (.var v) = .grd m' b → v.1 = t ∧ R.relock ≠ .panic ∧ m = .shr ∧ m' = .shr) :
    Inv R { σ with mem := upd σ.mem (.var (t, x)) (.grd m b),
                   holds := upd σ.holds b (((t, x), w) :: σ.holds b), code := upd σ.code t k } := by
  obtain ⟨Γ₁, c1, ck⟩ := h.split ht hc
  obtain ⟨c0, c1⟩ := req_some c1
  have hx := h.dead_nul ht (decl_some c1).2.1
  have hbn : b < σ.nxt := by have := h.fresh.old Q; rwa [hb] at this
  have hm : ∀ v, v ≠ (t, x) → upd σ.mem (.var (t, x)) (.grd m b) (.var v) = σ.mem (.var v) :=
    fun v hv => upd_ne _ _ (by simpa using hv)
  refine h.decl_ ht (n' := σ.nxt) (hd' := σ.hd) (tl' := σ.tl) (k₁ := .grd m) c1 rfl
    ⟨b, rfl, fun w m' e => (hs w m' e).2.2⟩ (fun _ _ => rfl) ⟨?_, ?_, ?_⟩ (Nat.le_refl _) hbn (by simp) h.chan ck
  · intro v m' b' e
    by_cases hv : v = (t, x)
    · subst hv; simp at e; obtain ⟨_, rfl⟩ := e; exact ⟨w, by simp⟩
    · rw [hm v hv] at e
      obtain ⟨w', hw⟩ := h.hold.h1 v m' b' e
      by_cases hbb : b' = b
      · subst hbb; exact ⟨w', by simp [hw]⟩
      · exact ⟨w', by rwa [upd_ne _ _ hbb]⟩
  · intro v w' b' e
    by_cases hv : v = (t, x)
    · subst hv
      by_cases hbb : b' = b
      · subst hbb; exact ⟨m, by simp⟩
      · rw [upd_ne _ _ hbb] at e
        obtain ⟨m', e⟩ := h.hold.h2 _ _ _ e; rw [hx] at e; cases e
    · rw [hm v hv]
      by_cases hbb : b' = b
      · subst hbb
        simp only [upd_same, List.mem_cons, Prod.mk.injEq] at e
        rcases e with e | e
        · exact absurd e.1 hv
        · exact h.hold.h2 _ _ _ e
      · rw [upd_ne _ _ hbb] at e; exact h.hold.h2 _ _ _ e
  · intro v v' m1 m2 b' e e'
    by_cases hv : v = (t, x) <;> by_cases hv' : v' = (t, x)
    · subst hv; subst hv'; exact ⟨rfl, fun _ => rfl⟩
    · subst hv; rw [hm v' hv'] at e'; simp at e; obtain ⟨_, rfl⟩ := e
      have := hs v' m2 e'; exact ⟨this.1.symm, fun hr => absurd hr this.2.1⟩
    · subst hv'; rw [hm v hv] at e; simp at e'; obtain ⟨_, rfl⟩ := e'
      have := hs v m1 e; exact ⟨this.1, fun hr => absurd hr this.2.1⟩
    · rw [hm v hv] at e; rw [hm v' hv'] at e'; exact h.hold.h3 _ _ _ _ _ e e'

theorem step_drop (h : InvG R σ G Γ) (ht : σ.st t = .run) {x} (hc : σ.code t = .drop x :: k) :
    Inv R { σ with mem := upd σ.mem (.var (t, x)) .nul,
                   holds := unlock (fun v => decide (v = (t, x))) σ.holds, code := upd σ.code t k } := by
  obtain ⟨Γ₁, c1, ck⟩ := h.split ht hc
  obtain ⟨c0, c1⟩ := req_some c1
  cases c1
  simp only [Bool.and_eq_true] at c0
  obtain ⟨ma, w1, w2, _⟩ := h.run t ht
  have nl : ∀ m y s, look (Γ t) x ≠ .lent m y s := by intro m y s e; simp [e, allows] at c0
  have hk : ∀ w m, G w ≠ .bor m (t, x) := kids_gone fun v m' e => kids_none ma (h.kidsIn ht) nl c0.2 e
  have hP : ∀ {P : Pos}, (∀ z, P ≠ .var z) → upd σ.mem (.var (t, x)) .nul P = σ.mem P := fun hP => upd_ne _ _ (hP _)
  exact h.local_ ht (hd' := σ.hd) (tl' := σ.tl) (n' := σ.nxt) (h.core.kill1 hk)
    (h.hold.unlock _ (fun v hv => by simp at hv; subst hv; simp)
      (fun v hv => upd_ne _ _ (by simpa using hv)))
    (h.fresh.upd (P := .var (t, x)) (h.born t (by simp [ht])) trivial) (Nat.le_refl _)
    (fun v hv => upd_ne _ _ (by rintro rfl; exact hv rfl)) (fun t' _ => hP (by simp)) ma.kill
    (fun e => by rw [hP (by simp)]; exact w1 e) (fun e => by rw [hP (by simp)]; exact w2 e) ck
    (fun _ _ _ _ e => .inr (lent_kill nl e)) (fun _ _ _ e => .inr (src_kill e))
    (fun t' _ e => by rw [hP (by simp)]; exact e) (fun c j a b => by rw [hP (by simp)]; exact h.chan c j a b)

theorem step_load (hR : R.OK) (h : InvG R σ G Γ) (ht : σ.st t = .run) {x} (hc : σ.code t = .load x :: k) :
    Inv R { σ with mem := upd (upd σ.mem (.var (t, x)) .nul) (.wire t) (σ.mem (.var (t, x))),
                   code := upd σ.code t k } := by
  obtain ⟨Γ₁, c1, ck⟩ := h.split ht hc
  obtain ⟨c0, c1⟩ := req_some c1
  cases c1
  simp only [hR.2.2.2.1, Bool.and_eq_true, Bool.false_and, Bool.or_false, Bool.not_eq_true'] at c0
  obtain ⟨ma, w1, w2, _⟩ := h.run t ht
  obtain ⟨go, gk⟩ := give_ok ma (h.kidsIn ht) c0.2
  obtain ⟨vn, vr⟩ := h.core.vown _ go
  have htn := h.born t (by simp [ht])
  have core1 := h.core.kill1 gk
  have core2 := core1.fill (P := .wire t) (v := σ.mem (.var (t, x))) (fun z => .inl (by simp))
    (by rw [upd_ne _ _ (by simp), w2 c0.1]; rfl) (Core.gone h.core.uniq rfl) vr vn
  have hP : ∀ {P : Pos}, (∀ z, P ≠ .var z) → P ≠ .wire t →
    upd (upd σ.mem (.var (t, x)) .nul) (.wire t) (σ.mem (.var (t, x))) P = σ.mem P :=
      fun h1 h2 => (upd_ne _ _ h2).trans (upd_ne _ _ (h1 _))
  exact h.local_ ht (Γt := { setv (Γ t) x .dead with wire := true }) (hs' := σ.holds) (hd' := σ.hd) (tl' := σ.tl) (n' := σ.nxt) core2
    (h.hold.same ((SameG.refl.upd (.inl (Val.not_grd vr)) (.inl rfl)).upd (.inr (by simp)) (.inr (by simp))))
    ((h.fresh.upd (P := .var (t, x)) (v := .nul) htn trivial).upd (P := .wire t) htn (h.fresh.old _)) (Nat.le_refl _)
    (fun v hv => upd_ne _ _ (by rintro rfl; exact hv rfl))
    (fun t' e => hP (by simp) (by simpa using e)) ma.kill (fun _ => by simpa using vn) (by simp) ck
    (fun z m y s e => .inr (lent_kill (give_own c0.2) e)) (fun z m u e => .inr (src_kill e))
    (fun t' _ e => by rw [hP (by simp) (by simp)]; exact e)
    (fun c j a b => by rw [hP (by simp) (by simp)]; exact h.chan c j a b)

/-- the wire is emptied -/
theorem InvG.unwire (h : InvG R σ G Γ) (t : Nat) : Core (upd σ.mem (.wire t) .nul) G :=
  h.core.empty (by simp) (by simp) fun _ => wire_orphan

/-- the value on the wire goes to a place that has been emptied -/
theorem InvG.put (h : InvG R σ G Γ) (ht : σ.st t = .run) {Γ₁ : Ctx} {P} {tl' : Nat → Nat}
    (hw : (Γ t).wire = true) (h1 : ∀ z, P ≠ .var z ∨ G z = .own)
    (core1 : Core (upd (upd σ.mem (.wire t) .nul) P .num) G)
    (hP : P.id < σ.nxt) (hw' : ∀ t', P ≠ .wire t') (hr : ∀ t', (σ.st t').active → P = .res t' → σ.mem P ≠ .nul)
    (ma' : Match t Γ₁ G) (hwf : Γ₁.wire = false)
    (le : ∀ x m y s, look (Γ t) x = .lent m y s → look Γ₁ x = .lent m y s)
    (chn : ∀ c j, σ.hd c ≤ j → j < tl' c → j < σ.tl c ∨ P = .slot c j)
    (ck : ∃ E, checkL R k Γ₁ = some E ∧ final (σ.ret t) E = true) :
    Inv R { σ with mem := upd (upd σ.mem (.wire t) .nul) P (σ.mem (.wire t)), tl := tl', code := upd σ.code t k } := by
  obtain ⟨ma, w1, w2, _⟩ := h.run t ht
  have vn := w1 hw
  have vr := h.core.noref (.wire t) (by simp)
  have hPw := hw' t
  have core2 : Core (upd (upd σ.mem (.wire t) .nul) P (σ.mem (.wire t))) G := by
    rw [← upd_upd _ P .num]
    refine core1.fill h1 (by simp [Val.lin]) (fun A e => ?_) vr vn
    by_cases e' : A = P
    · subst e'; simp at e; rw [← e]; rfl
    · rw [upd_ne _ _ e'] at e; exact Core.gone h.core.uniq rfl A e
  have hQ : ∀ {A : Pos}, A ≠ P → A ≠ .wire t → upd (upd σ.mem (.wire t) .nul) P (σ.mem (.wire t)) A = σ.mem A :=
    fun h1 h2 => (upd_ne _ _ h1).trans (upd_ne _ _ h2)
  have htn := h.born t (by simp [ht])
  refine h.local_ ht (hs' := σ.holds) (hd' := σ.hd) (n' := σ.nxt) core2 (h.hold.same ?_)
    ((h.fresh.upd (P := .wire t) (v := .nul) htn trivial).upd hP (h.fresh.old _)) (Nat.le_refl _) (fun _ _ => rfl)
    (fun t' e => hQ (hw' t').symm (by simpa using e)) ma' (by simp [hwf])
    (fun _ => by rw [upd_ne _ _ hPw.symm]; simp) ck (fun x m y s e => .inr (le x m y s e)) (fun z m u e => .inr e) ?_ ?_
  · refine (SameG.refl.upd (.inr (by simp)) (.inr (by simp))).upd ?_ (.inl (Val.not_grd vr))
    by_cases hv : ∃ z, P = .var z
    · obtain ⟨z, rfl⟩ := hv
      have := (h1 z).elim (fun h => absurd rfl h) id
      rw [upd_ne _ _ hPw]; exact .inl (Val.not_grd (h.core.vown z this).2)
    · exact .inr fun z e => hv ⟨z, e⟩
  · intro t' ha e
    by_cases e' : Pos.res t' = P
    · have g := hr t' ha e'.symm
      rw [← e'] at g; exact absurd e g
    · rw [hQ e' (by simp)]; exact e
  · intro c j a b
    by_cases e' : Pos.slot c j = P
    · subst e'; simpa using vn
    · rw [hQ e' (by simp)]
      rcases chn c j a b with g | g
      · exact h.chan c j a g
      · exact absurd g.symm e'

theorem step_land (h : InvG R σ G Γ) (ht : σ.st t = .run) {x} (hc : σ.code t = .land x :: k) :
    Inv R { σ with mem := upd (upd σ.mem (.wire t) .nul) (.var (t, x)) (σ.mem (.wire t)),
                   code := upd σ.code t k } := by
  obtain ⟨Γ₁, c1, ck⟩ := h.split ht hc
  obtain ⟨c0, c1⟩ := req_some c1
  obtain ⟨hx, hx', rfl⟩ := decl_some c1
  obtain ⟨ma, w1, w2, _⟩ := h.run t ht
  have vn := w1 c0
  have vr := h.core.noref (.wire t) (by simp)
  have htn := h.born t (by simp [ht])
  have hQ : ∀ {A : Pos}, (∀ z, A ≠ .var z) → A ≠ .wire t →
    upd (upd σ.mem (.wire t) .nul) (.var (t, x)) (σ.mem (.wire t)) A = σ.mem A :=
      fun h1 h2 => (upd_ne _ _ (h1 _)).trans (upd_ne _ _ h2)
  refine h.local_ ht (hs' := σ.holds) (hd' := σ.hd) (tl' := σ.tl) (n' := σ.nxt)
    ((h.unwire t).declare (k := .own) (ma.dead hx') (Core.gone h.core.uniq rfl) ⟨vn, vr⟩)
    (h.hold.same ((SameG.refl.upd (.inr (by simp)) (.inr (by simp))).upd
      (.inl (by rw [upd_ne _ _ (by simp), h.dead_nul ht hx']; rfl)) (.inl (Val.not_grd vr))))
    ((h.fresh.upd (P := .wire t) (v := .nul) htn trivial).upd (P := .var (t, x)) htn (h.fresh.old _)) (Nat.le_refl _)
    (fun v hv => upd_ne _ _ (by rintro rfl; exact hv rfl)) (fun t' e => hQ (by simp) (by simpa using e))
    (Match.set (Γ := { (Γ t) with wire := false }) ma hx (k := .own) (k' := .own) rfl)
    (by simp [setv]) (fun _ => by rw [upd_ne _ _ (by simp)]; simp) ck ?_ ?_
    (fun t' _ e => by rw [hQ (by simp) (by simp)]; exact e)
    (fun c j a b => by rw [hQ (by simp) (by simp)]; exact h.chan c j a b)
  · intro z m y s e
    refine .inr ?_
    rw [look_set hx]; split
    · next e' => subst e'; have := hx'.symm.trans e; cases this
    · exact e
  · intro z m u e
    by_cases hz : z = x
    · subst hz; simp at e
    · rw [upd_ne _ _ (by simpa using hz)] at e; exact .inr e

theorem step_leak (h : InvG R σ G Γ) (ht : σ.st t = .run) {g} (hc : σ.code t = .leak g :: k)
    (h0 : σ.mem (.var (0, g)) = .nul) :
    Inv R { σ with mem := upd (upd σ.mem (.wire t) .nul) (.var (0, g)) (σ.mem (.wire t)),
                   code := upd σ.code t k } := by
  obtain ⟨Γ₁, c1, ck⟩ := h.split ht hc
  obtain ⟨c0, c1⟩ := req_some c1
  cases c1
  obtain ⟨ma, w1, w2, _⟩ := h.run t ht
  have vn := w1 c0
  have vr := h.core.noref (.wire t) (by simp)
  have htn := h.born t (by simp [ht])
  have hd : G (0, g) = .dead := (h.globs g).resolve_right fun e => (h.core.vown _ e).1 h0
  have hQ : ∀ {A : Pos}, (∀ z, A ≠ .var z) → A ≠ .wire t →
    upd (upd σ.mem (.wire t) .nul) (.var (0, g)) (σ.mem (.wire t)) A = σ.mem A :=
      fun h1 h2 => (upd_ne _ _ (h1 _)).trans (upd_ne _ _ h2)
  have hz : ∀ x, upd G (0, g) .own (t, x) = G (t, x) :=
    fun x => upd_ne _ _ (by intro e; cases e; exact h.nz ht rfl)
  refine h.local0 ht (hs' := σ.holds) (hd' := σ.hd) (tl' := σ.tl) (n' := σ.nxt) (Γt := { (Γ t) with wire := false })
    ((h.unwire t).declare (k := .own) hd (Core.gone h.core.uniq rfl) ⟨vn, vr⟩)
    (h.hold.same ((SameG.refl.upd (.inr (by simp)) (.inr (by simp))).upd
      (.inl (by rw [upd_ne _ _ (by simp), h0]; rfl)) (.inl (Val.not_grd vr))))
    ((h.fresh.upd (P := .wire t) (v := .nul) htn trivial).upd (P := .var (0, g)) (Nat.lt_of_le_of_lt (Nat.zero_le _) htn) (h.fresh.old _)) (Nat.le_refl _)
    (fun v _ hv => upd_ne _ _ (by rintro rfl; exact hv rfl)) ?_
    (fun t' e => hQ (by simp) (by simpa using e)) (fun x => by rw [hz]; exact ma x)
    (by simp) (fun _ => by rw [upd_ne _ _ (by simp)]; simp) ck (fun _ _ _ _ e => .inr e)
    (fun x m u e => .inr (by rwa [hz] at e))
    (fun t' _ e => by rw [hQ (by simp) (by simp)]; exact e)
    (fun c j a b => by rw [hQ (by simp) (by simp)]; exact h.chan c j a b)
  intro g'
  by_cases e : g' = g
  · subst e; simp
  · rw [upd_ne _ _ (by simpa using e)]; exact h.globs g'

theorem step_store (h : InvG R σ G Γ) (ht : σ.st t = .run) {y Q} (hc : σ.code t = .store y :: k) (hp : Pick σ t y Q) :
    Inv R { σ with mem := upd (upd σ.mem (.wire t) .nul) Q (σ.mem (.wire t)), code := upd σ.code t k } := by
  obtain ⟨Γ₁, c1, ck⟩ := h.split ht hc
  obtain ⟨c0, c1⟩ := req_some c1
  cases c1
  simp only [Bool.and_eq_true] at c0
  obtain ⟨ma, w1, w2, _⟩ := h.run t ht
  obtain ⟨u1, u2, u3⟩ := use_ok ma (h.kidsIn ht) c0.2
  have hi : Inside (upd σ.mem (.wire t) .nul) (tgt (upd σ.mem (.wire t) .nul) (t, y)) Q := by
    rw [tgt_congr (upd_ne _ _ (by simp))]
    exact inside_frame hp.1 fun P hP _ => upd_ne _ _ (h.core.no_wire u1 hP)
  refine h.put ht (Γ₁ := { (Γ t) with wire := false }) (tl' := σ.tl) c0.1 (fun z => ?_) ((h.unwire t).hole u1 (u2 rfl) (kids_gone u3) hi) (h.pick ht hp)
    (fun t' => h.core.no_wire u1 hp.1) (fun _ _ _ => hp.2) ma rfl (fun _ _ _ _ e => e) (fun _ _ _ b => .inl b) ck
  by_cases e : Q = .var z
  · subst e; exact .inr (h.core.at_var u1 hp.1).1
  · exact .inl e

theorem step_park (h : InvG R σ G Γ) (ht : σ.st t = .run) {y Q c} (hc : σ.code t = .park y :: k) (hp : Pick σ t y Q)
    (hq : σ.mem Q = .chan c) :
    Inv R { σ with mem := upd (upd σ.mem (.wire t) .nul) (.slot c (σ.tl c)) (σ.mem (.wire t)),
                   tl := upd σ.tl c (σ.tl c + 1), code := upd σ.code t k } := by
  obtain ⟨Γ₁, c1, ck⟩ := h.split ht hc
  obtain ⟨c0, c1⟩ := req_some c1
  cases c1
  simp only [Bool.and_eq_true] at c0
  have hcn : c < σ.nxt := by have := h.fresh.old Q; rwa [hq] at this
  -- whatever a used-up message slot holds is emptied first
  have core1 : Core (upd (upd σ.mem (.wire t) .nul) (.slot c (σ.tl c)) .num) G := by
    have a := (h.unwire t).empty (P := .slot c (σ.tl c)) (by simp) (by simp) fun _ => slot_orphan
    have b := a.fill (P := .slot c (σ.tl c)) (v := .num) (fun z => .inl (by simp)) (by simp [Val.lin]) (fun _ _ => rfl) rfl (by simp)
    rwa [upd_upd] at b
  refine h.put ht (Γ₁ := { (Γ t) with wire := false }) c0.1 (fun z => .inl (by simp)) core1 hcn (by simp) (by simp) (h.run t ht).1 rfl
    (fun _ _ _ _ e => e) ?_ ck
  intro c' j a b
  by_cases e : c' = c
  · subst e; simp at b
    rcases Nat.lt_succ_iff_lt_or_eq.1 b with b | rfl
    · exact .inl b
    · exact .inr rfl
  · rw [upd_ne _ _ e] at b; exact .inl b

theorem step_parkLost (h : InvG R σ G Γ) (ht : σ.st t = .run) {y} (hc : σ.code t = .park y :: k) :
    Inv R { σ with mem := upd σ.mem (.wire t) .nul, code := upd σ.code t k } := by
  obtain ⟨Γ₁, c1, ck⟩ := h.split ht hc
  obtain ⟨c0, c1⟩ := req_some c1
  cases c1
  obtain ⟨ma, w1, w2, _⟩ := h.run t ht
  exact h.local_ ht (hs' := σ.holds) (hd' := σ.hd) (tl' := σ.tl) (n' := σ.nxt) (h.unwire t)
    (h.hold.same (SameG.refl.upd (.inr (by simp)) (.inr (by simp))))
    (h.fresh.upd (P := .wire t) (h.born t (by simp [ht])) trivial) (Nat.le_refl _) (fun _ _ => rfl)
    (fun t' e => upd_ne _ _ (by simpa using e)) (Γt := { (Γ t) with wire := false }) ma (by simp) (by simp) ck
    (fun _ _ _ _ e => .inr e) (fun _ _ _ e => .inr e)
    (fun t' _ e => by rw [upd_ne _ _ (by simp)]; exact e)
    (fun c j a b => by rw [upd_ne _ _ (by simp)]; exact h.chan c j a b)

/-- a value comes onto the wire, from somewhere `μ₁` has emptied -/
theorem InvG.take (h : InvG R σ G Γ) (ht : σ.st t = .run) {Γ₁ : Ctx} {μ₁ : Mem} {G₁ v} {hd' : Nat → Nat}
    (hw : (Γ t).wire = false) (core1 : Core μ₁ G₁) (hv : ∀ A, μ₁ A = v → v.lin = false)
    (vr : v.isRef = false) (vn : v ≠ .nul) (vlt : v.lt σ.nxt) (hf : Fresh μ₁ σ.nxt) (sg : SameG σ.mem μ₁)
    (hG : ∀ z, z.1 ≠ t → G₁ z = G z) (hw' : ∀ t', μ₁ (.wire t') = σ.mem (.wire t'))
    (ma' : Match t Γ₁ G₁) (hwt : Γ₁.wire = true)
    (le : ∀ x m y s, look (Γ t) x = .lent m y s → look Γ₁ x = .lent m y s)
    (src : ∀ z m u, G₁ (t, z) = .bor m u → G (t, z) = .bor m u)
    (rs : ∀ t', σ.mem (.res t') = .nul → μ₁ (.res t') = .nul)
    (chn : ∀ c j, hd' c ≤ j → j < σ.tl c → μ₁ (.slot c j) ≠ .nul)
    (ck : ∃ E, checkL R k Γ₁ = some E ∧ final (σ.ret t) E = true) :
    Inv R { σ with mem := upd μ₁ (.wire t) v, hd := hd', code := upd σ.code t k } := by
  obtain ⟨ma, w1, w2, _⟩ := h.run t ht
  exact h.local_ ht (hs' := σ.holds) (tl' := σ.tl) (n' := σ.nxt)
    (core1.fill (P := .wire t) (fun z => .inl (by simp)) (by rw [hw', w2 hw]; rfl) hv vr vn)
    (h.hold.same (sg.upd (.inr (by simp)) (.inr (by simp)))) (hf.upd (P := .wire t) (h.born t (by simp [ht])) vlt) (Nat.le_refl _) hG
    (fun t' e => (upd_ne _ _ (by simpa using e)).trans (hw' t')) ma' (fun _ => by simpa using vn) (by simp [hwt]) ck
    (fun _ _ _ _ e => .inr (le _ _ _ _ e)) (fun _ _ _ e => .inr (src _ _ _ e))
    (fun t' _ e => by rw [upd_ne _ _ (by simp)]; exact rs t' e)
    (fun c j a b => by rw [upd_ne _ _ (by simp)]; exact chn c j a b)

theorem step_pluck (h : InvG R σ G Γ) (ht : σ.st t = .run) {y Q} (hc : σ.code t = .pluck y :: k) (hp : Pick σ t y Q) :
    Inv R { σ with mem := upd (upd σ.mem Q .num) (.wire t) (σ.mem Q), code := upd σ.code t k } := by
  obtain ⟨Γ₁, c1, ck⟩ := h.split ht hc
  obtain ⟨c0, c1⟩ := req_some c1
  cases c1
  simp only [Bool.and_eq_true, Bool.not_eq_true'] at c0
  obtain ⟨ma, w1, w2, _⟩ := h.run t ht
  obtain ⟨u1, u2, u3⟩ := use_ok ma (h.kidsIn ht) c0.2
  have hvar : ∀ z, Q = .var z → G z = .own := fun z e => (h.core.at_var u1 (e ▸ hp.1)).1
  have vr : (σ.mem Q).isRef = false := by
    by_cases hz : ∃ z, Q = .var z
    · obtain ⟨z, rfl⟩ := hz; exact (h.core.vown z (hvar z rfl)).2
    · exact h.core.noref Q fun z e => hz ⟨z, e⟩
  have nn : ∀ {A : Pos}, σ.mem A = .nul → upd σ.mem Q .num A = .nul := fun {A} hA => by
    rwa [upd_ne _ _ (by rintro rfl; exact hp.2 hA)]
  refine h.take ht (Γ₁ := { (Γ t) with wire := true }) (hd' := σ.hd) c0.1 (h.core.hole u1 (u2 rfl) (kids_gone u3) hp.1) (Core.gone h.core.uniq rfl) vr hp.2
    (h.fresh.old _) (h.fresh.upd (h.pick ht hp) trivial)
    (SameG.refl.upd (.inl (Val.not_grd vr)) (.inl rfl)) (fun _ _ => rfl)
    (fun t' => upd_ne _ _ (h.core.no_wire u1 hp.1).symm) ma rfl
    (fun _ _ _ _ e => e) (fun _ _ _ e => e) (fun _ e => nn e) ?_ ck
  intro c j a b
  by_cases e : Pos.slot c j = Q
  · rw [e]; simp
  · rw [upd_ne _ _ e]; exact h.chan c j a b

theorem step_pull (h : InvG R σ G Γ) (ht : σ.st t = .run) {y Q c} (hc : σ.code t = .pull y :: k) (hp : Pick σ t y Q)
    (hq : σ.mem Q = .chan c) (hl : σ.hd c < σ.tl c) :
    Inv R { σ with mem := upd (upd σ.mem (.slot c (σ.hd c)) .nul) (.wire t) (σ.mem (.slot c (σ.hd c))),
                   hd := upd σ.hd c (σ.hd c + 1), code := upd σ.code t k } := by
  obtain ⟨Γ₁, c1, ck⟩ := h.split ht hc
  obtain ⟨c0, c1⟩ := req_some c1
  cases c1
  simp only [Bool.and_eq_true, Bool.not_eq_true'] at c0
  obtain ⟨ma, w1, w2, _⟩ := h.run t ht
  have hcn : c < σ.nxt := by have := h.fresh.old Q; rwa [hq] at this
  refine h.take ht (Γ₁ := { (Γ t) with wire := true }) c0.1 (h.core.empty (P := .slot c (σ.hd c)) (by simp) (by simp) fun _ => slot_orphan)
    (Core.gone h.core.uniq rfl) (h.core.noref _ (by simp)) (h.chan c _ (Nat.le_refl _) hl)
    (h.fresh.old _) (h.fresh.upd (P := .slot c (σ.hd c)) hcn trivial)
    (SameG.refl.upd (.inr (by simp)) (.inr (by simp))) (fun _ _ => rfl) (fun t' => upd_ne _ _ (by simp)) ma rfl
    (fun _ _ _ _ e => e) (fun _ _ _ e => e) (fun _ e => by rw [upd_ne _ _ (by simp)]; exact e) ?_ ck
  intro c' j a b
  by_cases e : c' = c
  · subst e; simp at a
    rw [upd_ne _ _ (by simp; omega)]; exact h.chan _ j (by omega) b
  · rw [upd_ne _ _ e] at a; rw [upd_ne _ _ (by simp [e])]; exact h.chan c' j a b

theorem step_join (hR : R.OK) (h : InvG R σ G Γ) (ht : σ.st t = .run) {y f} (hc : σ.code t = .join y :: k)
    (hf : σ.mem (.var (t, y)) = .fut f) (hn : σ.mem (.res f) ≠ .nul) :
    Inv R { σ with mem := upd (upd (upd σ.mem (.var (t, y)) .nul) (.res f) .nul) (.wire t) (σ.mem (.res f)),
                   code := upd σ.code t k } := by
  obtain ⟨Γ₁, c1, ck⟩ := h.split ht hc
  obtain ⟨c0, c1⟩ := req_some c1
  simp only [hR.2.1, Bool.false_eq_true, if_false] at c1
  cases c1
  simp only [Bool.and_eq_true, Bool.not_eq_true'] at c0
  obtain ⟨ma, w1, w2, _⟩ := h.run t ht
  obtain ⟨go, gk⟩ := give_ok ma (h.kidsIn ht) c0.2
  have htn := h.born t (by simp [ht])
  have hfn : f < σ.nxt := by have := h.fresh.old (.var (t, y)); rwa [hf] at this
  have core1 := h.core.kill1 gk
  have core2 := core1.empty (P := .res f) (by simp) (by simp) (by
    rintro P (⟨_, _, _, e⟩ | ⟨f', e', e⟩)
    · cases e
    · cases e
      by_cases hP : P = .var (t, y)
      · subst hP; simp at e'
      · rw [upd_ne _ _ hP] at e'
        exact hP (h.core.uniq _ _ (by rw [e']; rfl) (e'.trans hf.symm)))
  have hr1 : upd σ.mem (.var (t, y)) .nul (.res f) = σ.mem (.res f) := upd_ne _ _ (by simp)
  refine h.take ht (Γ₁ := { setv (Γ t) y .dead with wire := true }) (hd' := σ.hd) c0.1 core2 ?_ (h.core.noref _ (by simp)) hn (h.fresh.old _)
    ((h.fresh.upd (P := .var (t, y)) (v := .nul) htn trivial).upd (P := .res f) (v := .nul) hfn trivial)
    ((SameG.refl.upd (.inl (by rw [hf]; rfl)) (.inl rfl)).upd (.inr (by simp)) (.inr (by simp)))
    (fun z hz => upd_ne _ _ (by rintro rfl; exact hz rfl))
    (fun t' => (upd_ne _ _ (by simp)).trans (upd_ne _ _ (by simp))) ma.kill rfl
    (fun _ _ _ _ e => lent_kill (give_own c0.2) e) (fun _ _ _ e => src_kill e) ?_ ?_ ck
  · have := Core.gone core1.uniq (P := .res f) (e := .nul) rfl
    rwa [hr1] at this
  · intro t' e
    by_cases e' : t' = f
    · subst e'; simp
    · rw [upd_ne _ _ (by simpa using e'), upd_ne _ _ (by simp)]; exact e
  · intro c j a b; rw [upd_ne _ _ (by simp), upd_ne _ _ (by simp)]; exact h.chan c j a b

theorem step_mutex (h : InvG R σ G Γ) (ht : σ.st t = .run) {x} (hc : σ.code t = .mutex x :: k) :
    Inv R { σ with mem := upd (upd (upd σ.mem (.wire t) .nul) (.box σ.nxt) (σ.mem (.wire t))) (.var (t, x)) (.mtx σ.nxt),
                   nxt := σ.nxt + 1, code := upd σ.code t k } := by
  obtain ⟨Γ₁, c1, ck⟩ := h.split ht hc
  obtain ⟨c0, c1⟩ := req_some c1
  obtain ⟨hx, hx', rfl⟩ := decl_some c1
  obtain ⟨ma, w1, w2, _⟩ := h.run t ht
  have vn := w1 c0
  have vr := h.core.noref (.wire t) (by simp)
  have htn := h.born t (by simp [ht])
  have core1 := (h.unwire t).fill (P := .box σ.nxt) (v := σ.mem (.wire t)) (fun z => .inl (by simp))
    (by rw [upd_ne _ _ (by simp), h.fresh.new _ (Nat.le_refl _)]; rfl) (Core.gone h.core.uniq rfl) vr vn
  have hQ : ∀ {A : Pos}, (∀ z, A ≠ .var z) → A ≠ .wire t → (∀ b, A ≠ .box b) →
    upd (upd (upd σ.mem (.wire t) .nul) (.box σ.nxt) (σ.mem (.wire t))) (.var (t, x)) (.mtx σ.nxt) A = σ.mem A :=
      fun h1 h2 h3 => ((upd_ne _ _ (h1 _)).trans (upd_ne _ _ (h3 _))).trans (upd_ne _ _ h2)
  have fr := h.fresh.mono (Nat.le_succ σ.nxt)
  refine h.local_ ht (hs' := σ.holds) (hd' := σ.hd) (tl' := σ.tl)
    (core1.declare (k := .own) (v := .mtx σ.nxt) (ma.dead hx') (fun _ _ => rfl) ⟨by simp, rfl⟩)
    (h.hold.same (((SameG.refl.upd (.inr (by simp)) (.inr (by simp))).upd (.inr (by simp)) (.inr (by simp))).upd
      (.inl (by rw [upd_ne _ _ (by simp), upd_ne _ _ (by simp), h.dead_nul ht hx']; rfl)) (.inl rfl)))
    (((fr.upd (P := .wire t) (v := .nul) (Nat.lt_succ_of_lt htn) trivial).upd (P := .box σ.nxt) (Nat.lt_succ_self _) (fr.old _)).upd (P := .var (t, x)) (Nat.lt_succ_of_lt htn) (Nat.lt_succ_self _))
    (Nat.le_succ _)
    (fun v hv => upd_ne _ _ (by rintro rfl; exact hv rfl)) (fun t' e => hQ (by simp) (by simpa using e) (by simp))
    (Match.set (Γ := { (Γ t) with wire := false }) ma hx (k := .own) (k' := .own) rfl)
    (by simp [setv]) (fun _ => by rw [upd_ne _ _ (by simp), upd_ne _ _ (by simp)]; simp) ck ?_ ?_
    (fun t' _ e => by rw [hQ (by simp) (by simp) (by simp)]; exact e)
    (fun c j a b => by rw [hQ (by simp) (by simp) (by simp)]; exact h.chan c j a b)
  · intro z m y s e
    refine .inr ?_
    rw [look_set hx]; split
    · next e' => subst e'; have := hx'.symm.trans e; cases this
    · exact e
  · intro z m u e
    by_cases hz : z = x
    · subst hz; simp at e
    · rw [upd_ne _ _ (by simpa using hz)] at e; exact .inr e

theorem look_unlend {Γ₀ : Ctx} {s x} : look { Γ₀ with v := Γ₀.v.map (SK.unlend s) } x = (look Γ₀ x).unlend s := by
  simp only [look, List.getD_eq_getElem?_getD, List.getElem?_map]
  cases Γ₀.v[x]? <;> rfl

theorem step_wait (h : InvG R σ G Γ) (ht : σ.st t = .run) {s} (hc : σ.code t = .wait s :: k)
    (hw : ∀ c, σ.par c = some t → σ.tag c = s → ¬ (σ.st c).active) : Inv R { σ with code := upd σ.code t k } := by
  obtain ⟨Γ₁, c1, ck⟩ := h.split ht hc
  cases c1
  refine h.code_ ht (Γt := { (Γ t) with v := (Γ t).v.map (SK.unlend s) }) (fun x hx => ?_) rfl (fun x m y s' e => ?_) ck
  · rw [look_unlend]
    cases e : look (Γ t) x <;> rw [e] at hx <;> simp only [SK.unlend] <;> try exact hx
    split <;> exact hx
  · by_cases hs : s' = s
    · subst hs; exact .inl hw
    · refine .inr ?_; rw [look_unlend, e]; simp [SK.unlend, hs]

end ops

/-! ### starting a task -/

theorem inside_nonlin {μ : Mem} {P v A B} (h : Inside μ A B) (h0 : (μ P).lin = false) : Inside (upd μ P v) A B :=
  inside_frame h fun P' _ ha => upd_ne _ _ (by rintro rfl; rw [ha.lin] at h0; cases h0)

theorem upd_dead {G : VId → K} {a v m u} (e : upd G a .dead v = .bor m u) : G v = .bor m u := by
  by_cases hv : v = a
  · subst hv; simp at e
  · rwa [upd_ne _ _ hv] at e

/-- Halfway through a `spawn`: `Γ` is what task `t` has left, `Δ` what the new task `c` has so far.
    The `₀` versions are from before the `spawn`. -/
structure Cap (t c : Nat) (d : Option Nat) (n : Nat) (μ₀ : Mem) (G₀ : VId → K) (Γ₀ : Ctx)
    (Γ Δ : Ctx) (μ : Mem) (G : VId → K) : Prop where
  core : Core μ G
  ma   : Match t Γ G
  mc   : Match c Δ G
  ki   : KidsIn t Γ G
  kc   : ∀ v m x, G v ≠ .bor m (c, x)
  src  : ∀ z m u, G (c, z) = .bor m u → (u.1 = 0 ∧ m = .shr) ∨
           (u.1 = t ∧ ∃ s, d = some s ∧ ∃ m' y, look Γ u.2 = .lent m' y s)
  gs   : ∀ v m g, G v = .bor m (0, g) → m = .shr
  zo   : ∀ g, G (0, g) = .dead ∨ G (0, g) = .own
  fr   : Fresh μ n
  ab   : ∀ P, μ P ≠ .fut c
  w    : Γ.wire = Γ₀.wire
  wc   : Δ.wire = false
  o    : ∀ v, v.1 ≠ t → v.1 ≠ c → G v = G₀ v
  nv   : ∀ P, (∀ v, P ≠ .var v) → μ P = μ₀ P
  sg   : SameG μ₀ μ
  back : ∀ x m u, G (t, x) = .bor m u → G₀ (t, x) = .bor m u
  le   : ∀ x m y s, look Γ₀ x = .lent m y s → look Γ x = .lent m y s

section spawn
variable {t c n : Nat} {d : Option Nat} {μ₀ : Mem} {G₀ : VId → K} {Γ₀ : Ctx}

theorem Cap.move1 (ht0 : t ≠ 0) (hc0 : c ≠ 0) (htc : t ≠ c) (htn : t < n) (hcn : c < n) {Γ Δ Δ' : Ctx} {μ G y}
    (h : Cap t c d n μ₀ G₀ Γ₀ Γ Δ μ G) (hy : (canGive Γ y || canShare Γ y) = true)
    (hd : decl Δ y (look Γ y).captured = some Δ') :
    ∃ G', Cap t c d n μ₀ G₀ Γ₀ (setv Γ y .dead) Δ'
      (upd (upd μ (.var (t, y)) .nul) (.var (c, y)) (μ (.var (t, y)))) G' := by
  obtain ⟨hx, hx', rfl⟩ := decl_some hd
  have hct : ∀ {a b : Nat}, ((c, a) : VId) ≠ (t, b) := fun e => htc (by cases e; rfl)
  have h0t : ∀ {a b : Nat}, ((0, a) : VId) ≠ (t, b) := fun e => ht0 (by cases e; rfl)
  -- `y` has no borrows and is not lent
  have hnl : ∀ m y' s, look Γ y ≠ .lent m y' s := by
    intro m y' s e; simp [canGive, canShare, e] at hy
  have hk : ∀ w m, G w ≠ .bor m (t, y) := by
    refine kids_gone fun v m' e => kids_none h.ma h.ki hnl ?_ e
    simp only [canGive, canShare, Bool.or_eq_true, Bool.and_eq_true] at hy
    exact hy.elim (·.2) (·.2)
  have core1 := h.core.kill1 hk
  have hdc : upd G (t, y) .dead (c, y) = .dead := by rw [upd_ne _ _ hct]; exact h.mc.dead hx'
  -- what the capture is
  have key : ∃ k', KM c (look Γ y).captured k' ∧ Core.NewOK (upd μ (.var (t, y)) .nul) (upd G (t, y) .dead) (μ (.var (t, y))) k' ∧
      (μ (.var (t, y))).isGrd = false ∧ (∀ m u, k' = .bor m u → u.1 = 0 ∧ m = .shr) := by
    have hm := h.ma y
    rw [Bool.or_eq_true] at hy
    rcases hy with hy | hy
    · have ho : look Γ y = .own := by simp only [canGive, Bool.and_eq_true, decide_eq_true_eq] at hy; exact hy.1
      rw [ho] at hm ⊢
      obtain ⟨a, b⟩ := h.core.vown _ hm
      exact ⟨.own, rfl, ⟨a, b⟩, Val.not_grd b, by simp⟩
    · simp only [canShare, Bool.and_eq_true] at hy
      cases ho : look Γ y with
      | imm m =>
        rw [ho] at hm
        obtain ⟨hs, _, g, e⟩ := hm
        subst hs
        obtain ⟨Q, hq, hi, hn⟩ := h.core.vbor _ _ _ e
        refine ⟨.bor .shr (0, g), ⟨rfl, hc0, g, rfl⟩, ⟨Q, hq, ?_, ?_, ?_, by simp, fun w m' e' => ⟨rfl, ?_⟩⟩, by rw [hq]; rfl,
          by intro m u e; cases e; exact ⟨rfl, rfl⟩⟩
        · rw [tgt_congr (upd_ne _ _ (by simpa using h0t))]
          exact inside_nonlin hi (by rw [hq]; rfl)
        · rw [upd_ne _ _ ?_]; exact hn
          rintro rfl
          have := (h.core.at_var (h.core.alive_src e) hi).1
          rw [this] at e; cases e
        · rw [upd_ne _ _ h0t]; exact h.core.alive_src e
        · exact h.gs w m' g (upd_dead e')
      | _ => rw [ho] at hy; simp at hy
  obtain ⟨k', hkm, hnew, hng, hsrc⟩ := key
  have hgone := Core.gone h.core.uniq (P := .var (t, y)) (e := .nul) rfl
  have hG : ∀ v, v ≠ (c, y) → upd (upd G (t, y) .dead) (c, y) k' v = upd G (t, y) .dead v := fun v hv => upd_ne _ _ hv
  -- any borrow in the new forest was there before, or is the new task's look at a global
  have hold : ∀ {v m u}, upd (upd G (t, y) .dead) (c, y) k' v = .bor m u →
      (v = (c, y) ∧ u.1 = 0 ∧ m = .shr) ∨ (v ≠ (c, y) ∧ G v = .bor m u) := by
    intro v m u e
    by_cases hv : v = (c, y)
    · subst hv; simp at e; exact .inl ⟨rfl, hsrc _ _ e⟩
    · rw [hG v hv] at e; exact .inr ⟨hv, upd_dead e⟩
  have hmem : ∀ P, (∀ v, P ≠ .var v) →
      upd (upd μ (.var (t, y)) .nul) (.var (c, y)) (μ (.var (t, y))) P = μ P :=
    fun P hP => (upd_ne _ _ (hP _)).trans (upd_ne _ _ (hP _))
  refine ⟨_, core1.declare hdc hgone hnew, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, h.w, h.wc, ?_, ?_, ?_, ?_, ?_⟩
  · exact h.ma.kill.other (Ne.symm htc)
  · exact (h.mc.other htc).set hx hkm
  · intro v m x e hv
    rcases hold e with ⟨_, h0, _⟩ | ⟨_, e⟩
    · exact absurd h0 ht0
    · obtain ⟨m', y', s, g⟩ := h.ki v m x e hv
      exact ⟨m', y', s, lent_kill hnl g⟩
  · intro v m x e
    rcases hold e with ⟨_, h0, _⟩ | ⟨_, e⟩
    · exact hc0 h0
    · exact h.kc _ _ _ e
  · intro z m u e
    rcases hold e with ⟨_, h0⟩ | ⟨_, e⟩
    · exact .inl h0
    · rcases h.src z m u e with g | ⟨a, s, b, m', y', g⟩
      · exact .inl g
      · exact .inr ⟨a, s, b, m', y', lent_kill hnl g⟩
  · intro v m g e
    rcases hold e with ⟨_, _, h0⟩ | ⟨_, e⟩
    · exact h0
    · exact h.gs _ _ _ e
  · intro g
    rw [hG _ (by intro e; cases e; exact hc0 rfl), upd_ne _ _ h0t]; exact h.zo g
  · exact (h.fr.upd (P := .var (t, y)) (v := .nul) htn trivial).upd (P := .var (c, y)) hcn (h.fr.old _)
  · intro P
    by_cases e1 : P = .var (c, y)
    · subst e1; rw [upd_same]; exact h.ab _
    · rw [upd_ne _ _ e1]
      by_cases e2 : P = .var (t, y)
      · subst e2; simp
      · rw [upd_ne _ _ e2]; exact h.ab _
  · intro v h1 h2
    rw [hG v (by rintro rfl; exact h2 rfl), upd_ne _ _ (by rintro rfl; exact h1 rfl)]; exact h.o v h1 h2
  · intro P hP; rw [hmem P hP]; exact h.nv P hP
  · refine (h.sg.upd (.inl hng) (.inl rfl)).upd (.inl ?_) (.inl hng)
    rw [core1.vdead _ hdc]; rfl
  · intro x m u e
    rcases hold e with ⟨e', _⟩ | ⟨_, e⟩
    · exact absurd e'.symm hct
    · exact h.back _ _ _ e
  · intro x m y' s e; exact lent_kill hnl (h.le x m y' s e)

theorem Cap.moves (ht0 : t ≠ 0) (hc0 : c ≠ 0) (htc : t ≠ c) (htn : t < n) (hcn : c < n) {R : Rules} (hR : R.OK) :
    ∀ (ys : List Var) {Γ Δ : Ctx} {μ G p}, Cap t c d n μ₀ G₀ Γ₀ Γ Δ μ G → chkMove R ys (Γ, Δ) = some p →
      ∃ G', Cap t c d n μ₀ G₀ Γ₀ p.1 p.2 (capMove t c ys μ) G'
  | [], _, _, _, G, p, h, e => by cases e; exact ⟨G, h⟩
  | y :: ys, Γ, Δ, μ, G, p, h, e => by
    obtain ⟨e1, e2⟩ := req_some e
    obtain ⟨Δ', e2, e3⟩ := Option.bind_eq_some_iff.1 e2
    simp only [hR.2.2.1, Bool.false_and, Bool.or_false] at e1
    obtain ⟨G', h'⟩ := h.move1 ht0 hc0 htc htn hcn e1 e2
    exact Cap.moves ht0 hc0 htc htn hcn hR ys h' e3

theorem Cap.lend1 (ht0 : t ≠ 0) (hc0 : c ≠ 0) (htc : t ≠ c) (hcn : c < n) {s} (hs : d = some s)
    {Γ Δ Δ' : Ctx} {μ G b m y}
    (h : Cap t c d n μ₀ G₀ Γ₀ Γ Δ μ G) (hb : look Γ b = .bor m y) (hk : kidsOK Γ .mut b = true)
    (hd : decl Δ b (.ext m) = some Δ') :
    ∃ G', Cap t c d n μ₀ G₀ Γ₀ (setv Γ b (.lent m y s)) Δ' (upd μ (.var (c, b)) (μ (.var (t, b)))) G' := by
  obtain ⟨hx, hx', rfl⟩ := decl_some hd
  have hct : ∀ {a b : Nat}, ((c, a) : VId) ≠ (t, b) := fun e => htc (by cases e; rfl)
  have hbl : b < Γ.v.length := by
    refine Nat.lt_of_not_le fun hl => ?_
    simp [look, List.getD_eq_getElem?_getD, List.getElem?_eq_none hl] at hb
  have hm := h.ma b; rw [hb] at hm
  replace hm : G (t, b) = .bor m (t, y) := hm
  have hnk : ∀ w m', G w ≠ .bor m' (t, b) :=
    kids_gone fun v m' e => kids_none h.ma h.ki (by simp [hb]) hk e
  obtain ⟨Q, hq, hi, hn⟩ := h.core.vbor _ _ _ hm
  have hdc : G (c, b) = .dead := h.mc.dead hx'
  have hnew : Core.NewOK μ G (μ (.var (t, b))) (.bor m (t, b)) :=
    ⟨Q, hq, by rw [tgt_ref hq]; exact .refl, hn, by simp [hm], by rintro rfl; simp [hm, K.mode],
      fun w m' e => absurd e (hnk w m')⟩
  have hG : ∀ v, v ≠ (c, b) → upd G (c, b) (.bor m (t, b)) v = G v := fun v hv => upd_ne _ _ hv
  have hold : ∀ {v m' u}, upd G (c, b) (.bor m (t, b)) v = .bor m' u →
      (v = (c, b) ∧ m' = m ∧ u = (t, b)) ∨ (v ≠ (c, b) ∧ G v = .bor m' u) := by
    intro v m' u e
    by_cases hv : v = (c, b)
    · subst hv; simp at e; exact .inl ⟨rfl, e.1.symm, e.2.symm⟩
    · rw [hG v hv] at e; exact .inr ⟨hv, e⟩
  have keep : ∀ {x m' y' s'}, look Γ x = .lent m' y' s' → look (setv Γ b (.lent m y s)) x = .lent m' y' s' := by
    intro x m' y' s' e
    rw [look_set hbl, if_neg (by rintro rfl; rw [hb] at e; cases e)]; exact e
  have hngv : (μ (.var (t, b))).isGrd = false := by rw [hq]; rfl
  refine ⟨_, h.core.declare hdc (fun _ _ => by rw [hq]; rfl) hnew, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, h.w, h.wc, ?_, ?_, ?_, ?_, ?_⟩
  · intro x
    rw [hG _ (Ne.symm hct), look_set hbl]
    split
    · next e => subst e; exact hm
    · exact h.ma x
  · exact h.mc.set hx ⟨_, rfl, htc⟩
  · intro v m' x e hv
    rcases hold e with ⟨_, _, e⟩ | ⟨_, e⟩
    · cases e; exact ⟨m, y, s, by rw [look_set hbl]; simp⟩
    · obtain ⟨m', y', s', g⟩ := h.ki v m' x e hv
      exact ⟨m', y', s', keep g⟩
  · intro v m' x e
    rcases hold e with ⟨_, _, e⟩ | ⟨_, e⟩
    · exact hct e
    · exact h.kc _ _ _ e
  · intro z m' u e
    rcases hold e with ⟨_, _, rfl⟩ | ⟨_, e⟩
    · exact .inr ⟨rfl, s, hs, m, y, by rw [look_set hbl]; simp⟩
    · rcases h.src z m' u e with g | ⟨a, s', b', m', y', g⟩
      · exact .inl g
      · exact .inr ⟨a, s', b', m', y', keep g⟩
  · intro v m' g e
    rcases hold e with ⟨_, _, e⟩ | ⟨_, e⟩
    · cases e; exact absurd rfl ht0
    · exact h.gs _ _ _ e
  · intro g
    rw [hG _ (by intro e; cases e; exact hc0 rfl)]; exact h.zo g
  · exact h.fr.upd (P := .var (c, b)) hcn (h.fr.old _)
  · intro P
    by_cases e1 : P = .var (c, b)
    · subst e1; rw [upd_same]; exact h.ab _
    · rw [upd_ne _ _ e1]; exact h.ab _
  · intro v h1 h2; rw [hG v (by rintro rfl; exact h2 rfl)]; exact h.o v h1 h2
  · intro P hP; rw [upd_ne _ _ (hP _)]; exact h.nv P hP
  · exact h.sg.upd (.inl (by rw [h.core.vdead _ hdc]; rfl)) (.inl hngv)
  · intro x m' u e; rw [hG _ (Ne.symm hct)] at e; exact h.back _ _ _ e
  · intro x m' y' s' e; exact keep (h.le _ _ _ _ e)

theorem Cap.lends (ht0 : t ≠ 0) (hc0 : c ≠ 0) (htc : t ≠ c) (hcn : c < n) {s} (hs : d = some s) :
    ∀ (hs' : List Var) {Γ Δ : Ctx} {μ G p}, Cap t c d n μ₀ G₀ Γ₀ Γ Δ μ G → chkLend s hs' (Γ, Δ) = some p →
      ∃ G', Cap t c d n μ₀ G₀ Γ₀ p.1 p.2 (capLend t c hs' μ) G'
  | [], _, _, _, G, p, h, e => by cases e; exact ⟨G, h⟩
  | b :: bs, Γ, Δ, μ, G, p, h, e => by
    unfold chkLend at e
    split at e
    · next m y hb =>
      obtain ⟨e1, e2⟩ := req_some e
      obtain ⟨Δ', e2, e3⟩ := Option.bind_eq_some_iff.1 e2
      obtain ⟨G', h'⟩ := h.lend1 ht0 hc0 htc hcn hs hb e1 e2
      exact Cap.lends ht0 hc0 htc hcn hs bs h' e3
    · cases e

end spawn

theorem step_spawn {R : Rules} (hR : R.OK) {σ G Γ t d f ys hs r body k} (h : InvG R σ G Γ) (ht : σ.st t = .run)
    (hc : σ.code t = .spawn d f ys hs r body :: k) :
    Inv R { σ with
        mem := upd (capLend t σ.nxt hs (capMove t σ.nxt ys σ.mem)) (.var (t, f)) (.fut σ.nxt)
        nxt := σ.nxt + 1
        st := upd σ.st σ.nxt .run
        code := upd (upd σ.code σ.nxt [body]) t k
        ret := upd σ.ret σ.nxt r
        par := upd σ.par σ.nxt (d.map fun _ => t)
        tag := upd σ.tag σ.nxt (d.getD 0)
        grp := upd σ.grp σ.nxt (d.elim σ.nxt fun _ => σ.grp t) } := by
  obtain ⟨Γ₁, c1, ck⟩ := h.split ht hc
  obtain ⟨c0, c1⟩ := req_some c1
  simp only [Bool.and_eq_true, decide_eq_true_eq] at c0
  obtain ⟨p, m1, c1⟩ := Option.bind_eq_some_iff.1 c1
  obtain ⟨q, l1, c1⟩ := Option.bind_eq_some_iff.1 c1
  obtain ⟨E, b1, c1⟩ := Option.bind_eq_some_iff.1 c1
  obtain ⟨fin, c1⟩ := req_some c1
  obtain ⟨fl, fd, rfl⟩ := decl_some c1
  obtain ⟨ma, w1, w2, _⟩ := h.run t ht
  have ht0 := h.nz ht
  have htn := h.born t (by simp [ht])
  have hn0 : σ.nxt ≠ 0 := by omega
  have htc : t ≠ σ.nxt := by omega
  have hf := h.fresh
  have cdead : ∀ x, G (σ.nxt, x) = .dead := by
    intro x
    refine Classical.byContradiction fun hd => ?_
    have := h.act _ hd
    exact Nat.lt_irrefl _ (h.born σ.nxt (by intro e; rw [show σ.st (σ.nxt, x).1 = _ from e] at this; exact this))
  have lr : ∀ N x, look ⟨List.replicate N .dead, false⟩ x = .dead := by
    intro N x; simp only [look, List.getD_eq_getElem?_getD, List.getElem?_replicate]; split <;> rfl
  have cap0 : Cap t σ.nxt d (σ.nxt + 1) σ.mem G (Γ t) (Γ t) ⟨List.replicate (Γ t).v.length .dead, false⟩ σ.mem G := by
    refine ⟨h.core, ma, fun x => ?_, h.kidsIn ht, fun v m x e => ?_, fun z m u e => ?_, fun v m g e => h.gshr e, h.globs,
      hf.mono (Nat.le_succ _), fun P e => ?_, rfl, rfl, fun _ _ _ => rfl, fun _ _ => rfl, SameG.refl, fun _ _ _ e => e,
      fun _ _ _ _ e => e⟩
    · rw [lr]; exact cdead x
    · exact h.core.alive_src e (cdead x)
    · rw [cdead] at e; cases e
    · have := hf.old P; rw [e] at this; exact absurd this (Nat.lt_irrefl _)
  obtain ⟨G1, cap1⟩ := cap0.moves ht0 hn0 htc (Nat.lt_succ_of_lt htn) (Nat.lt_succ_self _) hR ys m1
  have cap2 : ∃ G2, Cap t σ.nxt d (σ.nxt + 1) σ.mem G (Γ t) q.1 q.2 (capLend t σ.nxt hs (capMove t σ.nxt ys σ.mem)) G2 := by
    cases d with
    | none => cases c0.1.1 rfl; cases l1; exact ⟨G1, cap1⟩
    | some s => exact cap1.lends ht0 hn0 htc (Nat.lt_succ_self _) rfl hs l1
  obtain ⟨G2, h2⟩ := cap2
  generalize capLend t σ.nxt hs (capMove t σ.nxt ys σ.mem) = μ at h2
  have hct : ∀ {a b : Nat}, ((σ.nxt, a) : VId) ≠ (t, b) := fun e => htc (by cases e; rfl)
  have hG : ∀ v, v ≠ (t, f) → upd G2 (t, f) .own v = G2 v := fun v hv => upd_ne _ _ hv
  have hold : ∀ {v m u}, upd G2 (t, f) .own v = .bor m u → G2 v = .bor m u := by
    intro v m u e
    by_cases hv : v = (t, f)
    · subst hv; simp at e
    · rwa [hG v hv] at e
  have hnv : ∀ P, (∀ v, P ≠ .var v) → upd μ (.var (t, f)) (.fut σ.nxt) P = σ.mem P :=
    fun P hP => (upd_ne _ _ (hP _)).trans (h2.nv P hP)
  have fdead := h2.ma.dead fd
  have keep : ∀ {x m y s}, look q.1 x = .lent m y s → look (setv q.1 f .own) x = .lent m y s := by
    intro x m y s e
    rw [look_set fl, if_neg (by rintro rfl; rw [fd] at e; cases e)]; exact e
  have hsto : ∀ {a}, a ≠ σ.nxt → upd σ.st σ.nxt .run a = σ.st a := fun ha => upd_ne _ _ ha
  have old : ∀ {a}, (σ.st a).active → a ≠ σ.nxt := fun {a} ha e =>
    Nat.lt_irrefl _ (e ▸ h.born a (by intro e'; rw [e'] at ha; exact ha))
  refine ⟨upd G2 (t, f) .own, upd (upd Γ σ.nxt q.2) t (setv q.1 f .own),
    h2.core.declare fdead (fun A e => absurd e (h2.ab A)) ⟨by simp, rfl⟩,
    h.hold.same (h2.sg.upd (.inl (by rw [h2.core.vdead _ fdead]; rfl)) (.inl rfl)),
    h2.fr.upd (P := .var (t, f)) (Nat.lt_succ_of_lt htn) (Nat.lt_succ_self _), ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro a ha
    by_cases h1 : a = t
    · subst h1
      simp only [upd_same, hnv _ (show ∀ v, Pos.wire a ≠ .var v by simp), upd_ne _ _ htc]
      exact ⟨h2.ma.set fl rfl, fun e => w1 (h2.w ▸ e), fun e => w2 (h2.w ▸ e), ck⟩
    · by_cases h3 : a = σ.nxt
      · subst h3
        simp only [upd_same, hnv _ (show ∀ v, Pos.wire σ.nxt ≠ .var v by simp), upd_ne _ _ h1]
        refine ⟨h2.mc.other htc, by simp [h2.wc], fun _ => hf.new _ (Nat.le_refl _), E, ?_, fin⟩
        show (check R body q.2).bind _ = _
        rw [b1]; rfl
      · simp only [upd_ne _ _ h1, upd_ne _ _ h3, hnv _ (show ∀ v, Pos.wire a ≠ .var v by simp)] at ha ⊢
        obtain ⟨x1, x2⟩ := h.run a ha
        exact ⟨fun x => by rw [hG _ (by intro e; cases e; exact h1 rfl), h2.o _ h1 h3]; exact x1 x, x2⟩
  · intro v hv
    show (upd σ.st σ.nxt .run v.1).active
    by_cases h3 : v.1 = σ.nxt
    · rw [h3, upd_same]; trivial
    · rw [hsto h3]
      by_cases h1 : v.1 = t
      · rw [h1, ht]; trivial
      · rw [hG _ (by rintro rfl; exact h1 rfl), h2.o _ h1 h3] at hv; exact h.act v hv
  · intro v m u e hv
    have e₂ := hold e
    by_cases h3 : v.1 = σ.nxt
    · obtain ⟨a, x⟩ := v; cases h3
      rcases h2.src x m u e₂ with g | ⟨g, s, rfl, m', y', g'⟩
      · exact .inl g
      · refine .inr ⟨g ▸ ht0, by simp [g], fun _ => ⟨m', y', ?_⟩⟩
        simp only [g, upd_same]; exact keep g'
    · have e' : G v = .bor m u := by
        by_cases h1 : v.1 = t
        · obtain ⟨a, x⟩ := v; cases h1; exact h2.back _ _ _ e₂
        · rw [h2.o _ h1 h3] at e₂; exact e₂
      rcases h.cross v m u e' hv with g | ⟨z, g1, g2⟩
      · exact .inl g
      · have hu := old (h.act u (h.core.alive_src e'))
        simp only [upd_ne _ _ h3]
        refine .inr ⟨z, g1, fun hr => ?_⟩
        rw [hsto hu] at hr
        obtain ⟨m', y', g⟩ := g2 hr
        by_cases h1 : u.1 = t
        · rw [h1] at g ⊢; simp only [upd_same]; exact ⟨m', y', keep (h2.le _ _ _ _ g)⟩
        · simp only [upd_ne _ _ h1, upd_ne _ _ hu]; exact ⟨m', y', g⟩
  · intro v m u e
    have e₂ := hold e
    by_cases h3 : v.1 = σ.nxt
    · obtain ⟨a, x⟩ := v; cases h3
      rcases h2.src x m u e₂ with g | ⟨g, s, rfl, _⟩
      · exact .inl g.1
      · right; simp only [upd_same, g, upd_ne _ _ htc]; rfl
    · have e' : G v = .bor m u := by
        by_cases h1 : v.1 = t
        · obtain ⟨a, x⟩ := v; cases h1; exact h2.back _ _ _ e₂
        · rw [h2.o _ h1 h3] at e₂; exact e₂
      simp only [upd_ne _ _ h3, upd_ne _ _ (old (h.act u (h.core.alive_src e')))]
      exact h.fam v m u e'
  · intro a ha
    replace ha : (upd σ.st σ.nxt .run a).active := ha
    simp only [hnv _ (show ∀ v, Pos.res a ≠ .var v by simp)]
    by_cases h3 : a = σ.nxt
    · subst h3; exact hf.new _ (Nat.le_refl _)
    · rw [hsto h3] at ha; exact h.resn a ha
  · intro a j h1 h3; simp only [hnv _ (show ∀ v, Pos.slot a j ≠ .var v by simp)]; exact h.chan a j h1 h3
  · intro a ha
    show a < σ.nxt + 1
    replace ha : upd σ.st σ.nxt .run a ≠ .none := ha
    by_cases h3 : a = σ.nxt
    · omega
    · rw [hsto h3] at ha; exact Nat.lt_succ_of_lt (h.born a ha)
  · intro g; rw [hG _ (by intro e; cases e; exact ht0 rfl)]; exact h2.zo g
  · left; show upd σ.st σ.nxt .run 0 = _; rw [hsto (Ne.symm hn0)]; exact h.proc_run ht

/-! ### ending a task -/

/-- a frame is popped, once nothing else borrows from it -/
theorem InvG.pop {R σ G Γ} (h : InvG R σ G Γ) {t} (ha : (σ.st t).active)
    (hk : ∀ v m u, G v = .bor m u → u.1 = t → v.1 = t) (hp : t = 0 → ∀ a, a ≠ 0 → ¬ (σ.st a).active) :
    ∃ G', InvG R { σ with mem := clear t σ.mem, holds := unlock (fun v => decide (v.1 = t)) σ.holds,
                          st := upd σ.st t .done } G' Γ := by
  let G' : VId → K := fun v => if v.1 = t then .dead else G v
  have g1 : ∀ v, v.1 = t → G' v = .dead := fun v hv => if_pos hv
  have g2 : ∀ v, v.1 ≠ t → G' v = G v := fun v hv => if_neg hv
  have m1 : ∀ v : VId, v.1 = t → clear t σ.mem (.var v) = .nul := fun v hv => if_pos hv
  have m2 : ∀ v : VId, v.1 ≠ t → clear t σ.mem (.var v) = σ.mem (.var v) := fun v hv => if_neg hv
  have live : ∀ {v}, G' v ≠ .dead → v.1 ≠ t ∧ G v = G' v := fun {v} hv =>
    ⟨fun e => hv (g1 v e), (g2 v fun e => hv (g1 v e)).symm⟩
  have core' : Core (clear t σ.mem) G' := by
    refine (h.unwire t).kill (·.1 = t) (fun v m u e hu => hk v m u e hu) g1 g2 m1 fun P hP => ?_
    cases P with
    | var v => rw [m2 v (hP v rfl), upd_ne _ _ (by simp)]
    | wire a =>
      by_cases e : a = t
      · subst e; simp [clear]
      · rw [upd_ne _ _ (by simpa using e)]; exact if_neg e
    | _ => rw [upd_ne _ _ (by simp)]; rfl
  refine ⟨G', core', h.hold.unlock (fun v => decide (v.1 = t)) (fun v hv => m1 v (by simpa using hv)) (fun v hv => m2 v (by simpa using hv)),
    ⟨fun P hP => ?_, fun P => ?_⟩, ?_, ?_, ?_, ?_, ?_, h.chan, ?_, ?_, ?_⟩
  · have := h.fresh.new P hP
    cases P <;> simp only [clear] <;> (try split) <;> first | exact this | rfl
  · have := h.fresh.old P
    cases P <;> simp only [clear] <;> (try split) <;> first | exact this | trivial
  · intro a ha
    have hat : a ≠ t := by rintro rfl; simp at ha
    simp only [upd_ne _ _ hat] at ha
    obtain ⟨x1, x2⟩ := h.run a ha
    have : clear t σ.mem (.wire a) = σ.mem (.wire a) := if_neg hat
    simp only [this]
    exact ⟨fun x => by rw [g2 _ hat]; exact x1 x, x2⟩
  · intro v hv
    obtain ⟨hv, e⟩ := live hv
    show (upd σ.st t .done v.1).active
    rw [upd_ne _ _ hv]; exact h.act v (by rw [e]; assumption)
  · intro v m u e hv
    obtain ⟨hvt, e'⟩ := live (v := v) (by simp [e])
    have e := e'.trans e
    have hu : u.1 ≠ t := fun hu => hvt (hk v m u e hu)
    simp only [upd_ne _ _ hu]; exact h.cross v m u e hv
  · intro v m u e
    obtain ⟨hvt, e'⟩ := live (v := v) (by simp [e])
    exact h.fam v m u (e'.trans e)
  · intro a ha
    have hat : a ≠ t := by rintro rfl; simp [TSt.active] at ha
    simp only [upd_ne _ _ hat] at ha; exact h.resn a ha
  · intro a ha'
    by_cases e : a = t
    · subst e; exact h.born a (by intro e'; rw [e'] at ha; exact ha)
    · simp only [upd_ne _ _ e] at ha'; exact h.born a ha'
  · intro g
    by_cases e : 0 = t
    · exact .inl (g1 _ e)
    · rw [g2 _ e]; exact h.globs g
  · by_cases e : t = 0
    · subst e; right
      refine ⟨by simp, fun a => ?_⟩
      by_cases ea : a = 0
      · subst ea; simp [TSt.active]
      · simp only [upd_ne _ _ ea]; exact hp rfl a ea
    · rcases h.proc with g | ⟨g, g'⟩
      · left; simpa only [upd_ne _ _ (Ne.symm e)] using g
      · exact absurd ha (g' t)

/-- the result of a finished task goes into its future -/
theorem InvG.settle {R σ G Γ} (h : InvG R σ G Γ) {t v} (hd : ¬ (σ.st t).active) (hr0 : σ.mem (.res t) = .nul)
    (hv : ∀ A, σ.mem A = v → v.lin = false) (hr : v.isRef = false) (hn : v ≠ .nul) (hl : v.lt σ.nxt) (htn : t < σ.nxt) :
    InvG R { σ with mem := upd σ.mem (.res t) v } G Γ := by
  have hP : ∀ P, P ≠ .res t → upd σ.mem (.res t) v P = σ.mem P := fun P hP => upd_ne _ _ hP
  refine ⟨h.core.fill (fun z => .inl (by simp)) (by rw [hr0]; rfl) hv hr hn,
    h.hold.same (SameG.refl.upd (.inr (by simp)) (.inr (by simp))), h.fresh.upd (P := .res t) htn hl,
    fun a ha => ?_, h.act, h.cross, h.fam, fun a ha => ?_, fun a j h1 h2 => ?_, h.born, h.globs, h.proc⟩
  · have := h.run a ha
    simp only [hP (.wire a) (by simp)]; exact this
  · simp only []
    rw [hP _ (by simp; rintro rfl; exact hd ha)]; exact h.resn a ha
  · simp only []
    rw [hP _ (by simp)]; exact h.chan a j h1 h2

theorem step_finish {R : Rules} {σ G Γ t} (h : InvG R σ G Γ) (ht : σ.st t = .run) (hc : σ.code t = []) :
    Inv R { σ with mem := upd (clear t σ.mem) (.res t) (σ.mem (.var (t, σ.ret t))),
                   holds := unlock (fun v => decide (v.1 = t)) σ.holds, st := upd σ.st t .done } := by
  obtain ⟨ma, w1, w2, E, e1, e2⟩ := h.run t ht
  rw [hc] at e1; cases e1
  simp only [final, Bool.and_eq_true, decide_eq_true_eq] at e2
  have ho := ma (σ.ret t); rw [e2.1.1] at ho
  obtain ⟨vn, vr⟩ := h.core.vown _ ho
  have hl : ∀ x m y s, look (Γ t) x ≠ .lent m y s := by
    intro x m y s e
    by_cases hx : x < (Γ t).v.length
    · have := of_decide_eq_true (List.all_eq_true.1 e2.1.2 x (List.mem_range.2 hx))
      rcases this with rfl | g
      · rw [e2.1.1] at e; cases e
      · rw [g] at e; cases e
    · simp [look, List.getD_eq_getElem?_getD, List.getElem?_eq_none (Nat.le_of_not_lt hx)] at e
  have ha : (σ.st t).active := by rw [ht]; trivial
  obtain ⟨G', h'⟩ := h.pop ha (fun v m u e hu => Classical.byContradiction fun hv => by
    obtain ⟨a, x⟩ := u; cases hu
    obtain ⟨m', y, s, g⟩ := h.kidsIn ht v m x e hv
    exact hl _ _ _ _ g) (fun e => absurd e (h.nz ht))
  refine ⟨G', Γ, h'.settle (v := σ.mem (.var (t, σ.ret t))) (by simp [TSt.active]) (h.resn t ha) ?_ vr vn (h.fresh.old _)
    (h.born t (by simp [ht]))⟩
  intro A e
  cases hlin : (σ.mem (.var (t, σ.ret t))).lin with
  | false => rfl
  | true =>
    have back : clear t σ.mem A ≠ .nul → clear t σ.mem A = σ.mem A := by
      cases A <;> simp only [clear] <;> (try split) <;> simp
    have e' := back (by rw [show clear t σ.mem A = _ from e]; exact vn)
    have := h.core.uniq _ _ hlin ((show clear t σ.mem A = _ from e).symm.trans e')
    subst this
    exact absurd ((show clear t σ.mem (.var (t, σ.ret t)) = _ from e).symm.trans (if_pos rfl)) vn

/-! ### every step -/

theorem act_ok {R : Rules} (hR : R.OK) {σ σ' : State} {w t} (hi : Inv R σ) (ht : σ.st t = .run) (ha : Act R w t σ σ') :
    Inv R σ' := by
  obtain ⟨G, Γ, h⟩ := hi
  cases ha with
  | skip hc => obtain ⟨_, c1, ck⟩ := h.split ht hc; cases c1; exact h.code' ht ck
  | seq hc =>
    obtain ⟨Γ₁, c1, E, ck, f⟩ := h.split ht hc
    obtain ⟨Γ₂, c1, c2⟩ := Option.bind_eq_some_iff.1 c1
    exact h.code' ht ⟨E, by simp [checkL, c1, c2, ck], f⟩
  | iteL hc =>
    obtain ⟨Γ₁, c1, E, ck, f⟩ := h.split ht hc
    obtain ⟨A, a1, c1⟩ := Option.bind_eq_some_iff.1 c1
    obtain ⟨B, b1, c1⟩ := Option.bind_eq_some_iff.1 c1
    obtain ⟨e, c1⟩ := req_some c1; cases c1
    exact h.code' ht ⟨E, by simp [checkL, a1, ck], f⟩
  | iteR hc =>
    obtain ⟨Γ₁, c1, E, ck, f⟩ := h.split ht hc
    obtain ⟨A, a1, c1⟩ := Option.bind_eq_some_iff.1 c1
    obtain ⟨B, b1, c1⟩ := Option.bind_eq_some_iff.1 c1
    obtain ⟨e, c1⟩ := req_some c1; cases c1; cases of_decide_eq_true e
    exact h.code' ht ⟨E, by simp [checkL, b1, ck], f⟩
  | loopOut hc =>
    obtain ⟨Γ₁, c1, ck⟩ := h.split ht hc
    obtain ⟨B, b1, c1⟩ := Option.bind_eq_some_iff.1 c1
    obtain ⟨e, c1⟩ := req_some c1; cases c1
    exact h.code' ht ck
  | @loopIn b k hc =>
    obtain ⟨Γ₁, c1, E, ck, f⟩ := h.split ht hc
    obtain ⟨B, b1, c2⟩ := Option.bind_eq_some_iff.1 c1
    obtain ⟨e, c2⟩ := req_some c2; cases c2; cases of_decide_eq_true e
    refine h.code' ht ⟨E, ?_, f⟩
    show (check R b (Γ t)).bind (fun Γ' => (check R (.loop b) Γ').bind (checkL R k)) = _
    rw [b1]; show (check R (.loop b) (Γ t)).bind _ = _
    rw [c1]; exact ck
  | acc hc hp =>
    obtain ⟨_, c1, ck⟩ := h.split ht hc
    obtain ⟨_, c1⟩ := req_some c1; cases c1; exact h.code' ht ck
  | new hc => exact step_new h ht hc
  | copy hc hp hl hr => exact step_copy h ht hc hp hl hr
  | borrow hc hp => exact step_borrow h ht hc hp
  | drop hc => exact step_drop h ht hc
  | load hc => exact step_load hR h ht hc
  | land hc => exact step_land h ht hc
  | store hc hp => exact step_store h ht hc hp
  | pluck hc hp => exact step_pluck h ht hc hp
  | mutex hc => exact step_mutex h ht hc
  | chan hc => exact step_chan h ht hc
  | @lockFree m x y k Q b hc hp hb hf =>
    have := step_lock (w := w) h ht hc hp hb fun v m' e => by
      obtain ⟨w', g⟩ := h.hold.h1 _ _ _ e; rw [hf] at g; cases g
    rwa [hf] at this
  | lockAgain hc hp hb hm hr =>
    refine step_lock h ht hc hp hb fun v m' e => ?_
    obtain ⟨w', g⟩ := h.hold.h1 _ _ _ e
    rcases hR.1 with hr' | ⟨hr', hw⟩ <;> rcases hr with g' | ⟨g', rfl, g''⟩ <;> rw [hr'] at g' <;> cases g'
    have a := hm _ g; have b := g'' _ g
    simp only [mine, hw, Bool.false_eq_true, if_false] at a
    rw [e] at b; cases b
    exact ⟨a, by simp [hr'], rfl, rfl⟩
  | park hc hp hq => exact step_park h ht hc hp hq
  | parkLost hc => exact step_parkLost h ht hc
  | pull hc hp hq hl => exact step_pull h ht hc hp hq hl
  | join _ hc hf hn => exact step_join hR h ht hc hf hn
  | joinAgain ha => rw [hR.2.1] at ha; cases ha
  | spawn hc => exact step_spawn hR h ht hc
  | wait hc hw => exact step_wait h ht hc hw
  | leak hc h0 => exact step_leak h ht hc h0
  | glob hc hi hn => exact step_glob hR h ht hc hi hn
  | finish hc => exact step_finish h ht hc

theorem step_ok {R : Rules} (hR : R.OK) {σ σ' : State} (hi : Inv R σ) (hs : Step R σ σ') : Inv R σ' := by
  cases hs with
  | act _ ht ha => exact act_ok hR hi ht ha
  | sched _ =>
    obtain ⟨G, Γ, h⟩ := hi
    exact ⟨G, Γ, h.core, h.hold, h.fresh, h.run, h.act, h.cross, h.fam, h.resn, h.chan, h.born, h.globs, h.proc⟩
  | @fail t ht =>
    obtain ⟨G, Γ, h⟩ := hi
    have hs : ∀ {a}, a ≠ t → upd σ.st t .unwind a = σ.st a := fun ha => upd_ne _ _ ha
    have hact : ∀ a, (upd σ.st t .unwind a).active ↔ (σ.st a).active := by
      intro a; by_cases e : a = t
      · subst e; simp [ht, TSt.active]
      · rw [hs e]
    have hrun : ∀ a, upd σ.st t .unwind a = .run → σ.st a = .run := by
      intro a ha; by_cases e : a = t
      · subst e; simp at ha
      · rwa [hs e] at ha
    refine ⟨G, Γ, h.core, h.hold, h.fresh, fun a ha => h.run a (hrun a ha), fun v hv => (hact _).2 (h.act v hv),
      fun v m u e hv => ?_, h.fam, fun a ha => h.resn a ((hact _).1 ha), h.chan, fun a ha => ?_, h.globs, ?_⟩
    · exact (h.cross v m u e hv).imp id fun ⟨z, a, b⟩ => ⟨z, a, fun hr => b (hrun _ hr)⟩
    · by_cases e : a = t
      · subst e; exact h.born a (by simp [ht])
      · exact h.born a (by simpa only [hs e] using ha)
    · left; simp only [hs (Ne.symm (h.nz ht))]; exact h.proc_run ht
  | @reap t ht hc =>
    obtain ⟨G, Γ, h⟩ := hi
    have ht0 : t ≠ 0 := by rintro rfl; rcases h.proc with e | ⟨e, _⟩ <;> rw [e] at ht <;> cases ht
    obtain ⟨G', h'⟩ := h.pop (t := t) (by rw [ht]; trivial) (fun v m u e hu => Classical.byContradiction fun hv => by
      rcases h.cross v m u e (fun e' => hv (e'.trans hu)) with ⟨g, _⟩ | ⟨_, g, _⟩
      · exact ht0 (hu.symm.trans g)
      · exact hc _ (hu ▸ g) (h.act v (by simp [e]))) (fun e => absurd e ht0)
    exact ⟨G', Γ, h'⟩
  | exit h0 hc =>
    obtain ⟨G, Γ, h⟩ := hi
    obtain ⟨G', h'⟩ := h.pop (t := 0) (by rw [h0]; trivial) (fun v m u e _ => Classical.byContradiction fun hv =>
      hc _ hv (h.act v (by simp [e]))) (fun _ => hc)
    exact ⟨G', Γ, h'⟩

theorem start_ok {R : Rules} {n p r} (ha' : accepts R n p r = true) :
    Inv R (start p r) := by
  unfold accepts at ha'
  split at ha'
  · next E hE =>
    have run1 : ∀ a, (start p r).st a = .run → a = 1 := by
      intro a h; simp only [start] at h; split at h
      · cases h
      · split at h
        · assumption
        · cases h
    have lr : ∀ N x, look ⟨List.replicate N .dead, false⟩ x = .dead := by
      intro N x; simp only [look, List.getD_eq_getElem?_getD, List.getElem?_replicate]; split <;> rfl
    have mv : ∀ v, (start p r).mem (.var v) = .nul := fun _ => rfl
    have nl : ∀ P, ((start p r).mem P).lin = false ∧ ((start p r).mem P).isRef = false := by
      intro P; cases P <;> exact ⟨rfl, rfl⟩
    have core : Core (start p r).mem (fun _ => .dead) := by
      constructor
      · intro P Q h; rw [(nl P).1] at h; cases h
      · exact fun P _ => (nl P).2
      · exact fun _ _ => rfl
      all_goals simp [mv]
    have hold : HoldOK R (start p r).mem (start p r).holds := by
      constructor
      · simp [mv]
      · intro _ _ _ h; cases h
      · simp [mv]
    have fresh : Fresh (start p r).mem 2 :=
      ⟨fun P _ => by cases P <;> rfl, fun P => by cases P <;> trivial⟩
    refine ⟨fun _ => .dead, fun _ => ⟨List.replicate n .dead, false⟩, core, hold, fresh, fun a ha => ?_,
      fun _ h => absurd rfl h, fun _ _ _ h => (by cases h), fun _ _ _ h => (by cases h), fun _ _ => rfl,
      fun _ _ _ h => absurd h (Nat.not_lt_zero _), fun a ha => ?_, fun _ => .inl rfl, .inl rfl⟩
    · cases run1 a ha
      refine ⟨fun x => ?_, by simp, fun _ => rfl, E, ?_, ha'⟩
      · show KM 1 (look _ x) _; rw [lr]; rfl
      · show (check R p _).bind _ = _; rw [hE]; rfl
    · simp only [start] at ha ⊢
      split at ha
      · omega
      · split at ha
        · omega
        · exact absurd rfl ha
  · cases ha'

theorem reach_ok {R : Rules} (hR : R.OK) {n p r σ} (ha : accepts R n p r = true) (h : Reach R (start p r) σ) : Inv R σ := by
  induction h with
  | refl => exact start_ok ha
  | step _ s ih => exact step_ok hR ih s

/-! ## 5. Main theorems

  `Safe R n p r σ`: the compiler accepted `p`, and `σ` is a moment in one of its runs: any schedule,
  any choice of branches, places and iterations, any failures at any time. -/

structure Safe (R : Rules) (n : Nat) (p : Stmt) (r : Var) (σ : State) : Prop where
  rules : R.OK
  acc   : accepts R n p r = true
  reach : Reach R (start p r) σ

theorem strict_ok : strict.OK := ⟨.inl rfl, rfl, rfl, rfl, rfl⟩

theorem Safe.inv {R n p r σ} (s : Safe R n p r σ) : Inv R σ := reach_ok s.rules s.acc s.reach

/-! ### families -/

/-- `c` is `a`, or runs in a scope of `a`, or in a scope of such a task ... -/
inductive Under (σ : State) (a : Nat) : Nat → Prop
  | refl : Under σ a a
  | step {p c} : Under σ a p → σ.par c = some p → Under σ a c

structure Fams (σ : State) : Prop where
  pos : 1 < σ.nxt
  det : ∀ t, σ.par t = none → σ.grp t = t
  scp : ∀ t p, σ.par t = some p → σ.grp t = σ.grp p ∧ p < t
  hi  : ∀ t, σ.nxt ≤ t → σ.par t = none

theorem fams_ok {R : Rules} {p r σ} (h : Reach R (start p r) σ) : Fams σ ∧ ∀ t, σ.st t ≠ .none → t < σ.nxt := by
  induction h with
  | refl =>
    refine ⟨⟨by simp [start], fun _ _ => rfl, fun _ _ h => (by cases h), fun _ _ => rfl⟩, fun t ht => ?_⟩
    simp only [start] at ht ⊢
    split at ht
    · omega
    · split at ht
      · omega
      · exact absurd rfl ht
  | @step σ σ' _ s ih =>
    obtain ⟨f, b⟩ := ih
    have same : ∀ {τ : State}, τ.nxt = σ.nxt ∨ τ.nxt = σ.nxt + 1 → τ.par = σ.par → τ.grp = σ.grp →
        (∀ t, τ.st t ≠ .none → σ.st t ≠ .none) → Fams τ ∧ ∀ t, τ.st t ≠ .none → t < τ.nxt := by
      intro τ h1 h2 h3 h4
      refine ⟨⟨by have := f.pos; omega, by rw [h2, h3]; exact f.det, by rw [h2, h3]; exact f.scp,
        by rw [h2]; exact fun t ht => f.hi t (by omega)⟩, fun t ht => by have := b t (h4 t ht); omega⟩
    have put : ∀ {t v}, σ.st t ≠ .none → ∀ a, upd σ.st t v a ≠ .none → σ.st a ≠ .none := by
      intro t v ht a ha
      by_cases e : a = t
      · subst e; exact ht
      · rwa [upd_ne _ _ e] at ha
    cases s with
    | sched _ => exact same (.inl rfl) rfl rfl fun _ h => h
    | fail ht => exact same (.inl rfl) rfl rfl (put (by simp [ht]))
    | reap ht _ => exact same (.inl rfl) rfl rfl (put (by simp [ht]))
    | exit ht _ => exact same (.inl rfl) rfl rfl (put (by simp [ht]))
    | @act w t _ _ ht ha =>
      have tn := b t (by simp [ht])
      cases ha with
      | finish _ => exact same (.inl rfl) rfl rfl (put (by simp [ht]))
      | @spawn d x ys hs r body k _ =>
        refine ⟨⟨Nat.lt_succ_of_lt f.pos, fun a ha => ?_, fun a q ha => ?_, fun a ha => ?_⟩, fun a ha => ?_⟩
        · by_cases e : a = σ.nxt
          · subst e; cases d with
            | none => simp
            | some s => simp at ha
          · simp only [upd_ne _ _ e] at ha ⊢; exact f.det a ha
        · by_cases e : a = σ.nxt
          · subst e; cases d with
            | none => simp at ha
            | some s =>
              simp at ha; subst ha
              simp only [upd_same, upd_ne _ _ (Nat.ne_of_lt tn)]; exact ⟨rfl, tn⟩
          · simp only [upd_ne _ _ e] at ha
            obtain ⟨g1, g2⟩ := f.scp a q ha
            have : a < σ.nxt := Nat.lt_of_not_le fun hl => by rw [f.hi a hl] at ha; cases ha
            simp only [upd_ne _ _ e, upd_ne _ _ (show q ≠ σ.nxt by omega)]; exact ⟨g1, g2⟩
        · have ha : σ.nxt + 1 ≤ a := ha
          simp only [upd_ne _ _ (show a ≠ σ.nxt by omega)]; exact f.hi a (by omega)
        · show a < σ.nxt + 1
          by_cases e : a = σ.nxt
          · omega
          · simp only [upd_ne _ _ e] at ha; exact Nat.lt_succ_of_lt (b a ha)
      | _ => first
        | exact same (.inl rfl) rfl rfl fun _ h => h
        | exact same (.inr rfl) rfl rfl fun _ h => h

/-- A task is in the family of a detached task `a` exactly if it is `a` or runs inside `a`'s scopes. -/
theorem family {R : Rules} {p r σ} (h : Reach R (start p r) σ) {a} (ha : σ.par a = none) (c : Nat) :
    σ.grp c = a ↔ Under σ a c := by
  have f := (fams_ok h).1
  constructor
  · induction c using Nat.strongRecOn with
    | _ c ih =>
      intro e
      cases hp : σ.par c with
      | none => rw [f.det c hp] at e; subst e; exact .refl
      | some q =>
        obtain ⟨g1, g2⟩ := f.scp c q hp
        exact .step (ih q g2 (g1.symm.trans e)) hp
  · intro u
    induction u with
    | refl => exact f.det a ha
    | step _ hp ih => exact (f.scp _ _ hp).1.trans ih

/-! ### claim 1: isolation -/

section inv
variable {R : Rules} {σ : State} {G : VId → K} {Γ : Nat → Ctx}

theorem InvG.anc_fam (h : InvG R σ G Γ) {r v} (a : Anc G r v) : r.1 = 0 ∨ σ.grp v.1 = σ.grp r.1 := by
  induction a with
  | refl => exact .inr rfl
  | @step u v m a e ih =>
    rcases h.fam v m u e with h0 | hg
    · cases a with
      | refl => exact .inl h0
      | step _ e' =>
        obtain ⟨u1, u2⟩ := u; cases h0
        rcases h.globs u2 with g | g <;> rw [g] at e' <;> cases e'
    · exact ih.imp id fun g => hg.trans g

/-- where everything a task can reach is kept: a global, its own hand, or a frame or Mutex of its family -/
theorem InvG.home (h : InvG R σ G Γ) {t Q} (hq : Reaches σ t Q) : InGlobal σ Q ∨ Inside σ.mem (.wire t) Q ∨
    ∃ r, (G r).isRoot ∧ σ.grp r.1 = σ.grp t ∧ Inside σ.mem (tgt σ.mem r) Q := by
  rcases hq with hq | ⟨x, hn, hi⟩ | hq
  · exact .inl hq
  · have hv : G (t, x) ≠ .dead := fun e => hn (h.core.vdead _ e)
    obtain ⟨r, hr, ha, hi'⟩ := h.core.has_root hv
    rcases h.anc_fam ha with h0 | hg
    · obtain ⟨r1, r2⟩ := r; cases h0
      have : G (0, r2) = .own := (h.globs r2).resolve_left fun e => by rw [e] at hr; exact hr
      rw [tgt_own (h.core.vown _ this).2] at hi'
      exact .inl ⟨r2, hi'.trans hi⟩
    · exact .inr (.inr ⟨r, hr, hg.symm, hi'.trans hi⟩)
  · exact .inr (.inl hq)

theorem top_eq {μ : Mem} {A B Q} (u : Uniq μ) (hA : A.top) (hB : B.top) (h1 : Inside μ A Q) (h2 : Inside μ B Q) : A = B :=
  (comparable u h1 h2).elim (fun h => inside_top h hB) (fun h => (inside_top h hA).symm)

theorem InvG.root_kind (h : InvG R σ G Γ) {r} (hr : (G r).isRoot) :
    (G r = .own ∧ tgt σ.mem r = .var r) ∨ ∃ m b, σ.mem (.var r) = .grd m b ∧ tgt σ.mem r = .box b := by
  cases e : G r with
  | own => exact .inl ⟨rfl, tgt_own (h.core.vown r e).2⟩
  | grd m => obtain ⟨b, hb⟩ := h.core.vgrd r m e; exact .inr ⟨m, b, hb, tgt_grd hb⟩
  | _ => rw [e] at hr; exact hr.elim

theorem InvG.apart (h : InvG R σ G Γ) {t₁ t₂ Q} (hg : σ.grp t₁ ≠ σ.grp t₂) (h1 : Reaches σ t₁ Q) (h2 : Reaches σ t₂ Q) :
    InGlobal σ Q := by
  refine Classical.byContradiction fun hn => hg ?_
  have u := h.core.uniq
  have wr : ∀ {t r}, (G r).isRoot → Inside σ.mem (.wire t) Q → Inside σ.mem (tgt σ.mem r) Q → False := by
    intro t r hr a b
    have := top_eq (A := .wire t) u trivial (h.core.root_top hr) a b
    rcases h.root_kind hr with ⟨_, e⟩ | ⟨_, _, _, e⟩ <;> rw [e] at this <;> cases this
  rcases (h.home h1).resolve_left hn with a | ⟨r, hr, gr, a⟩ <;>
    rcases (h.home h2).resolve_left hn with b | ⟨q, hq, gq, b⟩
  · have := top_eq (A := .wire t₁) (B := .wire t₂) u trivial trivial a b; cases this; rfl
  · exact (wr hq a b).elim
  · exact (wr hr b a).elim
  · have e := top_eq u (h.core.root_top hr) (h.core.root_top hq) a b
    rw [← gr, ← gq]
    rcases h.root_kind hr with ⟨_, e1⟩ | ⟨_, b1, g1, e1⟩ <;> rcases h.root_kind hq with ⟨_, e2⟩ | ⟨_, b2, g2, e2⟩ <;>
      rw [e1, e2] at e <;> cases e
    · rfl
    · rw [(h.hold.h3 _ _ _ _ _ g1 g2).1]

end inv

/-- ISOLATION, without handles. Two tasks of different families can reach nothing in common except
    what lies inside a global. -/
theorem isolation_direct {R n p r σ} (s : Safe R n p r σ) {t₁ t₂ Q} (hg : σ.grp t₁ ≠ σ.grp t₂)
    (h1 : Reaches σ t₁ Q) (h2 : Reaches σ t₂ Q) : InGlobal σ Q := by
  obtain ⟨G, Γ, h⟩ := s.inv; exact h.apart hg h1 h2

theorem insideAny_cases {μ : Mem} {A Q} (h : InsideAny μ A Q) :
    Inside μ A Q ∨ (∃ b, Inside μ (.box b) Q) ∨ ∃ c k, Inside μ (.slot c k) Q := by
  induction h with
  | refl => exact .inl .refl
  | child _ c ih =>
    exact ih.imp (·.step c) (Or.imp (fun ⟨b, h⟩ => ⟨b, h.step c⟩) (fun ⟨a, k, h⟩ => ⟨a, k, h.step c⟩))
  | mtx _ _ _ => exact .inr (.inl ⟨_, .refl⟩)
  | chan _ _ _ => exact .inr (.inr ⟨_, _, .refl⟩)

/-- ISOLATION, by any route at all. What two families can both get to, through whatever chain of
    fields, futures, Mutex and channel handles, sits inside a Mutex, inside a channel, or inside a global. -/
theorem isolation {R n p r σ} (s : Safe R n p r σ) {t₁ t₂ Q} (hg : σ.grp t₁ ≠ σ.grp t₂)
    (h1 : ReachesAny σ t₁ Q) (h2 : ReachesAny σ t₂ Q) :
    (∃ b, Inside σ.mem (.box b) Q) ∨ (∃ c k, Inside σ.mem (.slot c k) Q) ∨ InGlobal σ Q := by
  have key : ∀ {t}, ReachesAny σ t Q → Reaches σ t Q ∨ (∃ b, Inside σ.mem (.box b) Q) ∨ ∃ c k, Inside σ.mem (.slot c k) Q := by
    rintro t (⟨g, h⟩ | ⟨x, hn, h⟩ | h)
    · exact (insideAny_cases h).imp (fun h => .inl ⟨g, h⟩) id
    · exact (insideAny_cases h).imp (fun h => .inr (.inl ⟨x, hn, h⟩)) id
    · exact (insideAny_cases h).imp (fun h => .inr (.inr h)) id
  rcases key h1 with a | a | a
  · rcases key h2 with b | b | b
    · exact .inr (.inr (isolation_direct s hg a b))
    · exact .inl b
    · exact .inr (.inl b)
  · exact .inl a
  · exact .inr (.inl a)

/-- The same for a detached task `a` and any task that does not run inside `a`'s own scopes. -/
theorem background_isolated {R n p r σ} (s : Safe R n p r σ) {a t Q} (ha : σ.par a = none) (ht : ¬ Under σ a t)
    (h1 : ReachesAny σ a Q) (h2 : ReachesAny σ t Q) :
    (∃ b, Inside σ.mem (.box b) Q) ∨ (∃ c k, Inside σ.mem (.slot c k) Q) ∨ InGlobal σ Q :=
  isolation s (fun e => ht ((family s.reach ha t).1 (e.symm.trans ((family s.reach ha a).2 .refl)))) h1 h2

/-- No live task ever holds a borrow of something that has gone, whichever tasks have finished, failed
    or been cancelled. Borrows of globals included. -/
theorem no_dangling {R n p r σ} (s : Safe R n p r σ) : ¬ Dangling σ := by
  obtain ⟨G, Γ, h⟩ := s.inv
  rintro ⟨t, x, m, q, ha, e, hd⟩
  have hv : G (t, x) ≠ .dead := fun hd => by rw [h.core.vdead _ hd] at e; cases e
  obtain ⟨r, hr, _, hi⟩ := h.core.has_root hv
  rw [tgt_ref e] at hi
  rcases hd with hn | hn
  · cases ek : G (t, x) with
    | dead => exact hv ek
    | own => have := (h.core.vown _ ek).2; rw [e] at this; cases this
    | grd m => obtain ⟨b, hb⟩ := h.core.vgrd _ _ ek; rw [e] at hb; cases hb
    | bor m' u => obtain ⟨Q, hq, _, hn'⟩ := h.core.vbor _ _ _ ek; rw [e] at hq; cases hq; exact hn' hn
  · refine hn _ ?_ hi
    rcases h.root_kind hr with ⟨ho, e'⟩ | ⟨_, b, _, e'⟩
    · exact .inr ⟨r, e', h.act r (by simp [ho])⟩
    · exact .inl ⟨b, e'⟩

/-! ### claim 2: single ownership -/

/-- Every object and every future is referred to from exactly one place in the whole machine: frames of
    all tasks, values being handed over, messages in channels, results in futures, Mutexes, globals. This
    holds at every moment, so also just after a send, receive or await was cancelled. -/
theorem single_owner {R n p r σ} (s : Safe R n p r σ) : ¬ TwoOwners σ := by
  obtain ⟨G, Γ, h⟩ := s.inv
  rintro ⟨P, Q, hne, hl, e⟩; exact hne (h.core.uniq P Q hl e)

/-- No borrow and no lock guard is ever inside an object, Mutex, channel or future, or on its way there. -/
theorem no_stored_borrow {R n p r σ} (s : Safe R n p r σ) (P : Pos) (hP : ∀ v, P ≠ .var v) :
    (σ.mem P).isRef = false := by
  obtain ⟨G, Γ, h⟩ := s.inv; exact h.core.noref P hP

/-! ### claim 3: locks -/

/-- Two guards on one Mutex belong to one task, and both only look. -/
theorem lock_exclusive {R n p r σ} (s : Safe R n p r σ) {v w m m' b} (h1 : σ.mem (.var v) = .grd m b)
    (h2 : σ.mem (.var w) = .grd m' b) : v = w ∨ (v.1 = w.1 ∧ m = .shr ∧ m' = .shr) := by
  obtain ⟨G, Γ, h⟩ := s.inv
  by_cases e : v = w
  · exact .inl e
  · exact .inr ⟨(h.hold.h3 _ _ _ _ _ h1 h2).1, h.core.boxes _ _ _ _ _ h1 h2 e⟩

/-- In the design (locking again panics) there is never more than one guard. -/
theorem lock_unique {n p r σ} (s : Safe strict n p r σ) {v w m m' b} (h1 : σ.mem (.var v) = .grd m b)
    (h2 : σ.mem (.var w) = .grd m' b) : v = w := by
  obtain ⟨G, Γ, h⟩ := s.inv; exact (h.hold.h3 _ _ _ _ _ h1 h2).2 rfl

/-- As long as any live name points anywhere inside a Mutex, however far removed from the `lock()` call,
    there is a guard for it, the lock table shows it as held, and the guard is in the same family. -/
theorem lock_outlives {R n p r σ} (s : Safe R n p r σ) {t x m q b} (e : σ.mem (.var (t, x)) = .ref m q)
    (hi : Inside σ.mem (.box b) q) :
    ∃ g m' w, σ.mem (.var g) = .grd m' b ∧ (g, w) ∈ σ.holds b ∧ σ.grp g.1 = σ.grp t := by
  obtain ⟨G, Γ, h⟩ := s.inv
  have hv : G (t, x) ≠ .dead := fun hd => by rw [h.core.vdead _ hd] at e; cases e
  obtain ⟨r, hr, ha, hi'⟩ := h.core.has_root hv
  rw [tgt_ref e] at hi'
  have e1 := top_eq (B := .box b) h.core.uniq (h.core.root_top hr) trivial hi' hi
  rcases h.root_kind hr with ⟨_, e2⟩ | ⟨m', b', g, e2⟩ <;> rw [e2] at e1 <;> cases e1
  obtain ⟨w, hw⟩ := h.hold.h1 _ _ _ g
  refine ⟨r, m', w, g, hw, ?_⟩
  rcases h.anc_fam ha with h0 | hg
  · obtain ⟨r1, r2⟩ := r; cases h0
    rcases h.globs r2 with e | e
    · rw [h.core.vdead _ e] at g; cases g
    · have := (h.core.vown _ e).2; rw [g] at this; cases this
  · exact hg.symm

/-- Tasks of two families never reach into one Mutex at the same moment. -/
theorem box_one_family {R n p r σ} (s : Safe R n p r σ) {t₁ t₂ b Q} (hb : Inside σ.mem (.box b) Q)
    (h1 : Reaches σ t₁ Q) (h2 : Reaches σ t₂ Q) : σ.grp t₁ = σ.grp t₂ := by
  refine Classical.byContradiction fun hg => ?_
  obtain ⟨g, hi⟩ := isolation_direct s hg h1 h2
  obtain ⟨G, Γ, h⟩ := s.inv
  cases top_eq (A := .box b) (B := .var (0, g)) h.core.uniq trivial trivial hb hi

/-- The lock table never forgets to let go: a hold listed for a box belongs to a guard that is still alive. -/
theorem lock_released {R n p r σ} (s : Safe R n p r σ) {v w b} (h' : (v, w) ∈ σ.holds b) :
    ∃ m, σ.mem (.var v) = .grd m b ∧ (σ.st v.1).active := by
  obtain ⟨G, Γ, h⟩ := s.inv
  obtain ⟨m, e⟩ := h.hold.h2 _ _ _ h'
  exact ⟨m, e, h.act v fun hd => by rw [h.core.vdead _ hd] at e; cases e⟩

/-! ### races, globals, dead names -/

theorem InvG.touch {R σ G Γ t s k m Q} (h : InvG R σ G Γ) (ht : σ.st t = .run) (hc : σ.code t = s :: k)
    (hR : R.OK) (hq : Touch σ t s m Q) : ∃ u, G u ≠ .dead ∧ Inside σ.mem (tgt σ.mem u) Q ∧ (m = .mut → (G u).mode = .mut) ∧
      (∀ v m', G v = .bor m' u → m = .shr ∧ m' = .shr) ∧ (u.1 = t ∨ (u.1 = 0 ∧ m = .shr)) := by
  obtain ⟨Γ₁, c1, _⟩ := h.split ht hc
  have ma := (h.run t ht).1
  have ki := h.kidsIn ht
  have use : ∀ {m y}, canUse (Γ t) m y = true → Inside σ.mem (tgt σ.mem (t, y)) Q →
      ∃ u, G u ≠ .dead ∧ Inside σ.mem (tgt σ.mem u) Q ∧ (m = .mut → (G u).mode = .mut) ∧
      (∀ v m', G v = .bor m' u → m = .shr ∧ m' = .shr) ∧ (u.1 = t ∨ (u.1 = 0 ∧ m = .shr)) := by
    intro m y hu hi
    obtain ⟨a, b, c⟩ := use_ok ma ki hu
    exact ⟨(t, y), a, hi, b, c, .inl rfl⟩
  have give : ∀ {y}, canGive (Γ t) y = true → canUse (Γ t) .mut y = true := by
    intro y hy
    simp only [canGive, canUse, Bool.and_eq_true, decide_eq_true_eq] at hy ⊢
    exact ⟨by rw [hy.1]; rfl, hy.2⟩
  cases hq with
  | acc hi => exact use (req_some c1).1 hi
  | copy hi => exact use (req_some c1).1 hi
  | @borrow m _ _ _ hi =>
    have hu := (req_some c1).1
    obtain ⟨a, b, c⟩ := use_ok ma ki hu
    exact ⟨_, a, hi, by simp, fun v m' e => ⟨rfl, (c v m' e).2⟩, .inl rfl⟩
  | store hi => have := (req_some c1).1; simp only [Bool.and_eq_true] at this; exact use this.2 hi
  | pluck hi => have := (req_some c1).1; simp only [Bool.and_eq_true] at this; exact use this.2 hi
  | lock hi => exact use (req_some c1).1 hi
  | park hi => have := (req_some c1).1; simp only [Bool.and_eq_true] at this; exact use this.2 hi
  | pull hi => have := (req_some c1).1; simp only [Bool.and_eq_true] at this; exact use this.2 hi
  | load hi =>
    have := (req_some c1).1
    simp only [hR.2.2.2.1, Bool.and_eq_true, Bool.false_and, Bool.or_false] at this
    exact use (give this.2) hi
  | join hi => have := (req_some c1).1; simp only [Bool.and_eq_true] at this; exact use (give this.2) hi
  | @glob _ _ g _ hi hn =>
    obtain ⟨a, b⟩ := h.glob_own hi hn
    exact ⟨(0, g), by simp [a], by rw [b]; exact hi, by simp, fun v m' e => ⟨rfl, h.gshr e⟩, .inr ⟨rfl, rfl⟩⟩
  | @drop y _ hr hi =>
    have hu := (req_some c1).1
    simp only [Bool.and_eq_true] at hu
    refine use (m := .mut) ?_ hi
    simp only [canUse, Bool.and_eq_true]
    refine ⟨?_, hu.2⟩
    have hy := ma y
    cases e : look (Γ t) y <;> rw [e] at hy hu <;> try rfl
    all_goals simp only [allows] at hu
    · exact absurd hu.1 (by simp)
    · obtain ⟨Q, hq, _⟩ := h.core.vbor _ _ _ hy; rw [hq] at hr; cases hr
    · exact absurd hu.1 (by simp)
    · obtain ⟨u, hy, _⟩ := hy; obtain ⟨Q, hq, _⟩ := h.core.vbor _ _ _ hy; rw [hq] at hr; cases hr
    · obtain ⟨Q, hq⟩ := h.core.vgrd _ _ hy; rw [hq] at hr; cases hr
    · obtain ⟨_, _, g, hy⟩ := hy; obtain ⟨Q, hq, _⟩ := h.core.vbor _ _ _ hy; rw [hq] at hr; cases hr

/-- NO DATA RACE, between any two tasks at all, of one family or two, and with every task free to look at
    every global. Workers and scheduling play no part. -/
theorem no_race {R n p r σ} (s : Safe R n p r σ) : ¬ Race σ := by
  obtain ⟨G, Γ, h⟩ := s.inv
  rintro ⟨t₁, t₂, s₁, k₁, s₂, k₂, m₁, m₂, Q, hne, r1, r2, c1, c2, q1, q2, hm⟩
  obtain ⟨u, a1, a2, a3, a4, a5⟩ := h.touch r1 c1 s.rules q1
  obtain ⟨w, b1, b2, b3, b4, b5⟩ := h.touch r2 c2 s.rules q2
  have shr : ∀ {m : Mode} {k : K}, (m = .mut → k.mode = .mut) → k.mode = .shr → m = .shr := by
    intro m k h e; cases m with
    | shr => rfl
    | _ => rw [h rfl] at e; cases e
  have fin : m₁ = .shr → m₂ = .shr → False := by rintro rfl rfl; rcases hm with h | h <;> cases h
  have same : u = w → False := by
    rintro rfl
    rcases a5 with a | ⟨a, a'⟩ <;> rcases b5 with b | ⟨b, b'⟩
    · exact hne (a.symm.trans b)
    · exact h.nz r1 (a.symm.trans b)
    · exact h.nz r2 (b.symm.trans a)
    · exact fin a' b'
  rcases h.core.sep a1 b1 (comparable h.core.uniq a2 b2) with a | a | ⟨a, b⟩
  · rcases Core.anc_split a with e | ⟨v, m', e, a'⟩
    · exact same e
    · obtain ⟨x, y⟩ := a4 v m' e
      exact fin x (shr b3 (h.core.mode_mono a' (by rw [e]; exact y)))
  · rcases Core.anc_split a with e | ⟨v, m', e, a'⟩
    · exact same e.symm
    · obtain ⟨x, y⟩ := b4 v m' e
      exact fin (shr a3 (h.core.mode_mono a' (by rw [e]; exact y))) x
  · exact fin (shr a3 a) (shr b3 b)

/-- Nothing inside a global (outside a Mutex or channel in it) is ever about to be changed. -/
theorem global_frozen {R n p r σ} (s : Safe R n p r σ) {t st k Q} (ht : σ.st t = .run) (hc : σ.code t = st :: k)
    (hq : Touch σ t st .mut Q) : ¬ InGlobal σ Q := by
  obtain ⟨G, Γ, h⟩ := s.inv
  rintro ⟨g, hi⟩
  obtain ⟨u, a1, a2, a3, a4, a5⟩ := h.touch ht hc s.rules hq
  have hu : u.1 = t := a5.resolve_right fun ⟨_, e⟩ => by cases e
  rcases h.globs g with hd | ho
  · have : σ.mem (.var (0, g)) = .nul := h.core.vdead _ hd
    rcases inside_cases hi with rfl | hab
    · have := (h.core.at_var a1 a2).1; rw [hd] at this; cases this
    · have := hab.lin; simp_all [Val.lin]
  · have et := tgt_own (h.core.vown _ ho).2
    rcases h.core.sep (v := (0, g)) (by simp [ho]) a1 (comparable h.core.uniq (by rw [et]; exact hi) a2) with a | a | ⟨a, _⟩
    · rcases Core.anc_split a with e | ⟨v, m', e, a'⟩
      · subst e; exact h.nz ht hu.symm
      · have := h.core.mode_mono a' (by rw [e]; exact h.gshr e)
        rw [a3 rfl] at this; cases this
    · cases a with
      | refl => exact h.nz ht hu.symm
      | step _ e => rw [ho] at e; cases e
    · rw [ho] at a; cases a

/-- the name a statement works on -/
def Stmt.uses : Stmt → Option Var
  | .acc _ y | .copy _ y | .borrow _ _ y | .drop y | .load y | .store y | .pluck y | .lock _ _ y
  | .park y | .pull y | .join y => some y
  | _ => none

/-- A task never works on a name that was given away, dropped or not yet made. -/
theorem no_dead_use {R n p r σ} (s : Safe R n p r σ) {t st k y} (ht : σ.st t = .run) (hc : σ.code t = st :: k)
    (hy : st.uses = some y) : σ.mem (.var (t, y)) ≠ .nul := by
  obtain ⟨G, Γ, h⟩ := s.inv
  obtain ⟨Γ₁, c1, _⟩ := h.split ht hc
  have ma := (h.run t ht).1 y
  have live : G (t, y) ≠ .dead → σ.mem (.var (t, y)) ≠ .nul := by
    intro hv
    cases e : G (t, y) with
    | dead => exact absurd e hv
    | own => exact (h.core.vown _ e).1
    | grd m => obtain ⟨b, hb⟩ := h.core.vgrd _ _ e; simp [hb]
    | bor m u => obtain ⟨Q, hq, _⟩ := h.core.vbor _ _ _ e; simp [hq]
  have al : ∀ {m}, allows (look (Γ t) y) m = true → σ.mem (.var (t, y)) ≠ .nul := by
    intro m ha
    refine live fun hd => ?_
    rw [hd] at ma
    cases e : look (Γ t) y <;> rw [e] at ma ha <;> simp [KM, allows] at ma ha
  have us : ∀ {m}, canUse (Γ t) m y = true → σ.mem (.var (t, y)) ≠ .nul := fun hu => by
    simp only [canUse, Bool.and_eq_true] at hu; exact al hu.1
  have gv : canGive (Γ t) y = true → σ.mem (.var (t, y)) ≠ .nul := fun hu => by
    simp only [canGive, Bool.and_eq_true, decide_eq_true_eq] at hu; exact al (m := .shr) (by rw [hu.1]; rfl)
  cases st <;> simp only [Stmt.uses, Option.some.injEq, reduceCtorEq] at hy <;> subst hy <;> have c0 := (req_some c1).1
  case acc => exact us c0
  case copy => exact us c0
  case borrow => exact us c0
  case drop => simp only [Bool.and_eq_true] at c0; exact al c0.1
  case load => simp only [s.rules.2.2.2.1, Bool.and_eq_true, Bool.false_and, Bool.or_false] at c0; exact gv c0.2
  case store => simp only [Bool.and_eq_true] at c0; exact us c0.2
  case pluck => simp only [Bool.and_eq_true] at c0; exact us c0.2
  case lock => exact us c0
  case park => simp only [Bool.and_eq_true] at c0; exact us c0.2
  case pull => simp only [Bool.and_eq_true] at c0; exact us c0.2
  case join => simp only [Bool.and_eq_true] at c0; exact gv c0.2

/-- The process, and with it every global, lasts at least as long as every task. -/
theorem process_outlives {R n p r σ} (s : Safe R n p r σ) {t} (ht : (σ.st t).active) : σ.st 0 = .proc := by
  obtain ⟨G, Γ, h⟩ := s.inv
  exact h.proc.elim id fun ⟨_, h'⟩ => absurd ht (h' t)

/-! ## 6. Programs

  `runF` plays a script: at each line, worker `w` picks up task `t`, does one statement and puts it down
  again. So a script can move a task from worker to worker. `path` says which place inside the named
  variable the run picks. `runF_sound`: every script is a real run of section 1. -/

section exec

def walk (μ : Mem) (A : Pos) : List Nat → Pos
  | [] => A
  | i :: is => match μ A with
    | .obj l => walk μ (.fld l i) is
    | .fut f => walk μ (.res f) is
    | _ => A

theorem inside_head {μ : Mem} {A B C} (c : Child μ A B) (h : Inside μ B C) : Inside μ A C :=
  (Inside.refl.step c).trans h

theorem walk_inside (μ : Mem) : ∀ is A, Inside μ A (walk μ A is)
  | [], A => .refl
  | i :: is, A => by
    unfold walk; split
    · next l e => exact inside_head (.inl ⟨l, i, e, rfl⟩) (walk_inside μ is _)
    · next f e => exact inside_head (.inr ⟨f, e, rfl⟩) (walk_inside μ is _)
    · exact .refl

def gd (p : Prop) [Decidable p] (x : State) : Option State := if p then some x else none

theorem gd_some {p : Prop} [Decidable p] {x y} (h : gd p x = some y) : p ∧ x = y := by
  unfold gd at h; split at h
  · next hp => cases h; exact ⟨hp, rfl⟩
  · cases h

instance {R w t e} : Decidable (mine R w t e) := by unfold mine; infer_instance
instance {R μ m b es} : Decidable (mayRelock R μ m b es) := by unfold mayRelock; infer_instance

/-- one statement of task `t`, picking `path` -/
def stmtF (R : Rules) (w t : Nat) (path : List Nat) (σ : State) : Option State :=
  let pick := fun y => walk σ.mem (tgt σ.mem (t, y)) path
  match σ.code t with
  | [] => some { σ with
          mem := upd (clear t σ.mem) (.res t) (σ.mem (.var (t, σ.ret t)))
          holds := unlock (fun v => decide (v.1 = t)) σ.holds
          st := upd σ.st t .done }
  | .seq a b :: k => some { σ with code := upd σ.code t (a :: b :: k) }
  | .acc m y :: k => gd (σ.mem (pick y) ≠ .nul) { σ with code := upd σ.code t k }
  | .new x :: k => some { σ with
          mem := upd σ.mem (.var (t, x)) (.obj σ.nxt)
          nxt := σ.nxt + 1
          code := upd σ.code t k }
  | .copy x y :: k => gd (σ.mem (pick y) ≠ .nul ∧ (σ.mem (pick y)).lin = false ∧ (σ.mem (pick y)).isRef = false)
      { σ with
          mem := upd σ.mem (.var (t, x)) (σ.mem (pick y))
          code := upd σ.code t k }
  | .borrow m x y :: k => gd (σ.mem (pick y) ≠ .nul)
      { σ with
          mem := upd σ.mem (.var (t, x)) (.ref m (pick y))
          code := upd σ.code t k }
  | .drop x :: k => some { σ with
          mem := upd σ.mem (.var (t, x)) .nul
          holds := unlock (fun v => decide (v = (t, x))) σ.holds
          code := upd σ.code t k }
  | .load x :: k => some { σ with
          mem := upd (upd σ.mem (.var (t, x)) .nul) (.wire t) (σ.mem (.var (t, x)))
          code := upd σ.code t k }
  | .land x :: k => some { σ with
          mem := upd (upd σ.mem (.wire t) .nul) (.var (t, x)) (σ.mem (.wire t))
          code := upd σ.code t k }
  | .store y :: k => gd (σ.mem (pick y) ≠ .nul)
      { σ with
          mem := upd (upd σ.mem (.wire t) .nul) (pick y) (σ.mem (.wire t))
          code := upd σ.code t k }
  | .pluck y :: k => gd (σ.mem (pick y) ≠ .nul)
      { σ with
          mem := upd (upd σ.mem (pick y) .num) (.wire t) (σ.mem (pick y))
          code := upd σ.code t k }
  | .mutex x :: k => some { σ with
          mem := upd (upd (upd σ.mem (.wire t) .nul) (.box σ.nxt) (σ.mem (.wire t)))
            (.var (t, x)) (.mtx σ.nxt)
          nxt := σ.nxt + 1
          code := upd σ.code t k }
  | .chan x :: k => some { σ with
          mem := upd σ.mem (.var (t, x)) (.chan σ.nxt)
          nxt := σ.nxt + 1
          hd := upd σ.hd σ.nxt 0
          tl := upd σ.tl σ.nxt 0
          code := upd σ.code t k }
  | .lock m x y :: k => match σ.mem (pick y) with
    | .mtx b =>
      if σ.holds b = [] then some { σ with
          mem := upd σ.mem (.var (t, x)) (.grd m b)
          holds := upd σ.holds b [((t, x), w)]
          code := upd σ.code t k }
      else gd ((∀ e, e ∈ σ.holds b → mine R w t e) ∧ mayRelock R σ.mem m b (σ.holds b))
        { σ with
          mem := upd σ.mem (.var (t, x)) (.grd m b)
          holds := upd σ.holds b (((t, x), w) :: σ.holds b)
          code := upd σ.code t k }
    | _ => none
  | .park y :: k => match σ.mem (pick y) with
    | .chan c => some { σ with
          mem := upd (upd σ.mem (.wire t) .nul) (.slot c (σ.tl c)) (σ.mem (.wire t))
          tl := upd σ.tl c (σ.tl c + 1)
          code := upd σ.code t k }
    | _ => none
  | .pull y :: k => match σ.mem (pick y) with
    | .chan c => gd (σ.hd c < σ.tl c)
        { σ with
          mem := upd (upd σ.mem (.slot c (σ.hd c)) .nul) (.wire t) (σ.mem (.slot c (σ.hd c)))
          hd := upd σ.hd c (σ.hd c + 1)
          code := upd σ.code t k }
    | _ => none
  | .join y :: k => match σ.mem (.var (t, y)) with
    | .fut f =>
      if σ.mem (.res f) = .nul then none
      else if R.again then some { σ with
          mem := upd σ.mem (.wire t) (σ.mem (.res f))
          code := upd σ.code t k }
      else some { σ with
          mem := upd (upd (upd σ.mem (.var (t, y)) .nul) (.res f) .nul) (.wire t) (σ.mem (.res f))
          code := upd σ.code t k }
    | _ => none
  | .spawn d f ys hs r body :: k => some { σ with
        mem := upd (capLend t σ.nxt hs (capMove t σ.nxt ys σ.mem)) (.var (t, f)) (.fut σ.nxt)
        nxt := σ.nxt + 1
        st := upd σ.st σ.nxt .run
        code := upd (upd σ.code σ.nxt [body]) t k
        ret := upd σ.ret σ.nxt r
        par := upd σ.par σ.nxt (d.map fun _ => t)
        tag := upd σ.tag σ.nxt (d.getD 0)
        grp := upd σ.grp σ.nxt (d.elim σ.nxt fun _ => σ.grp t) }
  | .leak g :: k => gd (σ.mem (.var (0, g)) = .nul)
      { σ with
          mem := upd (upd σ.mem (.wire t) .nul) (.var (0, g)) (σ.mem (.wire t))
          code := upd σ.code t k }
  | .glob m x g :: k => gd (σ.mem (walk σ.mem (.var (0, g)) path) ≠ .nul)
      { σ with
          mem := upd σ.mem (.var (t, x)) (.ref m (walk σ.mem (.var (0, g)) path))
          code := upd σ.code t k }
  | _ => none

theorem stmtF_sound {R w t path σ σ'} (h : stmtF R w t path σ = some σ') : Act R w t σ σ' := by
  have pk : ∀ y, Inside σ.mem (tgt σ.mem (t, y)) (walk σ.mem (tgt σ.mem (t, y)) path) := fun y => walk_inside _ _ _
  unfold stmtF at h
  simp only [] at h
  split at h
  case h_1 e => cases h; exact .finish e
  case h_2 e => cases h; exact .seq e
  case h_3 e => obtain ⟨a, rfl⟩ := gd_some h; exact .acc e ⟨pk _, a⟩
  case h_4 e => cases h; exact .new e
  case h_5 e => obtain ⟨⟨a, b, c⟩, rfl⟩ := gd_some h; exact .copy e ⟨pk _, a⟩ b c
  case h_6 e => obtain ⟨a, rfl⟩ := gd_some h; exact .borrow e ⟨pk _, a⟩
  case h_7 e => cases h; exact .drop e
  case h_8 e => cases h; exact .load e
  case h_9 e => cases h; exact .land e
  case h_10 e => obtain ⟨a, rfl⟩ := gd_some h; exact .store e ⟨pk _, a⟩
  case h_11 e => obtain ⟨a, rfl⟩ := gd_some h; exact .pluck e ⟨pk _, a⟩
  case h_12 e => cases h; exact .mutex e
  case h_13 e => cases h; exact .chan e
  case h_14 e =>
    split at h
    · next b hb =>
      split at h
      · next hf => cases h; exact .lockFree e ⟨pk _, by simp [hb]⟩ hb hf
      · obtain ⟨⟨a, c⟩, rfl⟩ := gd_some h; exact .lockAgain e ⟨pk _, by simp [hb]⟩ hb a c
    · cases h
  case h_15 e =>
    split at h
    · next c hc => cases h; exact .park e ⟨pk _, by simp [hc]⟩ hc
    · cases h
  case h_16 e =>
    split at h
    · next c hc => obtain ⟨a, rfl⟩ := gd_some h; exact .pull e ⟨pk _, by simp [hc]⟩ hc a
    · cases h
  case h_17 e =>
    split at h
    · next f hf =>
      split at h
      · cases h
      · next hn =>
        split at h
        · next ha => cases h; exact .joinAgain ha e hf hn
        · next ha => cases h; exact .join (by simpa using ha) e hf hn
    · cases h
  case h_18 e => cases h; exact .spawn e
  case h_19 e => obtain ⟨a, rfl⟩ := gd_some h; exact .leak e a
  case h_20 e => obtain ⟨a, rfl⟩ := gd_some h; exact .glob e (walk_inside _ _ _) a
  case h_21 => cases h

/-- (worker, task, path) -/
abbrev Line := Nat × Nat × List Nat

def runF (R : Rules) : List Line → State → Option State
  | [], σ => some σ
  | (w, t, path) :: ls, σ => if σ.st t = .run then (stmtF R w t path σ).bind (runF R ls) else none

theorem act_on {R w t σ σ'} (o : Nat → Option Nat) (h : Act R w t σ σ') :
    Act R w t { σ with on := o } { σ' with on := o } ∧ σ'.on = σ.on := by
  cases h
  case skip hc => exact ⟨.skip hc, rfl⟩
  case seq hc => exact ⟨.seq hc, rfl⟩
  case iteL hc => exact ⟨.iteL hc, rfl⟩
  case iteR hc => exact ⟨.iteR hc, rfl⟩
  case loopOut hc => exact ⟨.loopOut hc, rfl⟩
  case loopIn hc => exact ⟨.loopIn hc, rfl⟩
  case acc hc hp => exact ⟨.acc hc hp, rfl⟩
  case new hc => exact ⟨.new hc, rfl⟩
  case copy hc hp hl hr => exact ⟨.copy hc hp hl hr, rfl⟩
  case borrow hc hp => exact ⟨.borrow hc hp, rfl⟩
  case drop hc => exact ⟨.drop hc, rfl⟩
  case load hc => exact ⟨.load hc, rfl⟩
  case land hc => exact ⟨.land hc, rfl⟩
  case store hc hp => exact ⟨.store hc hp, rfl⟩
  case pluck hc hp => exact ⟨.pluck hc hp, rfl⟩
  case mutex hc => exact ⟨.mutex hc, rfl⟩
  case chan hc => exact ⟨.chan hc, rfl⟩
  case lockFree hc hp hb hf => exact ⟨.lockFree hc hp hb hf, rfl⟩
  case lockAgain hc hp hb hm hr => exact ⟨.lockAgain hc hp hb hm hr, rfl⟩
  case park hc hp hq => exact ⟨.park hc hp hq, rfl⟩
  case parkLost hc => exact ⟨.parkLost hc, rfl⟩
  case pull hc hp hq hl => exact ⟨.pull hc hp hq hl, rfl⟩
  case join a hc hf hn => exact ⟨.join a hc hf hn, rfl⟩
  case joinAgain a hc hf hn => exact ⟨.joinAgain a hc hf hn, rfl⟩
  case spawn hc => exact ⟨.spawn hc, rfl⟩
  case wait hc hw => exact ⟨.wait hc hw, rfl⟩
  case leak hc h0 => exact ⟨.leak hc h0, rfl⟩
  case glob hc hi hn => exact ⟨.glob hc hi hn, rfl⟩
  case finish hc => exact ⟨.finish hc, rfl⟩

theorem runF_sound {R σ₀} : ∀ (ls : List Line) {σ σ'}, Reach R σ₀ σ → σ.on = (fun _ => none) → runF R ls σ = some σ' →
    Reach R σ₀ σ'
  | [], σ, σ', hr, ho, h => by cases h; exact hr
  | (w, t, path) :: ls, σ, σ', hr, ho, h => by
    unfold runF at h
    split at h
    · next ht =>
      obtain ⟨τ, h1, h2⟩ := Option.bind_eq_some_iff.1 h
      have ha := stmtF_sound h1
      have s1 : Step R σ { σ with on := upd σ.on w (some t) } := .sched fun a w' _ e => by rw [ho] at e; cases e
      have s2 : Step R { σ with on := upd σ.on w (some t) } { τ with on := upd σ.on w (some t) } :=
        .act (w := w) (t := t) (by simp) ht (act_on _ ha).1
      have s3 : Step R { τ with on := upd σ.on w (some t) } { τ with on := upd (upd σ.on w (some t)) w none } :=
        .sched fun a w' e => by cases e
      have hon : upd (upd σ.on w (some t)) w none = (fun _ => none) := by
        rw [upd_upd]; funext x; by_cases e : x = w <;> simp [upd, e, ho]
      have hτ : { τ with on := upd (upd σ.on w (some t)) w none } = τ := by
        rw [hon, ← ho, ← (act_on (fun _ => none) ha).2]
      rw [hτ] at s3
      exact runF_sound ls (((hr.step s1).step s2).step s3) ((act_on (fun _ => none) ha).2.trans ho) h2
    · cases h

/-- the state a script ends in -/
def after (R : Rules) (ls : List Line) (p : Stmt) (r : Var) : State := (runF R ls (start p r)).getD (start p r)

theorem after_reach {R ls p r} (h : (runF R ls (start p r)).isSome = true) : Reach R (start p r) (after R ls p r) := by
  obtain ⟨σ, e⟩ := Option.isSome_iff_exists.1 h
  unfold after; rw [e]; exact runF_sound ls .refl rfl e

end exec

/-! ### accepted programs -/
namespace Examples

infixr:60 " ;; " => Stmt.seq
/-- `own m = Mutex.new(x)` -/
abbrev mkMutex (m x : Var) := Stmt.load x ;; .mutex m
/-- `c.send(own x)` -/
abbrev send (c x : Var) := Stmt.load x ;; .park c
/-- `own x = c.receive()` -/
abbrev recv (x c : Var) := Stmt.pull c ;; .land x
/-- `own x = await f` -/
abbrev await (x f : Var) := Stmt.join f ;; .land x
/-- `borrow mut g = m.lock()` -/
abbrev lockM (g m : Var) := Stmt.lock .mut g m
abbrev look_ (y : Var) := Stmt.acc .shr y
abbrev change (y : Var) := Stmt.acc .mut y

/-- the same line again and again on one worker -/
abbrev on (w t n : Nat) : List Line := List.replicate n (w, t, [])

/-
    own data = [1];
    own m = Mutex.new(data);
    own c = Channel.new();
    own m2 = m;  own tx = c;                       // handles copy
    own f = spawn detached |own m2, own tx| {
      borrow mut g = m2.lock();
      own part = [2];
      tx.send(own part);                           // still holding the lock
      g.push(3);
      drop g;
      own done = [4];
      done
    };
    own got = c.receive();
    got.push(5);
    borrow mut h = m.lock();
    borrow mut piece = h.items;
    piece.push(6);
    drop piece;  drop h;
    own r = await f;
    r
-/
def worker : Stmt :=
  .new 0 ;; mkMutex 1 0 ;; .chan 2 ;; .copy 3 1 ;; .copy 4 2 ;;
  .spawn none 5 [3, 4] [] 7 (lockM 8 3 ;; .new 9 ;; send 4 9 ;; change 8 ;; .drop 8 ;; .drop 3 ;; .drop 4 ;; .new 7) ;;
  recv 9 2 ;; change 9 ;; lockM 8 1 ;; .borrow .mut 10 8 ;; change 10 ;; .drop 10 ;; .drop 8 ;; await 7 5 ;;
  .drop 9 ;; .drop 1 ;; .drop 2
example : accepts strict 11 worker 7 = true := by decide +kernel

/-- main, on worker 0, up to and including the `spawn` -/
abbrev upToSpawn : List Line := on 0 1 14

/-- The background task (task 5, running since object 2, box 3, channel 4) takes the lock on worker 1 and
    sends from worker 2, still holding it. It is the only holder. -/
example : ∃ σ, Safe strict 11 worker 7 σ ∧ σ.st 1 = .run ∧ σ.st 5 = .run ∧ σ.holds 3 = [((5, 8), 1)] ∧
    σ.tl 4 = 1 ∧ σ.mem (.slot 4 0) = .obj 6 :=
  ⟨after strict (upToSpawn ++ on 1 5 2 ++ on 2 5 6) worker 7, ⟨strict_ok, by decide +kernel, after_reach (by decide +kernel)⟩,
    by decide +kernel, by decide +kernel, by decide +kernel, by decide +kernel, by decide +kernel⟩

/-- the same program runs to its end; both tasks finish and the lock is free -/
example : ∃ σ, Safe strict 11 worker 7 σ ∧ σ.st 1 = .done ∧ σ.st 5 = .done ∧ σ.holds 3 = [] ∧
    σ.mem (.res 1) = .obj 7 :=
  ⟨after strict (upToSpawn ++ on 1 5 2 ++ on 2 5 6 ++ on 3 5 10 ++ on 0 1 26) worker 7,
    ⟨strict_ok, by decide +kernel, after_reach (by decide +kernel)⟩, by decide +kernel, by decide +kernel, by decide +kernel, by decide +kernel⟩

/-- A function that loans out something it locked: `borrow mut items = open_cart(shared)`. Its guard (2) stays
    behind the loan (3), and `drop items` ends both, in that order. -/
example : accepts strict 4 (.new 0 ;; mkMutex 1 0 ;; lockM 2 1 ;; .borrow .mut 3 2 ;; change 3 ;;
    .drop 3 ;; .drop 2 ;; .drop 1 ;; .new 0) 0 = true := by decide +kernel
/-- the guard can't end first -/
example : accepts strict 4 (.new 0 ;; mkMutex 1 0 ;; lockM 2 1 ;; .borrow .mut 3 2 ;; .drop 2 ;; change 3 ;;
    .drop 3 ;; .drop 1 ;; .new 0) 0 = false := by decide +kernel

/-- `scope { spawn |mut data| { data.push(1); }; }  data.push(2);` -/
example : accepts strict 5 (.new 0 ;; .borrow .mut 1 0 ;; .spawn (some 0) 2 [] [1] 3 (change 1 ;; .drop 1 ;; .new 3) ;;
    .wait 0 ;; .drop 1 ;; change 0 ;; .drop 2) 0 = true := by decide +kernel
/-- touching it before the scope ends is refused -/
example : accepts strict 5 (.new 0 ;; .borrow .mut 1 0 ;; .spawn (some 0) 2 [] [1] 3 (change 1 ;; .drop 1 ;; .new 3) ;;
    change 0 ;; .wait 0 ;; .drop 1 ;; .drop 2) 0 = false := by decide +kernel

/-- `while (..) { own part = [1]; spawn detached |own part| { part }; }` -/
example : accepts strict 4 (.loop (.new 0 ;; .spawn none 1 [0] [] 0 .skip ;; .drop 1) ;; .new 0) 0 = true := by decide +kernel
/-- giving the same value to a second background task is refused -/
example : accepts strict 4 (.new 0 ;; .spawn none 1 [0] [] 0 .skip ;; .spawn none 2 [0] [] 0 .skip ;;
    .drop 1 ;; .drop 2 ;; .new 0) 0 = false := by decide +kernel
/-- so is using what was sent -/
example : accepts strict 4 (.new 0 ;; .chan 1 ;; send 1 0 ;; look_ 0 ;; .drop 1 ;; .new 2) 2 = false := by decide +kernel

/-- `immortal cfg = [1];  spawn detached { print(cfg); };  print(cfg);`  `cfg` appears in no capture list. -/
def config : Stmt := .new 0 ;; .load 0 ;; .leak 0 ;;
  .spawn none 1 [] [] 2 (.glob .shr 3 0 ;; look_ 3 ;; .drop 3 ;; .new 2) ;; .glob .shr 3 0 ;; look_ 3 ;; .drop 3 ;; await 2 1
example : accepts strict 4 config 2 = true := by decide +kernel
/-- both tasks looking at the global at once -/
example : ∃ σ, Safe strict 4 config 2 σ ∧ σ.mem (.var (1, 3)) = .ref .shr (.var (0, 0)) ∧
    σ.mem (.var (3, 3)) = .ref .shr (.var (0, 0)) :=
  ⟨after strict (on 0 1 9 ++ on 1 3 2 ++ on 0 1 2) config 2, ⟨strict_ok, by decide +kernel, after_reach (by decide +kernel)⟩, by decide +kernel, by decide +kernel⟩
/-- A background task may even capture a borrow of a global, since globals outlive every task:
    `borrow c = cfg; spawn detached |c| { print(c); };` -/
example : accepts strict 4 (.new 0 ;; .load 0 ;; .leak 0 ;; .glob .shr 3 0 ;;
    .spawn none 1 [3] [] 2 (look_ 3 ;; .drop 3 ;; .new 2) ;; await 2 1) 2 = true := by decide +kernel
/-- but not a borrow of a local -/
example : accepts strict 4 (.new 0 ;; .borrow .shr 3 0 ;;
    .spawn none 1 [3] [] 2 (look_ 3 ;; .drop 3 ;; .new 2) ;; await 2 1 ;; .drop 0) 2 = false := by decide +kernel

/-! ### relaxed rules: each accepts a program that really goes wrong

  `Goes R n p r Bad`: with rules `R` the compiler accepts `p`, and some run of it reaches a `Bad` state. -/

def Goes (R : Rules) (n : Nat) (p : Stmt) (r : Var) (Bad : State → Prop) : Prop :=
  accepts R n p r = true ∧ ∃ σ, Reach R (start p r) σ ∧ Bad σ

theorem goes {R n p r} {Bad : State → Prop} (ls : List Line) (h1 : accepts R n p r = true)
    (h2 : (runF R ls (start p r)).isSome = true) (h3 : Bad (after R ls p r)) : Goes R n p r Bad :=
  ⟨h1, _, after_reach h2, h3⟩

instance : DecidablePred TSt.active := fun s => by cases s <;> unfold TSt.active <;> infer_instance

/-- two `acc` statements about to meet at the place found along `p₁` and `p₂` -/
theorem race_at {σ : State} (t₁ y₁ : Nat) (p₁ : List Nat) (t₂ y₂ : Nat) (p₂ : List Nat) (m : Mode)
    (h : t₁ ≠ t₂ ∧ σ.st t₁ = .run ∧ σ.st t₂ = .run ∧ (σ.code t₁).head? = some (.acc .mut y₁) ∧
      (σ.code t₂).head? = some (.acc m y₂) ∧
      walk σ.mem (tgt σ.mem (t₁, y₁)) p₁ = walk σ.mem (tgt σ.mem (t₂, y₂)) p₂) : Race σ := by
  obtain ⟨h1, h2, h3, h4, h5, h6⟩ := h
  obtain ⟨k₁, h4⟩ := List.head?_eq_some_iff.1 h4
  obtain ⟨k₂, h5⟩ := List.head?_eq_some_iff.1 h5
  exact ⟨t₁, t₂, _, k₁, _, k₂, .mut, m, _, h1, h2, h3, h4, h5, .acc (walk_inside _ p₁ _),
    .acc (h6 ▸ walk_inside _ p₂ _), .inl rfl⟩

/-- what can change in a global sits in a Mutex: `immortal hits = Mutex.new([1]);`, then two tasks do
    `borrow mut h = hits.lock(); h.push(2);`, neither naming `hits` in a capture list -/
def globalMutex : Stmt := .new 0 ;; .load 0 ;; .mutex 1 ;; .load 1 ;; .leak 0 ;;
  .spawn none 2 [] [] 5 (.glob .shr 3 0 ;; lockM 4 3 ;; change 4 ;; .drop 4 ;; .drop 3 ;; .new 5) ;;
  .glob .shr 3 0 ;; lockM 4 3 ;; change 4 ;; .drop 4 ;; .drop 3 ;; await 5 2
example : accepts strict 6 globalMutex 5 = true := by decide +kernel

/-- a detached task may start a scope of its own and lend to the tasks in it -/
example : accepts strict 5 (.new 0 ;; .spawn none 1 [0] [] 0 (.borrow .shr 2 0 ;; .borrow .shr 3 0 ;;
      .spawn (some 0) 4 [] [2] 1 (look_ 2 ;; .drop 2 ;; .new 1) ;; look_ 3 ;; .wait 0 ;; .drop 2 ;; .drop 3 ;; .drop 4 ;; change 0) ;;
    await 0 1) 0 = true := by decide +kernel

/-! #### (a) a lock that the same task may take again -/

def reentrant : Rules := { strict with relock := .always }

/-
    own m = Mutex.new([1]);
    borrow mut a = m.lock();
    scope {
      spawn |mut a| { a.push(1); };
      borrow mut b = m.lock();         // same task, so it gets in
      b.push(2);                       // race with the task above
    }
-/
def relockRace : Stmt :=
  .new 0 ;; mkMutex 1 0 ;; lockM 2 1 ;; .borrow .mut 3 2 ;; .spawn (some 0) 4 [] [3] 5 (change 3 ;; .drop 3 ;; .new 5) ;;
  lockM 6 1 ;; change 6 ;; .drop 6 ;; .wait 0 ;; .drop 3 ;; .drop 2 ;; .drop 1 ;; await 0 4

theorem reentrant_lock_races : Goes reentrant 7 relockRace 0 Race :=
  goes (on 0 1 15 ++ on 1 4 1) (by decide +kernel) (by decide +kernel)
    (race_at 1 6 [] 4 3 [] .mut (by decide +kernel))

/-
    own m = Mutex.new([1]);
    borrow mut a = m.lock();
    borrow mut x = a[0];
    borrow mut c = m.lock();           // no other task in sight
    own stolen = c.remove(..);         // takes the contents out behind `x`'s back
    spawn detached |own stolen| { stolen.push(1); };
    x.push(2);                         // `x` now points into the other task's own value
-/
def relockSteal : Stmt :=
  .new 0 ;; mkMutex 1 0 ;; lockM 2 1 ;; .borrow .mut 3 2 ;; lockM 6 1 ;; .pluck 6 ;; .land 0 ;;
  .spawn none 4 [0] [] 5 (change 0 ;; .drop 0 ;; .new 5) ;;
  change 3 ;; .drop 6 ;; .drop 3 ;; .drop 2 ;; .drop 1 ;; await 0 4

/-- one task taking its own lock twice is enough to break the isolation of a background task -/
theorem reentrant_lock_breaks_isolation :
    Goes reentrant 7 relockSteal 0 fun σ => σ.grp 1 ≠ σ.grp 4 ∧ Race σ :=
  goes (on 0 1 8 ++ [(0, 1, []), (0, 1, [0])] ++ on 0 1 9 ++ on 1 4 1) (by decide +kernel) (by decide +kernel)
    ⟨by decide +kernel, race_at 1 3 [] 4 0 [0] .mut (by decide +kernel)⟩

/-- The repair: a task may take a lock again only if every hold, old and new, is a look. All of
    section 5 holds for these rules. -/
def looksOnly : Rules := { strict with relock := .looks }
theorem looksOnly_ok : looksOnly.OK := ⟨.inr ⟨rfl, rfl⟩, rfl, rfl, rfl, rfl⟩
theorem looks_relock_safe {n p r σ} (ha : accepts looksOnly n p r = true) (h : Reach looksOnly (start p r) σ) :
    ¬ Race σ ∧ ¬ TwoOwners σ ∧ ¬ Dangling σ :=
  have s : Safe looksOnly n p r σ := ⟨looksOnly_ok, ha, h⟩
  ⟨no_race s, single_owner s, no_dangling s⟩

/-- and it does let a task look twice: `borrow a = m.look(); borrow b = m.look();` -/
def lookTwice : Stmt := .new 0 ;; mkMutex 1 0 ;; .lock .shr 2 1 ;; .lock .shr 3 1 ;; look_ 2 ;; look_ 3 ;;
  .drop 2 ;; .drop 3 ;; .drop 1 ;; .new 0
example : ∃ σ, Safe looksOnly 4 lookTwice 0 σ ∧ (σ.holds 3).length = 2 :=
  ⟨after looksOnly (on 0 1 10) lookTwice 0, ⟨looksOnly_ok, by decide +kernel, after_reach (by decide +kernel)⟩, by decide +kernel⟩

/-! #### (a′) a reentrant lock that remembers the worker thread, not the task -/

def threadLock : Rules := { strict with relock := .always, byWorker := true }

/-
    spawn detached |own m2| { borrow mut g = m2.lock(); g.push(1); };
    borrow mut h = m.lock();           // the other task was paused while holding the lock,
    h.push(2);                         // and this one runs on the same thread
-/
def threadRace : Stmt :=
  .new 0 ;; mkMutex 1 0 ;; .copy 2 1 ;; .spawn none 3 [2] [] 4 (lockM 5 2 ;; change 5 ;; .drop 5 ;; .drop 2 ;; .new 4) ;;
  lockM 5 1 ;; change 5 ;; .drop 5 ;; .drop 1 ;; await 0 3

theorem thread_lock_races : Goes threadLock 6 threadRace 0 fun σ => σ.grp 1 ≠ σ.grp 4 ∧ Race σ :=
  goes (on 0 1 10 ++ on 0 4 3 ++ on 0 1 3) (by decide +kernel) (by decide +kernel)
    ⟨by decide +kernel, race_at 1 5 [] 4 5 [] .mut (by decide +kernel)⟩

/-! #### (b) a future that can be awaited again and returns the same object -/

def awaitAgain : Rules := { strict with again := true }

/-
    own f = spawn detached { own v = [1]; v };
    own a = await f;
    own b = await f;                   // the same list
    spawn detached |own a| { a.push(1); };
    b.push(2);
-/
def twice : Stmt :=
  .spawn none 1 [] [] 0 (.new 0) ;; await 2 1 ;; await 3 1 ;;
  .spawn none 4 [2] [] 5 (change 2 ;; .drop 2 ;; .new 5) ;; change 3 ;; .drop 3 ;; .drop 1 ;; .drop 4 ;; .new 0

theorem repeated_await_breaks : Goes awaitAgain 6 twice 0 fun σ => TwoOwners σ ∧ σ.grp 1 ≠ σ.grp 4 ∧ Race σ :=
  goes (on 0 1 2 ++ on 1 2 2 ++ on 0 1 11 ++ on 1 4 1) (by decide +kernel) (by decide +kernel)
    ⟨⟨.var (4, 2), .var (1, 3), by decide +kernel, by decide +kernel, by decide +kernel⟩, by decide +kernel,
      race_at 1 3 [0] 4 2 [0] .mut (by decide +kernel)⟩

/-- The repair needs no new rule: `borrow a = await f` looks at the result where it lies, in the future.
    It can be repeated; the future is locked until the looks end. A number or handle can be copied out. -/
def lookAwait : Stmt :=
  .spawn none 1 [] [] 0 (.new 0) ;; .borrow .shr 2 1 ;; .borrow .shr 3 1 ;; look_ 2 ;; look_ 3 ;; .drop 2 ;; .drop 3 ;; await 0 1
example : accepts strict 4 lookAwait 0 = true := by decide +kernel
/-- both looks reach the one result, object 3, inside future 2 -/
example : ∃ σ, Safe strict 4 lookAwait 0 σ ∧ σ.mem (.var (1, 2)) = .ref .shr (.res 2) ∧
    σ.mem (.var (1, 3)) = .ref .shr (.res 2) ∧ σ.mem (.res 2) = .obj 3 :=
  ⟨after strict (on 0 1 2 ++ on 1 2 2 ++ [(0, 1, []), (0, 1, [0]), (0, 1, []), (0, 1, [0])]) lookAwait 0,
    ⟨strict_ok, by decide +kernel, after_reach (by decide +kernel)⟩, by decide +kernel, by decide +kernel, by decide +kernel⟩
/-- it can't be taken out while somebody looks -/
example : accepts strict 4 (.spawn none 1 [] [] 0 (.new 0) ;; .borrow .shr 2 1 ;; await 3 1 ;; look_ 2 ;;
    .drop 2 ;; .drop 3 ;; .new 0) 0 = false := by decide +kernel
/-- copying twice -/
example : accepts strict 4 (.spawn none 1 [] [] 0 (.new 0) ;; .copy 2 1 ;; .copy 3 1 ;; .drop 2 ;; .drop 3 ;;
    .drop 1 ;; .new 0) 0 = true := by decide +kernel

/-! #### (c) a background task that captures a borrow -/

def detachedBorrow : Rules := { strict with capture := true }

/-- `own v = [1];  borrow b = v;  spawn detached |b| { print(b); };  drop v;` -/
def leakBorrow : Stmt :=
  .new 0 ;; .borrow .shr 1 0 ;; .spawn none 2 [1] [] 3 (look_ 1 ;; .drop 1 ;; .new 3) ;; .drop 0 ;; .drop 2 ;; .new 0

theorem detached_borrow_dangles : Goes detachedBorrow 4 leakBorrow 0 Dangling :=
  goes (on 0 1 8) (by decide +kernel) (by decide +kernel) ⟨3, 1, .shr, .var (1, 0), by decide +kernel, by decide +kernel, .inl (by decide +kernel)⟩

/-- before that, the owner may be changing it: `v.push(2)` in place of `drop v` -/
def raceBorrow : Stmt :=
  .new 0 ;; .borrow .shr 1 0 ;; .spawn none 2 [1] [] 3 (look_ 1 ;; .drop 1 ;; .new 3) ;; change 0 ;; .drop 2

theorem detached_borrow_races : Goes detachedBorrow 4 raceBorrow 0 Race :=
  goes (on 0 1 7 ++ on 1 3 1) (by decide +kernel) (by decide +kernel)
    (race_at 1 0 [] 3 1 [] .shr (by decide +kernel))

/-! #### (d) a channel or Mutex whose payload is a borrow -/

def borrowPayload : Rules := { strict with payload := true }

/-- `borrow mut b = v;  c.send(b);  v.push(1);` while the receiver, a background task, does `x.push(2)` -/
def sendBorrow : Stmt :=
  .new 0 ;; .borrow .mut 1 0 ;; .chan 2 ;; .copy 3 2 ;;
  .spawn none 4 [3] [] 5 (recv 6 3 ;; change 6 ;; .drop 6 ;; .drop 3 ;; .new 5) ;;
  send 2 1 ;; change 0 ;; .drop 2 ;; .drop 4

theorem borrow_in_channel_races : Goes borrowPayload 7 sendBorrow 0 fun σ => σ.grp 1 ≠ σ.grp 4 ∧ Race σ :=
  goes (on 0 1 15 ++ on 1 4 5) (by decide +kernel) (by decide +kernel)
    ⟨by decide +kernel, race_at 1 0 [] 4 6 [] .mut (by decide +kernel)⟩

/-- `borrow b = v;  own m = Mutex.new(b);  drop v;`  Every copy of `m` now leads to a value that is gone. -/
def boxBorrow : Stmt := .new 0 ;; .borrow .shr 1 0 ;; mkMutex 2 1 ;; .drop 0 ;; .drop 2 ;; .new 0

theorem borrow_in_mutex_dangles : Goes borrowPayload 3 boxBorrow 0 fun σ =>
    ∃ b m p, σ.mem (.box b) = .ref m p ∧ σ.mem p = .nul :=
  goes (on 0 1 10) (by decide +kernel) (by decide +kernel) ⟨3, .shr, .var (1, 0), by decide +kernel, by decide +kernel⟩

/-! #### (e) a global borrowed for change -/

def mutableGlobal : Rules := { strict with globMut := true }

/-
    immortal table = [[1]];
    function reset() -> void { borrow mut t = table; t = []; }   // signature: nothing
    borrow mut t = table;
    borrow mut row = t[0];
    reset();                           // the caller can't see that this touches `table`
    row.push(2);                       // `row` is gone
-/
def hiddenGlobal : Stmt :=
  .new 0 ;; .load 0 ;; .leak 0 ;; .glob .mut 1 0 ;; .borrow .mut 2 1 ;;
  (.glob .mut 3 0 ;; .pluck 3 ;; .land 4 ;; .drop 4 ;; .drop 3) ;;
  change 2 ;; .drop 2 ;; .drop 1 ;; .new 0

/-- one task, no `spawn` anywhere -/
theorem mutable_global_dangles : Goes mutableGlobal 5 hiddenGlobal 0 fun σ =>
    Dangling σ ∧ ∀ t, σ.st t = .run → t = 1 := by
  refine goes (on 0 1 9 ++ [(0, 1, [0])] ++ on 0 1 9) (by decide +kernel) (by decide +kernel) ⟨?_, ?_⟩
  · refine ⟨1, 2, .mut, .fld 2 0, by decide +kernel, by decide +kernel, .inr ?_⟩
    intro H hH hi
    have none : ∀ P, (after mutableGlobal (on 0 1 9 ++ [(0, 1, [0])] ++ on 0 1 9) hiddenGlobal 0).mem P ≠ .obj 2 := by
      have hm : (after mutableGlobal (on 0 1 9 ++ [(0, 1, [0])] ++ on 0 1 9) hiddenGlobal 0).mem =
          upd (upd (upd (upd (upd (upd (upd (upd (upd (upd (upd (upd (start hiddenGlobal 0).mem
            (.var (1, 0)) (.obj 2)) (.var (1, 0)) .nul) (.wire 1) (.obj 2)) (.wire 1) .nul) (.var (0, 0)) (.obj 2))
            (.var (1, 1)) (.ref .mut (.var (0, 0)))) (.var (1, 2)) (.ref .mut (.fld 2 0)))
            (.var (1, 3)) (.ref .mut (.var (0, 0)))) (.var (0, 0)) .num) (.wire 1) (.obj 2)) (.wire 1) .nul)
            (.var (1, 4)) .nul := by
        have h : ∀ (μ : Mem) (P : Pos) (a b : Val), upd (upd μ P a) P b = upd μ P b := fun μ P a b => upd_upd μ P a b
        rw [← h _ (.var (1, 4)) (.obj 2)]
        rfl
      rw [hm]
      have h0 : ∀ P, (start hiddenGlobal 0).mem P ≠ .obj 2 := by intro P; cases P <;> simp [start]
      intro P e
      by_cases h1 : P = .var (1, 0)
      · subst h1; simp [upd] at e
      by_cases h2 : P = .wire 1
      · subst h2; simp [upd] at e
      by_cases h3 : P = .var (0, 0)
      · subst h3; simp [upd] at e
      simp only [upd, if_neg h1, if_neg h2, if_neg h3] at e
      repeat' split at e
      all_goals first | exact h0 P e | cases e
    cases hi with
    | refl => rcases hH with ⟨_, e⟩ | ⟨_, e, _⟩ <;> cases e
    | step _ c =>
      rcases c with ⟨l, i, e, e'⟩ | ⟨_, _, e'⟩ <;> cases e'
      exact none _ e
  · intro t ht
    replace ht : (if t = 0 then TSt.proc else if t = 1 then TSt.run else TSt.none) = .run := ht
    split at ht
    · cases ht
    · split at ht
      · assumption
      · cases ht

/-! #### the design turns every one of these away

  The two lock programs are accepted, and are safe: there the second `lock()` panics. -/
example : (accepts strict 7 relockRace 0, accepts strict 7 relockSteal 0, accepts strict 6 threadRace 0) = (true, true, true) := by
  decide +kernel
theorem relock_programs_safe {σ} : (Reach strict (start relockRace 0) σ ∨ Reach strict (start relockSteal 0) σ) → ¬ Race σ := by
  rintro (h | h)
  · exact no_race (n := 7) ⟨strict_ok, by decide +kernel, h⟩
  · exact no_race (n := 7) ⟨strict_ok, by decide +kernel, h⟩
example : (accepts strict 6 twice 0, accepts strict 4 leakBorrow 0, accepts strict 4 raceBorrow 0, accepts strict 7 sendBorrow 0,
    accepts strict 3 boxBorrow 0, accepts strict 5 hiddenGlobal 0) = (false, false, false, false, false, false) := by
  decide +kernel

end Examples
end Bg

#print axioms Bg.reach_ok
#print axioms Bg.isolation_direct
#print axioms Bg.isolation
#print axioms Bg.background_isolated
#print axioms Bg.family
#print axioms Bg.no_dangling
#print axioms Bg.single_owner
#print axioms Bg.no_stored_borrow
#print axioms Bg.lock_exclusive
#print axioms Bg.lock_unique
#print axioms Bg.lock_outlives
#print axioms Bg.lock_released
#print axioms Bg.box_one_family
#print axioms Bg.no_race
#print axioms Bg.global_frozen
#print axioms Bg.no_dead_use
#print axioms Bg.process_outlives
#print axioms Bg.Examples.reentrant_lock_races
#print axioms Bg.Examples.reentrant_lock_breaks_isolation
#print axioms Bg.Examples.looks_relock_safe
#print axioms Bg.Examples.thread_lock_races
#print axioms Bg.Examples.repeated_await_breaks
#print axioms Bg.Examples.detached_borrow_dangles
#print axioms Bg.Examples.detached_borrow_races
#print axioms Bg.Examples.borrow_in_channel_races
#print axioms Bg.Examples.borrow_in_mutex_dangles
#print axioms Bg.Examples.mutable_global_dangles
#print axioms Bg.Examples.relock_programs_safe
