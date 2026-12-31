/-
  BAML ownership: structured concurrency is safe under every schedule, on any number of workers.

  Lean 4 (v4.24.0), no Mathlib, no lake:   lean Schedules.lean

  Checks sections 9 and 10 of `../../ownership.md`. `Ownership.lean` treats a task as a set of accesses
  that may overlap. Here tasks have bodies that run step by step, interleaved with each other and with
  their parent, compute with real values, spawn tasks of their own, and are moved between N workers.

  Main theorems
    race_free             no schedule reaches a state where two tasks are about to collide
    no_overlap            the same for N workers whose accesses take time and really overlap
    workers_irrelevant    N ≥ 1 workers reach exactly the states of the one-step-at-a-time semantics
                          (from workers_add_nothing and workers_lose_nothing)
    deterministic, same_end, same_result, same_outcome, workers_same_end
                          every schedule gives the same memory and the same task results
    no_deadlock           until everything is finished, some task can step
    scope_exit, lent_until_exit, lent_respected, borrows_alive
                          a scope ends after its tasks, and only that ends their borrows

  The static rule is `check` in section 4, on a smaller language than `Ownership.lean`, with its own
  proof. Nothing here is imported from that file, and no translation between the two is proved.
    kept     many looks or one change; per field (paths collide when one is a prefix of the other);
             an array is one thing to the checker, whatever the index; a scope holds its tasks'
             borrows to its end, awaited or not; `own` captures move the value; a task can't borrow
             a local of the scope; a loop body is checked against its own earlier passes; `spawn`
             needs a `scope` in the same function; detached tasks borrow nothing
    left out named borrows (`borrow x = ..`), so no closures or views captured by a task; function
             calls and `loans`; `defer`; moving a value into another variable, field or array;
             frozen fields; futures handed to another task; types; `Mutex`, channels, errors,
             cancellation, printing
    looser   a future may be awaited twice, and awaiting an unknown one leaves its register alone.
             The checker accepts more than the doc there, so the theorems cover the doc's programs
             too.
  Each access is one read, one write, or one read-and-change of a place and all below it. Memory is
  sequentially consistent apart from accesses in progress (section 10); a weak hardware memory model
  is not covered. "Same memory" includes cell names, which are (task, count) and so don't depend on
  the schedule.
-/
set_option autoImplicit false
set_option linter.unusedVariables false
set_option linter.unusedSimpArgs false

namespace Sched

/-! ## 1. Places, loans, conflicts -/

abbrev Var  := Nat
abbrev Reg  := Nat
/-- fields and array indexes, outermost first -/
abbrev Path := List Nat
/-- a task's name: the spawn numbers on the way down from the main task, innermost first -/
abbrev Id   := List Nat
/-- a heap cell: the task that made it, and how many it had made before. -/
abbrev Addr := Id × Nat
/-- the contents of a place: a number at every path below it -/
abbrev Tree := Path → Nat
abbrev Regs := Reg → Nat

/-- `shr` is a look, `mut` a change. -/
inductive Mode | shr | mut
deriving DecidableEq, Repr

/-- "mode `m` on the place `r.p`". Used for accesses and for borrows; `R` is `Var` in the checker
    and `Addr` at run time. -/
structure Ln (R : Type) where
  m : Mode
  r : R
  p : Path
deriving DecidableEq, Repr

/-- one path is a prefix of the other: same field, or a part of it -/
def ov (a b : Path) : Prop := a <+: b ∨ b <+: a
instance (a b : Path) : Decidable (ov a b) := by unfold ov; infer_instance

/-- Many looks or one change: same root, overlapping paths, at least one is a change. -/
def Conf {R : Type} (a b : Ln R) : Prop := a.r = b.r ∧ ov a.p b.p ∧ (a.m = .mut ∨ b.m = .mut)
instance {R : Type} [DecidableEq R] (a b : Ln R) : Decidable (Conf a b) := by
  unfold Conf; infer_instance

/-- having `l` is enough to do `a` -/
def Le {R : Type} (a l : Ln R) : Prop := a.r = l.r ∧ l.p <+: a.p ∧ (a.m = .shr ∨ l.m = .mut)
instance {R : Type} [DecidableEq R] (a b : Ln R) : Decidable (Le a b) := by
  unfold Le; infer_instance

/-! ## 2. Programs -/

/-- Register functions are arbitrary (pure) functions, so the theorems hold for any arithmetic.
    `sfx` computes the part of the place the compiler can't see (`[i].name`), from registers. -/
inductive Stmt
  | skip
  | set (r : Reg) (f : Regs → Nat)
  /-- `r = f(x.p[..])` -/
  | read (r : Reg) (x : Var) (p : Path) (sfx : Regs → Path) (f : Regs → Tree → Nat)
  /-- `x.p[..] = g(x.p[..])`: assignment, `push`, `+=` -/
  | write (x : Var) (p : Path) (sfx : Regs → Path) (g : Regs → Tree → Tree)
  | seq (a b : Stmt)
  | ite (c : Regs → Bool) (a b : Stmt)
  | while (c : Regs → Bool) (b : Stmt)
  /-- `{ own x = g; b }`: `x` ends (and is wiped) at the end, unless it was given away -/
  | decl (x : Var) (g : Regs → Tree) (b : Stmt)
  /-- `scope { b }` -/
  | scope (b : Stmt)
  /-- `own f = spawn |bs, own os| { b }`, or `spawn detached` if `det`. Registers are copied in. -/
  | spawn (f : Var) (det : Bool) (bs : List (Ln Var)) (os : List Var) (b : Stmt)
  /-- `r = await f`; a task's result is its register 0 -/
  | await (r : Reg) (f : Var)

/-! ## 3. Running: one step of one task -/

/-- What is left to do: statements, `free x` at the end of a block, `pop` at the end of a scope. -/
inductive Item
  | run (s : Stmt)
  | free (x : Var)
  | pop

/-- A scope's record of one task: its name, and the borrows the scope holds for it. -/
structure Kid where
  id   : Id
  lent : List (Ln Addr)

structure Thread where
  code   : List Item
  regs   : Regs
  /-- the values this task owns now -/
  own    : Var → Option Addr
  /-- every other pointer it can name: captures, and stale pointers to values it gave away -/
  bor    : Var → Option Addr
  futs   : Var → Option Id
  /-- open scopes, innermost first -/
  frames : List (List Kid)
  nextA  : Nat
  nextC  : Nat
  /-- the borrows it was spawned with (never read by a step) -/
  caps   : List (Ln Addr)
  det    : Bool

def fset {α β : Type} [DecidableEq α] (f : α → β) (a : α) (b : β) : α → β :=
  fun x => if x = a then b else f x

def Thread.addr (th : Thread) (x : Var) : Option Addr :=
  match th.own x with
  | some a => some a
  | none => th.bor x

/-- The next thing a task does. It depends on the task's own state only. -/
inductive Op
  | tau (th : Thread)
  | rd (a : Addr) (p : Path) (k : Tree → Thread)
  | wr (a : Addr) (p : Path) (g : Tree → Tree) (th : Thread)
  | spawn (n : Nat) (th ch : Thread)
  /-- blocked until all of `cs` have finished; then sees their results -/
  | wait (cs : List Id) (k : List Nat → Thread)

/-- the memory access an operation makes -/
def Op.acc : Op → Option (Ln Addr)
  | .rd a p _ => some ⟨.shr, a, p⟩
  | .wr a p _ _ => some ⟨.mut, a, p⟩
  | _ => none

def pushKid (k : Kid) : List (List Kid) → List (List Kid)
  | [] => []
  | F :: Fs => (k :: F) :: Fs

/-- the pointers a closure captures -/
def Thread.real (th : Thread) (bs : List (Ln Var)) : List (Ln Addr) :=
  bs.filterMap fun l => (th.addr l.r).map fun a => ⟨l.m, a, l.p⟩

def Thread.child (th : Thread) (det : Bool) (bs : List (Ln Var)) (os : List Var) (b : Stmt) : Thread :=
  { code := .run b :: os.map .free
    regs := th.regs
    own := fun y => if y ∈ os then th.own y else none
    bor := fun y => if y ∈ os then none else th.addr y
    futs := fun _ => none
    frames := [], nextA := 0, nextC := 0
    caps := th.real bs, det := det }

/-- the spawning task afterwards: what it gave away is only a stale pointer now -/
def Thread.after (t : Id) (th : Thread) (k : List Item) (f : Var) (det : Bool) (bs : List (Ln Var))
    (os : List Var) : Thread :=
  { th with
    code := k
    own := fun y => if y ∈ os then none else th.own y
    bor := fun y => if y ∈ os then th.addr y else th.bor y
    futs := fset th.futs f (some (th.nextC :: t))
    frames := if det then th.frames else pushKid ⟨th.nextC :: t, th.real bs⟩ th.frames
    nextC := th.nextC + 1 }

def next (t : Id) (th : Thread) : Option Op :=
  match th.code with
  | [] => none
  | .free x :: k =>
    match th.own x with
    | none => some (.tau { th with code := k })
    | some a => some (.wr a [] (fun _ _ => 0) { th with code := k, own := fset th.own x none })
  | .pop :: k =>
    some (.wait ((th.frames.headD []).map Kid.id) fun _ => { th with code := k, frames := th.frames.tail })
  | .run s :: k =>
    match s with
    | .skip => some (.tau { th with code := k })
    | .set r f => some (.tau { th with code := k, regs := fset th.regs r (f th.regs) })
    | .read r x p sfx f =>
      match th.addr x with
      | none => some (.tau { th with code := k })
      | some a => some (.rd a (p ++ sfx th.regs) fun v =>
          { th with code := k, regs := fset th.regs r (f th.regs v) })
    | .write x p sfx g =>
      match th.addr x with
      | none => some (.tau { th with code := k })
      | some a => some (.wr a (p ++ sfx th.regs) (g th.regs) { th with code := k })
    | .seq a b => some (.tau { th with code := .run a :: .run b :: k })
    | .ite c a b => some (.tau { th with code := .run (if c th.regs then a else b) :: k })
    | .while c b => some (.tau { th with
        code := if c th.regs then .run b :: .run (.while c b) :: k else k })
    | .decl x g b => some (.tau { th with
        code := .run (.write x [] (fun _ => []) fun rs _ => g rs) :: .run b :: .free x :: k
        own := fset th.own x (some (t, th.nextA)), nextA := th.nextA + 1 })
    | .scope b => some (.tau { th with code := .run b :: .pop :: k, frames := [] :: th.frames })
    | .spawn f det bs os b => some (.spawn th.nextC (th.after t k f det bs os) (th.child det bs os b))
    | .await r f =>
      match th.futs f with
      | none => some (.tau { th with code := k })
      | some c => some (.wait [c] fun vs => { th with code := k, regs := fset th.regs r (vs.headD 0) })

abbrev Mem := Addr → Path → Nat

structure Config where
  thr : Id → Option Thread
  mem : Mem

def obs (mem : Mem) (a : Addr) (p : Path) : Tree := fun s => mem a (p ++ s)
def put (mem : Mem) (a : Addr) (p : Path) (v : Tree) : Mem :=
  fun b q => if b = a ∧ p <+: q then v (q.drop p.length) else mem b q

def doneB (T : Id → Option Thread) (t : Id) : Bool :=
  match T t with
  | some th => th.code.isEmpty
  | none => false

def result (T : Id → Option Thread) (t : Id) : Nat :=
  match T t with
  | some th => th.regs 0
  | none => 0

def exec (C : Config) (t : Id) : Op → Option Config
  | .tau th => some { C with thr := fset C.thr t (some th) }
  | .rd a p k => some { C with thr := fset C.thr t (some (k (obs C.mem a p))) }
  | .wr a p g th => some { thr := fset C.thr t (some th), mem := put C.mem a p (g (obs C.mem a p)) }
  | .spawn n th ch => some { C with thr := fset (fset C.thr t (some th)) (n :: t) (some ch) }
  | .wait cs k => if cs.all (doneB C.thr) then
      some { C with thr := fset C.thr t (some (k (cs.map (result C.thr)))) } else none

def opOf (C : Config) (t : Id) : Option Op := (C.thr t).bind (next t)

/-- Task `t` does its next step. `none`: no such task, finished, or waiting. -/
def step (C : Config) (t : Id) : Option Config := (opOf C t).bind (exec C t)

/-- any schedule: at every point, any task that can step may be the one that does -/
inductive Steps : Nat → Config → Config → Prop
  | refl {C} : Steps 0 C C
  | cons {n C D E t} : step C t = some D → Steps n D E → Steps (n + 1) C E

def Reach (C D : Config) : Prop := ∃ n, Steps n C D

/-- The main task is `[]`. It owns the program's inputs `xs`, with contents `mem0`. -/
def start (xs : List Var) (mem0 : Var → Tree) (rs : Regs) (p : Stmt) : Config where
  thr := fun t => if t = [] then some
    { code := [.run p], regs := rs
      own := fun x => if x ∈ xs then some ([], x) else none
      bor := fun _ => none, futs := fun _ => none, frames := []
      nextA := xs.foldr (fun x n => max (x + 1) n) 0, nextC := 0, caps := [], det := true } else none
  mem := fun a => if a.1 = [] ∧ a.2 ∈ xs then mem0 a.2 else fun _ => 0

/-! ## 4. The static rule -/

/-- the borrows `s` leaves with the scope around it: they add up, and only the scope's end ends them -/
def loans : Stmt → List (Ln Var)
  | .seq a b => loans a ++ loans b
  | .ite _ a b => loans a ++ loans b
  | .while _ b => loans b
  | .decl _ _ b => loans b
  | .spawn _ _ bs _ _ => bs
  | _ => []

/-- may this task do `a` at all: it owns the value, or captured enough -/
def may (B : List (Ln Var)) (O : List Var) (a : Ln Var) : Bool :=
  decide (a.r ∈ O) || B.any fun l => decide (Le a l)

/-- nothing in `L` is in the way -/
def noConf (L : List (Ln Var)) (a : Ln Var) : Bool := L.all fun l => decide (¬ Conf a l)

/-- no two captures of one closure collide -/
def compat : List (Ln Var) → Bool
  | [] => true
  | b :: bs => noConf bs b && compat bs

/-- `check B sc s O L`: in a task that captured the borrows `B`, inside a `scope` or not (`sc`), with
    the owned names `O` and the borrows `L` held by open scopes, is `s` fine? Gives the names still
    owned afterwards. -/
def check (B : List (Ln Var)) (sc : Bool) : Stmt → List Var → List (Ln Var) → Option (List Var)
  | .skip, O, _ => some O
  | .set _ _, O, _ => some O
  | .read _ x p _ _, O, L => if may B O ⟨.shr, x, p⟩ && noConf L ⟨.shr, x, p⟩ then some O else none
  | .write x p _ _, O, L => if may B O ⟨.mut, x, p⟩ && noConf L ⟨.mut, x, p⟩ then some O else none
  | .seq a b, O, L => (check B sc a O L).bind fun O' => check B sc b O' (L ++ loans a)
  | .ite _ a b, O, L => (check B sc a O L).bind fun Oa => (check B sc b O L).bind fun Ob =>
      some (Oa.filter (· ∈ Ob))
  -- the body is checked with its own spawns already running, and may not give away outer names
  | .while _ b, O, L => (check B sc b O (L ++ loans b)).bind fun O' =>
      if O.all (· ∈ O') then some O else none
  -- no shadowing; at the end nothing of `x` may be lent
  | .decl x _ b, O, L => if x ∉ O ∧ B.all (·.r ≠ x) then
      (check B sc b (x :: O) L).bind fun O' =>
        if noConf (L ++ loans b) ⟨.mut, x, []⟩ then some (O'.filter (· ≠ x)) else none
    else none
  | .scope b, O, L => check B true b O L
  | .spawn _ det bs os b, O, L =>
      if (if det then bs.isEmpty else sc) && compat bs &&
         bs.all (fun l => may B O l && noConf L l && decide (l.r ∉ os)) &&
         os.all (fun y => decide (y ∈ O) && noConf L ⟨.mut, y, []⟩) &&
         (check bs false b os []).isSome
      then some (O.filter (· ∉ os)) else none
  | .await _ _, O, _ => some O

/-- `p` is accepted as a main program with inputs `xs`. -/
def accepts (xs : List Var) (p : Stmt) : Bool := (check [] false p xs []).isSome

/-! ## 5. What a task may touch right now -/

/-- the places a running task has any claim to: what it owns and what it borrowed -/
def Cov (th : Thread) (a : Ln Addr) : Prop := (∃ x, th.own x = some a.r) ∨ ∃ l ∈ th.caps, Le a l

theorem le_conf {R : Type} {a l b : Ln R} (h : Le a l) (c : Conf a b) : Conf l b := by
  obtain ⟨h1, h2, h3⟩ := h
  obtain ⟨c1, c2, c3⟩ := c
  refine ⟨h1 ▸ c1, ?_, ?_⟩
  · rcases c2 with c2 | c2
    · exact .inl (h2.trans c2)
    · exact List.prefix_or_prefix_of_prefix h2 c2
  · rcases c3 with c3 | c3
    · rcases h3 with h3 | h3
      · rw [c3] at h3; cases h3
      · exact .inl h3
    · exact .inr c3

theorem Conf.symm {R : Type} {a b : Ln R} (c : Conf a b) : Conf b a :=
  ⟨c.1.symm, Or.symm c.2.1, Or.symm c.2.2⟩

theorem Le.trans {R : Type} {a b c : Ln R} (h : Le a b) (k : Le b c) : Le a c := by
  obtain ⟨h1, h2, h3⟩ := h
  obtain ⟨k1, k2, k3⟩ := k
  refine ⟨h1.trans k1, k2.trans h2, ?_⟩
  rcases h3 with h3 | h3
  · exact .inl h3
  · rcases k3 with k3 | k3
    · rw [h3] at k3; cases k3
    · exact .inr k3

theorem Cov.le {th : Thread} {a b : Ln Addr} (h : Le a b) (c : Cov th b) : Cov th a := by
  rcases c with ⟨x, hx⟩ | ⟨l, hl, hle⟩
  · exact .inl ⟨x, by rw [hx, h.1]⟩
  · exact .inr ⟨l, hl, h.trans hle⟩

theorem noConf_iff {L : List (Ln Var)} {a : Ln Var} : noConf L a = true ↔ ∀ l ∈ L, ¬ Conf a l := by
  simp [noConf]

/-! ### the checker's view of code that is partly run -/

def addL (l : List (Ln Var)) : List (List (Ln Var)) → List (List (Ln Var))
  | [] => []
  | L :: Ls => (L ++ l) :: Ls

/-- The rest of a task's code is accepted, with owned names `O` and one list of borrows per open scope. -/
def OkCode (B : List (Ln Var)) : List Item → List Var → List (List (Ln Var)) → Prop
  | [], _, Ls => Ls = []
  | .run s :: k, O, Ls => ∃ O' O'', check B (!Ls.isEmpty) s O Ls.flatten = some O' ∧
      (∀ x ∈ O'', x ∈ O') ∧ OkCode B k O'' (addL (loans s) Ls)
  | .free x :: k, O, Ls => noConf Ls.flatten ⟨.mut, x, []⟩ = true ∧ OkCode B k (O.filter (· ≠ x)) Ls
  | .pop :: k, O, Ls => ∃ L Ls', Ls = L :: Ls' ∧ OkCode B k O Ls'

theorem noConf_mono {L L1 : List (Ln Var)} {a} (h : ∀ l ∈ L1, l ∈ L) (c : noConf L a = true) :
    noConf L1 a = true := by
  rw [noConf_iff] at *; exact fun l hl => c l (h l hl)

/-- fewer borrows held: still accepted, with the same result -/
theorem check_mono (s : Stmt) : ∀ {B sc O L L1 O'}, (∀ l ∈ L1, l ∈ L) → check B sc s O L = some O' →
    check B sc s O L1 = some O' := by
  induction s with
  | skip => intro B sc O L L1 O' h c; exact c
  | set => intro B sc O L L1 O' h c; exact c
  | await => intro B sc O L L1 O' h c; exact c
  | read r x p sfx f =>
    intro B sc O L L1 O' h c
    simp only [check, Bool.and_eq_true, Option.ite_none_right_eq_some] at c ⊢
    exact ⟨⟨c.1.1, noConf_mono h c.1.2⟩, c.2⟩
  | write x p sfx g =>
    intro B sc O L L1 O' h c
    simp only [check, Bool.and_eq_true, Option.ite_none_right_eq_some] at c ⊢
    exact ⟨⟨c.1.1, noConf_mono h c.1.2⟩, c.2⟩
  | seq a b iha ihb =>
    intro B sc O L L1 O' h c
    simp only [check, Option.bind_eq_some_iff] at c ⊢
    obtain ⟨Oa, ha, hb⟩ := c
    exact ⟨Oa, iha h ha, ihb (by simp only [List.mem_append]; intro l hl; exact hl.imp (h l) id) hb⟩
  | ite c a b iha ihb =>
    intro B sc O L L1 O' h c
    simp only [check, Option.bind_eq_some_iff] at c ⊢
    obtain ⟨Oa, ha, Ob, hb, e⟩ := c
    exact ⟨Oa, iha h ha, Ob, ihb h hb, e⟩
  | «while» c b ih =>
    intro B sc O L L1 O' h c
    simp only [check, Option.bind_eq_some_iff] at c ⊢
    obtain ⟨Oa, ha, e⟩ := c
    exact ⟨Oa, ih (by simp only [List.mem_append]; intro l hl; exact hl.imp (h l) id) ha, e⟩
  | decl x g b ih =>
    intro B sc O L L1 O' h c
    simp only [check, Option.ite_none_right_eq_some, Option.bind_eq_some_iff] at c ⊢
    obtain ⟨h0, Oa, ha, h1, e⟩ := c
    exact ⟨h0, Oa, ih h ha, noConf_mono
      (by simp only [List.mem_append]; intro l hl; exact hl.imp (h l) id) h1, e⟩
  | scope b ih => intro B sc O L L1 O' h c; exact ih (B := B) (sc := true) h c
  | spawn f det bs os b ih =>
    intro B sc O L L1 O' h c
    simp only [check, Bool.and_eq_true, Option.ite_none_right_eq_some, List.all_eq_true] at c ⊢
    obtain ⟨⟨⟨⟨⟨h1, h2⟩, h3⟩, h4⟩, h5⟩, e⟩ := c
    exact ⟨⟨⟨⟨⟨h1, h2⟩, fun l hl => ⟨⟨(h3 l hl).1.1, noConf_mono h (h3 l hl).1.2⟩, (h3 l hl).2⟩⟩,
      fun y hy => ⟨(h4 y hy).1, noConf_mono h (h4 y hy).2⟩⟩, h5⟩, e⟩

def LsSub : List (List (Ln Var)) → List (List (Ln Var)) → Prop
  | [], [] => True
  | A :: As, B :: Bs => (∀ l ∈ A, l ∈ B) ∧ LsSub As Bs
  | _, _ => False

theorem LsSub.refl : ∀ A, LsSub A A
  | [] => trivial
  | _ :: As => ⟨fun _ h => h, LsSub.refl As⟩

theorem LsSub.flat : ∀ {A B}, LsSub A B → ∀ l ∈ A.flatten, l ∈ B.flatten
  | [], [], _, l, h => h
  | A :: As, B :: Bs, h, l, hl => by
    simp only [List.flatten_cons, List.mem_append] at hl ⊢
    exact hl.imp (h.1 l) (LsSub.flat h.2 l)

theorem LsSub.empty : ∀ {A B}, LsSub A B → A.isEmpty = B.isEmpty
  | [], [], _ => rfl
  | _ :: _, _ :: _, _ => rfl

theorem LsSub.add {l l' : List (Ln Var)} (hl : ∀ x ∈ l, x ∈ l') : ∀ {A B}, LsSub A B → LsSub (addL l A) (addL l' B)
  | [], [], _ => trivial
  | A :: As, B :: Bs, h => ⟨by
      simp only [List.mem_append]; intro x hx; exact hx.imp (h.1 x) (hl x), h.2⟩

theorem okCode_mono {B} : ∀ k {O A A'}, LsSub A' A → OkCode B k O A → OkCode B k O A'
  | [], O, A, A', h, c => by
    simp only [OkCode] at c ⊢; subst c
    cases A' with
    | nil => rfl
    | cons => exact h.elim
  | .run s :: k, O, A, A', h, ⟨O', O'', h1, h2, h3⟩ =>
    ⟨O', O'', by rw [h.empty]; exact check_mono s h.flat h1, h2,
      okCode_mono k (h.add fun _ hx => hx) h3⟩
  | .free x :: k, O, A, A', h, c => ⟨noConf_mono h.flat c.1, okCode_mono k h c.2⟩
  | .pop :: k, O, A, A', h, ⟨L, Ls, e, c⟩ => by
    subst e
    cases A' with
    | nil => exact h.elim
    | cons L' Ls' => exact ⟨L', Ls', rfl, okCode_mono k h.2 c⟩

theorem mem_flat_add {l : List (Ln Var)} {x} : ∀ {A}, x ∈ (addL l A).flatten → x ∈ A.flatten ∨ x ∈ l
  | [], h => .inl h
  | A :: As, h => by
    simp only [addL, List.flatten_cons, List.mem_append] at h ⊢
    rcases h with (h | h) | h <;> simp [h]

theorem addL_empty (l : List (Ln Var)) (A) : (addL l A).isEmpty = A.isEmpty := by cases A <;> rfl

theorem addL_nil (A) : addL [] A = A := by cases A <;> simp [addL]

theorem addL_add (l l' : List (Ln Var)) (A) : addL l' (addL l A) = addL (l ++ l') A := by
  cases A <;> simp [addL]

/-! ## 6. The invariant

  `Loc`: what holds inside one task. `WF`: what holds of the whole configuration. -/

/-- a name reaches this cell -/
def Named (th : Thread) (x : Var) (a : Addr) : Prop := th.own x = some a ∨ th.bor x = some a

/-- every borrow a scope really holds is in the checker's list for that scope -/
def FRel (th : Thread) : List (List Kid) → List (List (Ln Var)) → Prop
  | [], [] => True
  | F :: Fs, L :: Ls => (∀ k ∈ F, ∀ l ∈ k.lent, ∀ x, Named th x l.r → ⟨l.m, x, l.p⟩ ∈ L) ∧ FRel th Fs Ls
  | _, _ => False

theorem FRel.flat {th : Thread} : ∀ {Fs Ls}, FRel th Fs Ls → ∀ k ∈ Fs.flatten, ∀ l ∈ k.lent, ∀ x,
    Named th x l.r → ⟨l.m, x, l.p⟩ ∈ Ls.flatten
  | [], [], _, k, hk => by simp at hk
  | F :: Fs, L :: Ls, h, k, hk => by
    intro l hl x hx
    simp only [List.flatten_cons, List.mem_append] at hk ⊢
    rcases hk with hk | hk
    · exact .inl (h.1 k hk l hl x hx)
    · exact .inr (FRel.flat h.2 k hk l hl x hx)

theorem FRel.imp {th th' : Thread} : ∀ {Fs Ls},
    (∀ k ∈ Fs.flatten, ∀ l ∈ k.lent, ∀ x, Named th' x l.r → Named th x l.r) →
    FRel th Fs Ls → FRel th' Fs Ls
  | [], [], _, _ => trivial
  | F :: Fs, L :: Ls, hi, h => by
    simp only [List.flatten_cons, List.mem_append] at hi
    exact ⟨fun k hk l hl x hx => h.1 k hk l hl x (hi k (.inl hk) l hl x hx),
      FRel.imp (fun k hk => hi k (.inr hk)) h.2⟩

theorem FRel.add {th : Thread} (l : List (Ln Var)) : ∀ {Fs Ls}, FRel th Fs Ls → FRel th Fs (addL l Ls)
  | [], [], _ => trivial
  | F :: Fs, L :: Ls, h => ⟨fun k hk m hm x hx => List.mem_append_left _ (h.1 k hk m hm x hx), h.2⟩

/-- the checker's state fits the task's state -/
structure Fits (th : Thread) (B : List (Ln Var)) (O : List Var) (Ls : List (List (Ln Var))) : Prop where
  bor : ∀ b ∈ B, th.own b.r = none ∧ ∃ a, th.bor b.r = some a ∧ ⟨b.m, a, b.p⟩ ∈ th.caps
  own : ∀ x ∈ O, ∃ a, th.own x = some a
  frames : FRel th th.frames Ls

structure Loc (th : Thread) : Prop where
  chk : ∃ B O Ls, OkCode B th.code O Ls ∧ Fits th B O Ls
  ownInj : ∀ x y a, th.own x = some a → th.own y = some a → x = y
  borInj : ∀ x y a, th.bor x = some a → th.bor y = some a → x = y
  disj : ∀ x y a, th.own x = some a → th.bor y ≠ some a
  capOwn : ∀ x a, th.own x = some a → ∀ l ∈ th.caps, l.r ≠ a

theorem Loc.namedInj {th : Thread} (h : Loc th) {x y a} (hx : Named th x a) (hy : Named th y a) : x = y := by
  rcases hx with hx | hx <;> rcases hy with hy | hy
  · exact h.ownInj _ _ _ hx hy
  · exact absurd hy (h.disj _ _ _ hx)
  · exact absurd hx (h.disj _ _ _ hy)
  · exact h.borInj _ _ _ hx hy

theorem addr_named {th : Thread} {x a} (h : th.addr x = some a) : Named th x a := by
  unfold Thread.addr at h
  split at h
  · next e => exact .inl (e.trans h)
  · exact .inr h

/-- a statically allowed use is covered, and hits no borrow held by an open scope -/
theorem use_ok {th : Thread} {B O Ls} (hf : Fits th B O Ls) {b : Ln Var} (hm : may B O b = true) {a}
    (ha : th.addr b.r = some a) (s : Path) (hn : noConf Ls.flatten b = true) :
    Cov th ⟨b.m, a, b.p ++ s⟩ ∧ ∀ k ∈ th.frames.flatten, ∀ l ∈ k.lent, ¬ Conf ⟨b.m, a, b.p ++ s⟩ l := by
  constructor
  · simp only [may, Bool.or_eq_true, decide_eq_true_eq, List.any_eq_true] at hm
    rcases hm with hm | ⟨l, hl, h1, h2, h3⟩
    · obtain ⟨a', e⟩ := hf.own _ hm
      simp only [Thread.addr, e, Option.some.injEq] at ha
      exact .inl ⟨b.r, by simp [e, ha]⟩
    · obtain ⟨e0, a', e, hc⟩ := hf.bor l hl
      rw [← h1] at e0 e
      simp only [Thread.addr, e0, e, Option.some.injEq] at ha
      subst ha
      exact .inr ⟨_, hc, rfl, h2.trans (List.prefix_append _ _), h3⟩
  · intro k hk l hl c
    have hs := hf.frames.flat k hk l hl b.r (by rw [← c.1]; exact addr_named ha)
    refine noConf_iff.1 hn _ hs ⟨rfl, ?_, c.2.2⟩
    rcases c.2.1 with c | c
    · exact .inl ((List.prefix_append _ _).trans c)
    · exact List.prefix_or_prefix_of_prefix (List.prefix_append _ _) c

/-- cells that already exist -/
def Known (T : Id → Option Thread) (a : Addr) : Prop := ∃ th, T a.1 = some th ∧ a.2 < th.nextA

/-- every cell this task mentions -/
def Mentions (th : Thread) (a : Addr) : Prop :=
  (∃ x, Named th x a) ∨ (∃ l ∈ th.caps, l.r = a) ∨ ∃ k ∈ th.frames.flatten, ∃ l ∈ k.lent, l.r = a

def Live (T : Id → Option Thread) (t : Id) (th : Thread) : Prop := T t = some th ∧ th.code ≠ []

structure WF (T : Id → Option Thread) : Prop where
  loc : ∀ t th, T t = some th → Loc th
  known : ∀ t th, T t = some th → ∀ a, Mentions th a → Known T a
  kids : ∀ t th, T t = some th → ∀ k ∈ th.frames.flatten, ∃ n, k.id = n :: t ∧ ∃ ch, T k.id = some ch
  futs : ∀ t th, T t = some th → ∀ f c, th.futs f = some c → ∃ n, c = n :: t ∧ ∃ ch, T c = some ch
  par : ∀ n t ch, T (n :: t) = some ch → ∃ th, T t = some th ∧ n < th.nextC
  /-- a running task is held by an open scope of the task that spawned it, together with its
      borrows, which its parent can still reach; or it is detached and has no borrows -/
  held : ∀ n t ch th, Live T (n :: t) ch → T t = some th →
    if ch.det then ch.caps = [] else
      ⟨n :: t, ch.caps⟩ ∈ th.frames.flatten ∧ ∀ l ∈ ch.caps, Cov th l
  /-- one owner -/
  owner : ∀ t u th uh, T t = some th → T u = some uh → t ≠ u → ∀ x y a, th.own x = some a → uh.own y ≠ some a
  /-- running siblings hold no colliding borrows -/
  sibs : ∀ n m t c d, Live T (n :: t) c → Live T (m :: t) d → n ≠ m → ∀ l ∈ c.caps, ∀ k ∈ d.caps, ¬ Conf l k
  fin : ∃ ids : List Id, ∀ t th, T t = some th → t ∈ ids
  top : ∀ th, T [] = some th → th.caps = []

/-! ### a step by one task that spawns nothing -/

theorem fset_eq {α β : Type} [DecidableEq α] (f : α → β) (a : α) (b : β) : fset f a b a = b := by simp [fset]
theorem fset_ne {α β : Type} [DecidableEq α] (f : α → β) {a x : α} (b : β) (h : x ≠ a) : fset f a b x = f x := by
  simp [fset, h]

/-- what a non-spawning step may change -/
structure Evolves (T : Id → Option Thread) (t : Id) (th th' : Thread) : Prop where
  loc : Loc th'
  live : th.code ≠ []
  caps : th'.caps = th.caps
  det : th'.det = th.det
  nextA : th.nextA ≤ th'.nextA
  nextC : th'.nextC = th.nextC
  futs : th'.futs = th.futs
  names : ∀ a, Mentions th' a → Mentions th a ∨ (a = (t, th.nextA) ∧ th.nextA < th'.nextA)
  sub : ∀ k ∈ th'.frames.flatten, k ∈ th.frames.flatten
  keep : ∀ k ∈ th.frames.flatten, ∀ ch, Live T k.id ch →
    k ∈ th'.frames.flatten ∧ ∀ l ∈ k.lent, Cov th l → Cov th' l
  own : ∀ x a, th'.own x = some a → (∃ y, th.own y = some a) ∨ a = (t, th.nextA)

theorem wf_evolve {T t th th'} (h : WF T) (ht : T t = some th) (e : Evolves T t th th') :
    WF (fset T t (some th')) := by
  have look : ∀ u uh, fset T t (some th') u = some uh → (u = t ∧ uh = th') ∨ (u ≠ t ∧ T u = some uh) := by
    intro u uh hu
    by_cases hut : u = t
    · subst hut; rw [fset_eq] at hu; exact .inl ⟨rfl, (Option.some.inj hu).symm⟩
    · rw [fset_ne _ _ hut] at hu; exact .inr ⟨hut, hu⟩
  have ex : ∀ u uh, T u = some uh → ∃ uh', fset T t (some th') u = some uh' := by
    intro u uh hu
    by_cases hut : u = t
    · subst hut; exact ⟨th', fset_eq _ _ _⟩
    · exact ⟨uh, by rw [fset_ne _ _ hut]; exact hu⟩
  have old : ∀ u uh, Live (fset T t (some th')) u uh → ∃ uh0, Live T u uh0 ∧ uh0.caps = uh.caps ∧ uh0.det = uh.det := by
    intro u uh ⟨hu, hl⟩
    rcases look u uh hu with ⟨rfl, rfl⟩ | ⟨_, hu⟩
    · exact ⟨th, ⟨ht, e.live⟩, e.caps.symm, e.det.symm⟩
    · exact ⟨uh, ⟨hu, hl⟩, rfl, rfl⟩
  have kn : ∀ a, Known T a → Known (fset T t (some th')) a := by
    intro a ⟨uh, hu, hn⟩
    by_cases hut : a.1 = t
    · rw [hut, ht] at hu; cases hu
      exact ⟨th', by rw [hut, fset_eq], Nat.lt_of_lt_of_le hn e.nextA⟩
    · exact ⟨uh, by rw [fset_ne _ _ hut]; exact hu, hn⟩
  constructor
  · intro u uh hu
    rcases look u uh hu with ⟨rfl, rfl⟩ | ⟨_, hu⟩
    · exact e.loc
    · exact h.loc u uh hu
  · intro u uh hu a ha
    rcases look u uh hu with ⟨rfl, rfl⟩ | ⟨_, hu⟩
    · rcases e.names a ha with ha | ⟨rfl, hn⟩
      · exact kn a (h.known _ _ ht a ha)
      · exact ⟨_, fset_eq _ _ _, hn⟩
    · exact kn a (h.known u uh hu a ha)
  · intro u uh hu k hk
    rcases look u uh hu with ⟨rfl, rfl⟩ | ⟨_, hu⟩
    · obtain ⟨n, h1, ch, h2⟩ := h.kids _ _ ht k (e.sub k hk)
      exact ⟨n, h1, ex _ _ h2⟩
    · obtain ⟨n, h1, ch, h2⟩ := h.kids _ _ hu k hk
      exact ⟨n, h1, ex _ _ h2⟩
  · intro u uh hu f c hk
    rcases look u uh hu with ⟨rfl, rfl⟩ | ⟨_, hu⟩
    · rw [e.futs] at hk
      obtain ⟨n, h1, ch, h2⟩ := h.futs _ _ ht f c hk
      exact ⟨n, h1, ex _ _ h2⟩
    · obtain ⟨n, h1, ch, h2⟩ := h.futs _ _ hu f c hk
      exact ⟨n, h1, ex _ _ h2⟩
  · intro n u ch hu
    have : ∃ c0, T (n :: u) = some c0 := by
      rcases look _ _ hu with ⟨e1, _⟩ | ⟨_, hu⟩
      · exact ⟨th, e1 ▸ ht⟩
      · exact ⟨ch, hu⟩
    obtain ⟨c0, h0⟩ := this
    obtain ⟨uh, h1, h2⟩ := h.par n u c0 h0
    by_cases hut : u = t
    · subst hut; rw [ht] at h1; cases h1
      exact ⟨th', fset_eq _ _ _, by rw [e.nextC]; exact h2⟩
    · exact ⟨uh, by rw [fset_ne _ _ hut]; exact h1, h2⟩
  · intro n u ch uh hc hu
    obtain ⟨c0, hc0, e1, e2⟩ := old _ _ hc
    rw [← e1, ← e2]
    rcases look u uh hu with ⟨rfl, rfl⟩ | ⟨_, hu⟩
    · have := h.held n u c0 th hc0 ht
      split at this
      · next hd => rw [if_pos hd]; exact this
      · next hd =>
        rw [if_neg hd]
        have k := e.keep _ this.1 c0 hc0
        exact ⟨k.1, fun l hl => k.2 l hl (this.2 l hl)⟩
    · exact h.held n u c0 uh hc0 hu
  · intro u v uh vh hu hv huv x y a hx hy
    -- a cell just made by `t` is owned by nobody else
    have fresh : ∀ w wh z, T w = some wh → wh.own z ≠ some (t, th.nextA) := by
      intro w wh z hw hz
      obtain ⟨th2, h1, h2⟩ := h.known w wh hw _ (.inl ⟨z, .inl hz⟩)
      simp only [ht, Option.some.injEq] at h1; subst h1
      exact Nat.lt_irrefl _ h2
    rcases look u uh hu with ⟨rfl, rfl⟩ | ⟨_, hu2⟩ <;> rcases look v vh hv with ⟨rfl, rfl⟩ | ⟨_, hv2⟩
    · exact huv rfl
    · rcases e.own x a hx with ⟨z, hz⟩ | rfl
      · exact h.owner _ _ _ _ ht hv2 huv _ _ _ hz hy
      · exact fresh _ _ _ hv2 hy
    · rcases e.own y a hy with ⟨z, hz⟩ | rfl
      · exact h.owner _ _ _ _ ht hu2 (Ne.symm huv) _ _ _ hz hx
      · exact fresh _ _ _ hu2 hx
    · exact h.owner _ _ _ _ hu2 hv2 huv _ _ _ hx hy
  · intro n m u c d hc hd hnm l hl k hk
    obtain ⟨c0, hc0, e1, _⟩ := old _ _ hc
    obtain ⟨d0, hd0, e2, _⟩ := old _ _ hd
    exact h.sibs n m u c0 d0 hc0 hd0 hnm l (e1 ▸ hl) k (e2 ▸ hk)
  · obtain ⟨ids, hi⟩ := h.fin
    refine ⟨ids, fun u uh hu => ?_⟩
    rcases look u uh hu with ⟨rfl, _⟩ | ⟨_, hu⟩
    · exact hi _ _ ht
    · exact hi _ _ hu
  · intro uh hu
    rcases look _ uh hu with ⟨e1, rfl⟩ | ⟨_, hu⟩
    · rw [e.caps]; exact h.top _ (e1 ▸ ht)
    · exact h.top _ hu

/-- only code and registers change -/
theorem evolve_code {T t th} (h : WF T) (ht : T t = some th) (hl : th.code ≠ []) (k : List Item) (rs : Regs)
    (hc : ∃ B O Ls, OkCode B k O Ls ∧ Fits th B O Ls) :
    Evolves T t th { th with code := k, regs := rs } := by
  have hL := h.loc t th ht
  obtain ⟨B, O, Ls, h1, h2⟩ := hc
  exact {
    loc := ⟨⟨B, O, Ls, h1, ⟨h2.bor, h2.own, FRel.imp (th := th) (Fs := th.frames) (fun _ _ _ _ _ h => h) h2.frames⟩⟩,
      hL.ownInj, hL.borInj, hL.disj, hL.capOwn⟩
    live := hl, caps := rfl, det := rfl, nextA := Nat.le_refl _, nextC := rfl, futs := rfl
    names := fun a h => .inl h, sub := fun _ h => h, keep := fun k hk _ _ => ⟨hk, fun _ _ h => h⟩
    own := fun x a h => .inl ⟨x, h⟩ }

theorem Fits.weaken {th B O O' Ls} (l : List (Ln Var)) (h : Fits th B O Ls) (hO : ∀ x ∈ O', x ∈ O) :
    Fits th B O' (addL l Ls) := ⟨h.bor, fun x hx => h.own x (hO x hx), h.frames.add l⟩

/-! ### every kind of step keeps the invariant -/

theorem headD_flat {k : Kid} : ∀ {F : List (List Kid)}, k ∈ F.flatten → k ∈ F.headD [] ∨ k ∈ F.tail.flatten
  | [], h => by simp at h
  | F :: Fs, h => by simpa using h

theorem tail_flat {k : Kid} : ∀ {F : List (List Kid)}, k ∈ F.tail.flatten → k ∈ F.flatten
  | [], h => by simp at h
  | F :: Fs, h => by simp at h ⊢; exact .inr h

theorem not_live_of_done {T : Id → Option Thread} {t th} (h : doneB T t = true) : ¬ Live T t th := by
  intro ⟨h1, h2⟩
  simp [doneB, h1] at h
  exact h2 h

/-- `free x` -/
theorem evolve_free {T t th x a k} (h : WF T) (ht : T t = some th) (hc : th.code = .free x :: k)
    (hx : th.own x = some a) : Evolves T t th { th with code := k, own := fset th.own x none } := by
  have hL := h.loc t th ht
  obtain ⟨B, O, Ls, h1, h2⟩ := hL.chk
  rw [hc] at h1
  obtain ⟨hn, h1⟩ := h1
  have sub : ∀ y b, fset th.own x none y = some b → th.own y = some b ∧ y ≠ x := by
    intro y b hy
    by_cases e : y = x
    · subst e; rw [fset_eq] at hy; cases hy
    · exact ⟨by rwa [fset_ne _ _ e] at hy, e⟩
  have nm : ∀ y b, Named { th with code := k, own := fset th.own x none } y b → Named th y b :=
    fun y b hy => hy.imp (fun h => (sub y b h).1) id
  refine {
    loc := ⟨⟨B, _, Ls, h1, ⟨?_, ?_, FRel.imp (fun _ _ _ _ y h => nm y _ h) h2.frames⟩⟩, ?_, hL.borInj, ?_, ?_⟩
    live := by simp [hc]
    caps := rfl, det := rfl, nextA := Nat.le_refl _, nextC := rfl, futs := rfl
    names := ?_, sub := fun _ h => h, keep := ?_, own := fun y b hy => .inl ⟨y, (sub y b hy).1⟩ }
  · intro b hb
    refine ⟨?_, (h2.bor b hb).2⟩
    show fset th.own x none b.r = none
    simp only [fset]; split
    · rfl
    · exact (h2.bor b hb).1
  · intro y hy
    simp only [List.mem_filter, decide_eq_true_eq] at hy
    obtain ⟨b, hb⟩ := h2.own y hy.1
    exact ⟨b, by show fset th.own x none y = _; rw [fset_ne _ _ hy.2]; exact hb⟩
  · exact fun y z b hy hz => hL.ownInj y z b (sub y b hy).1 (sub z b hz).1
  · exact fun y z b hy => hL.disj y z b (sub y b hy).1
  · exact fun y b hy => hL.capOwn y b (sub y b hy).1
  · intro b hb
    exact .inl (hb.imp (fun ⟨y, hy⟩ => ⟨y, nm y b hy⟩) id)
  · intro c hk ch _
    refine ⟨hk, fun l hl hcov => ?_⟩
    rcases hcov with ⟨y, hy⟩ | hcov
    · refine .inl ⟨y, ?_⟩
      show fset th.own x none y = _
      rw [fset_ne _ _ ?_]; exact hy
      rintro rfl
      exact noConf_iff.1 hn _ (h2.frames.flat c hk l hl y (.inl hy)) ⟨rfl, .inl (List.nil_prefix), .inl rfl⟩
    · exact .inr hcov

/-- entering a block that declares `x` -/
theorem evolve_decl {T t th x g b k} (h : WF T) (ht : T t = some th) (hc : th.code = .run (.decl x g b) :: k) :
    Evolves T t th { th with
        code := .run (.write x [] (fun _ => []) fun rs _ => g rs) :: .run b :: .free x :: k
        own := fset th.own x (some (t, th.nextA)), nextA := th.nextA + 1 } := by
  have hL := h.loc t th ht
  obtain ⟨B, O, Ls, h1, h2⟩ := hL.chk
  rw [hc] at h1
  obtain ⟨O', O'', c1, hO, c2⟩ := h1
  simp only [check, Option.ite_none_right_eq_some, Option.bind_eq_some_iff, List.all_eq_true,
    decide_eq_true_eq] at c1
  obtain ⟨⟨hxO, hxB⟩, Ob, cb, hn, e⟩ := c1
  simp only [Option.some.injEq] at e; subst e
  have hn0 : noConf Ls.flatten ⟨.mut, x, []⟩ = true :=
    noConf_mono (fun l hl => List.mem_append_left _ hl) hn
  have fr : ∀ a, Mentions th a → a ≠ (t, th.nextA) := by
    rintro a ha rfl
    obtain ⟨th2, e1, e2⟩ := h.known t th ht _ ha
    simp only [ht, Option.some.injEq] at e1; subst e1
    exact Nat.lt_irrefl _ e2
  have own' : ∀ y a, fset th.own x (some (t, th.nextA)) y = some a →
      (y = x ∧ a = (t, th.nextA)) ∨ (y ≠ x ∧ th.own y = some a) := by
    intro y a hy
    by_cases e : y = x
    · subst e; rw [fset_eq] at hy; exact .inl ⟨rfl, (Option.some.inj hy).symm⟩
    · rw [fset_ne _ _ e] at hy; exact .inr ⟨e, hy⟩
  refine {
    loc := ⟨⟨B, x :: O, Ls, ?_, ⟨?_, ?_, FRel.imp ?_ h2.frames⟩⟩, ?_, hL.borInj, ?_, ?_⟩
    live := by simp [hc]
    caps := rfl, det := rfl, nextA := Nat.le_succ _, nextC := rfl, futs := rfl
    names := ?_, sub := fun _ h => h, keep := ?_, own := ?_ }
  · have e0 : O''.filter (· ≠ x) = O'' := by
      rw [List.filter_eq_self]; intro y hy; exact (List.mem_filter.1 (hO y hy)).2
    refine ⟨x :: O, x :: O, ?_, fun _ h => h, Ob, O'', ?_, fun y hy => (List.mem_filter.1 (hO y hy)).1, ?_,
      by rw [e0]; simpa only [loans, addL_nil] using c2⟩
    · simp [check, may, hn0]
    · simp only [loans, addL_nil]; exact cb
    · simp only [loans, addL_nil]
      exact noConf_mono (fun l hl => List.mem_append.2 (mem_flat_add hl)) hn
  · intro b hb
    refine ⟨?_, (h2.bor b hb).2⟩
    show fset th.own x _ b.r = none
    rw [fset_ne _ _ (hxB b hb)]; exact (h2.bor b hb).1
  · intro y hy
    show ∃ a, fset th.own x _ y = some a
    by_cases e : y = x
    · subst e; exact ⟨_, fset_eq _ _ _⟩
    · rw [fset_ne _ _ e]; exact h2.own y (by simpa [e] using hy)
  · intro c hk l hl y hy
    rcases hy with hy | hy
    · rcases own' y _ hy with ⟨_, e⟩ | ⟨_, hy⟩
      · exact absurd e (fr _ (.inr (.inr ⟨c, hk, l, hl, rfl⟩)))
      · exact .inl hy
    · exact .inr hy
  · intro y z a hy hz
    rcases own' y a hy with ⟨e1, e2⟩ | ⟨e1, hy⟩ <;> rcases own' z a hz with ⟨e3, e4⟩ | ⟨e3, hz⟩
    · rw [e1, e3]
    · exact absurd e2 (fr _ (.inl ⟨z, .inl hz⟩))
    · exact absurd e4 (fr _ (.inl ⟨y, .inl hy⟩))
    · exact hL.ownInj y z a hy hz
  · intro y z a hy hz
    rcases own' y a hy with ⟨e1, e2⟩ | ⟨e1, hy⟩
    · exact absurd e2 (fr _ (.inl ⟨z, .inr hz⟩))
    · exact hL.disj y z a hy hz
  · intro y a hy l hl e
    rcases own' y a hy with ⟨e1, e2⟩ | ⟨e1, hy⟩
    · exact absurd e2 (fr _ (.inr (.inl ⟨l, hl, e⟩)))
    · exact hL.capOwn y a hy l hl e
  · rintro a (⟨y, hy | hy⟩ | ha)
    · rcases own' y a hy with ⟨e1, e2⟩ | ⟨e1, hy⟩
      · exact .inr ⟨e2, Nat.lt_succ_self _⟩
      · exact .inl (.inl ⟨y, .inl hy⟩)
    · exact .inl (.inl ⟨y, .inr hy⟩)
    · exact .inl (.inr ha)
  · intro c hk ch _
    refine ⟨hk, fun l hl hcov => ?_⟩
    rcases hcov with ⟨y, hy⟩ | hcov
    · refine .inl ⟨y, ?_⟩
      show fset th.own x _ y = _
      rw [fset_ne _ _ ?_]; exact hy
      rintro rfl
      exact noConf_iff.1 hn0 _ (h2.frames.flat c hk l hl y (.inl hy)) ⟨rfl, .inl (List.nil_prefix), .inl rfl⟩
    · exact .inr hcov
  · intro y a hy
    rcases own' y a hy with ⟨e1, e2⟩ | ⟨e1, hy⟩
    · exact .inr e2
    · exact .inl ⟨y, hy⟩

/-- `pop`, once the scope's tasks are done -/
theorem evolve_pop {T t th k} (h : WF T) (ht : T t = some th) (hc : th.code = .pop :: k)
    (hd : ∀ c ∈ th.frames.headD [], doneB T c.id = true) :
    Evolves T t th { th with code := k, frames := th.frames.tail } := by
  have hL := h.loc t th ht
  obtain ⟨B, O, Ls, h1, h2⟩ := hL.chk
  rw [hc] at h1
  obtain ⟨L, Ls', e, h1⟩ := h1
  subst e
  have hf : FRel th th.frames.tail Ls' := by
    have := h2.frames
    cases e : th.frames with
    | nil => rw [e] at this; exact this.elim
    | cons F Fs => rw [e] at this; exact this.2
  exact {
    loc := ⟨⟨B, O, Ls', h1, ⟨h2.bor, h2.own, FRel.imp (th := th) (Fs := th.frames.tail) (fun _ _ _ _ _ h => h) hf⟩⟩,
      hL.ownInj, hL.borInj, hL.disj, hL.capOwn⟩
    live := by simp [hc]
    caps := rfl, det := rfl, nextA := Nat.le_refl _, nextC := rfl, futs := rfl
    names := by
      rintro a (ha | ha | ⟨c, hk, ha⟩)
      · exact .inl (.inl ha)
      · exact .inl (.inr (.inl ha))
      · exact .inl (.inr (.inr ⟨c, tail_flat hk, ha⟩))
    sub := fun _ h => tail_flat h
    keep := fun c hk ch hl => by
      rcases headD_flat hk with hk | hk
      · exact absurd hl (not_live_of_done (hd c hk))
      · exact ⟨hk, fun _ _ h => h⟩
    own := fun x a h => .inl ⟨x, h⟩ }

/-- entering a scope -/
theorem evolve_scope {T t th b k} (h : WF T) (ht : T t = some th) (hc : th.code = .run (.scope b) :: k) :
    Evolves T t th { th with code := .run b :: .pop :: k, frames := [] :: th.frames } := by
  have hL := h.loc t th ht
  obtain ⟨B, O, Ls, h1, h2⟩ := hL.chk
  rw [hc] at h1
  obtain ⟨O', O'', c1, hO, c2⟩ := h1
  simp only [loans, addL_nil] at c2
  exact {
    loc := ⟨⟨B, O, [] :: Ls, ⟨O', O'', by simpa [check] using c1, hO, _, Ls, rfl, c2⟩,
        ⟨h2.bor, h2.own, ⟨by simp, FRel.imp (th := th) (Fs := th.frames) (fun _ _ _ _ _ h => h) h2.frames⟩⟩⟩,
      hL.ownInj, hL.borInj, hL.disj, hL.capOwn⟩
    live := by simp [hc]
    caps := rfl, det := rfl, nextA := Nat.le_refl _, nextC := rfl, futs := rfl
    names := by simp [Mentions, Named]
    sub := by simp
    keep := fun c hk ch hl => ⟨by simpa using hk, fun _ _ h => h⟩
    own := fun x a h => .inl ⟨x, h⟩ }

theorem pushKid_flat {k c : Kid} : ∀ {Fs}, c ∈ (pushKid k Fs).flatten → c = k ∨ c ∈ Fs.flatten
  | [], h => .inr h
  | F :: Fs, h => by simpa [pushKid, or_assoc] using h

theorem pushKid_old {k c : Kid} : ∀ {Fs}, c ∈ Fs.flatten → c ∈ (pushKid k Fs).flatten
  | [], h => h
  | F :: Fs, h => by
    simp only [pushKid, List.flatten_cons, List.mem_append, List.mem_cons] at h ⊢
    exact h.imp .inr id

theorem pushKid_new {k : Kid} : ∀ {Fs}, Fs ≠ [] → k ∈ (pushKid k Fs).flatten
  | [], h => absurd rfl h
  | F :: Fs, _ => by simp [pushKid]

theorem okFree {os : List Var} {B} : OkCode B (os.map .free) [] [] := by
  induction os with
  | nil => rfl
  | cons x os ih => exact ⟨rfl, ih⟩

theorem mem_real {th : Thread} {bs : List (Ln Var)} {l : Ln Addr} (h : l ∈ th.real bs) :
    ∃ b ∈ bs, th.addr b.r = some l.r ∧ l.m = b.m ∧ l.p = b.p := by
  simp only [Thread.real, List.mem_filterMap, Option.map_eq_some_iff] at h
  obtain ⟨b, hb, a, ha, rfl⟩ := h
  exact ⟨b, hb, ha, rfl, rfl⟩

theorem real_mem {th : Thread} {bs : List (Ln Var)} {b a} (hb : b ∈ bs) (ha : th.addr b.r = some a) :
    (⟨b.m, a, b.p⟩ : Ln Addr) ∈ th.real bs := by
  simp only [Thread.real, List.mem_filterMap, Option.map_eq_some_iff]
  exact ⟨b, hb, a, ha, rfl⟩

theorem addr_own {th : Thread} {x a} (h : th.own x = some a) : th.addr x = some a := by
  simp [Thread.addr, h]

theorem wf_spawn {T t th f det bs os b k} (h : WF T) (ht : T t = some th)
    (hc : th.code = .run (.spawn f det bs os b) :: k) :
    WF (fset (fset T t (some (th.after t k f det bs os))) (th.nextC :: t) (some (th.child det bs os b))) := by
  have hL := h.loc t th ht
  obtain ⟨B, O, Ls, h1, h2⟩ := hL.chk
  rw [hc] at h1
  obtain ⟨O', O'', c1, hO, c2⟩ := h1
  simp only [check, Bool.and_eq_true, Option.ite_none_right_eq_some, List.all_eq_true, decide_eq_true_eq,
    Option.isSome_iff_exists, Option.some.injEq] at c1
  obtain ⟨⟨⟨⟨⟨hsc, _⟩, hbs⟩, hos⟩, Ob, hb⟩, e⟩ := c1
  subst e
  simp only [loans] at c2
  -- the new name is new
  have hnew : T (th.nextC :: t) = none := by
    cases e : T (th.nextC :: t) with
    | none => rfl
    | some ch =>
      obtain ⟨th2, e1, e2⟩ := h.par _ _ _ e
      simp only [ht, Option.some.injEq] at e1; subst e1
      exact absurd e2 (Nat.lt_irrefl _)
  have hnt : (th.nextC :: t) ≠ t := by
    intro e; have := congrArg List.length e; simp at this
  generalize hch : th.child det bs os b = ch
  generalize hth' : th.after t k f det bs os = th'
  -- facts about the two new threads
  have ownP : ∀ y a, th'.own y = some a → y ∉ os ∧ th.own y = some a := by
    intro y a hy; subst hth'
    simp only [Thread.after] at hy; split at hy
    · cases hy
    · next e => exact ⟨e, hy⟩
  have borP : ∀ y a, th'.bor y = some a → (y ∈ os ∧ th.addr y = some a) ∨ (y ∉ os ∧ th.bor y = some a) := by
    intro y a hy; subst hth'
    simp only [Thread.after] at hy; split at hy
    · next e => exact .inl ⟨e, hy⟩
    · next e => exact .inr ⟨e, hy⟩
  have ownC : ∀ y a, ch.own y = some a → y ∈ os ∧ th.own y = some a := by
    intro y a hy; subst hch
    simp only [Thread.child] at hy; split at hy
    · next e => exact ⟨e, hy⟩
    · cases hy
  have borC : ∀ y a, ch.bor y = some a → y ∉ os ∧ th.addr y = some a := by
    intro y a hy; subst hch
    simp only [Thread.child] at hy; split at hy
    · cases hy
    · next e => exact ⟨e, hy⟩
  have nmP : ∀ y a, Named th' y a → Named th y a := by
    rintro y a (hy | hy)
    · exact .inl (ownP y a hy).2
    · rcases borP y a hy with ⟨_, hy⟩ | ⟨_, hy⟩
      · exact addr_named hy
      · exact .inr hy
  have nmC : ∀ y a, Named ch y a → Named th y a := by
    rintro y a (hy | hy)
    · exact .inl (ownC y a hy).2
    · exact addr_named (borC y a hy).2
  have osOwn : ∀ y ∈ os, ∃ a, th.own y = some a := fun y hy => h2.own y (hos y hy).1
  have capsP : th'.caps = th.caps := by subst hth'; rfl
  have capsC : ch.caps = th.real bs := by subst hch; rfl
  have frC : ch.frames = [] := by subst hch; rfl
  have frP : th'.frames = if det then th.frames else pushKid ⟨th.nextC :: t, th.real bs⟩ th.frames := by
    subst hth'; rfl
  have frsub : ∀ c ∈ th'.frames.flatten, (c = ⟨th.nextC :: t, th.real bs⟩ ∧ det = false) ∨ c ∈ th.frames.flatten := by
    intro c hk; rw [frP] at hk; split at hk
    · exact .inr hk
    · next hd => rcases pushKid_flat hk with e | hk
                 · exact .inl ⟨e, by simpa using hd⟩
                 · exact .inr hk
  have frold : ∀ c ∈ th.frames.flatten, c ∈ th'.frames.flatten := by
    intro c hk; rw [frP]; split
    · exact hk
    · exact pushKid_old hk
  -- the captured borrows were allowed for the parent, and hit no borrow it had lent
  have capOK : ∀ l ∈ th.real bs, Cov th l ∧ (∀ c ∈ th.frames.flatten, ∀ m ∈ c.lent, ¬ Conf l m) ∧
      ∃ x, x ∉ os ∧ th.addr x = some l.r := by
    intro l hl
    obtain ⟨b0, hb0, ha, e1, e2⟩ := mem_real hl
    obtain ⟨⟨hm, hn⟩, hno⟩ := hbs b0 hb0
    have := use_ok h2 hm ha [] hn
    have el : l = ⟨b0.m, l.r, b0.p ++ []⟩ := by cases l; simp_all
    rw [← el] at this
    exact ⟨this.1, this.2, b0.r, hno, ha⟩
  -- what the parent gives away is not lent
  have osOK : ∀ y ∈ os, ∀ c ∈ th.frames.flatten, ∀ m ∈ c.lent, th.own y ≠ some m.r := by
    intro y hy c hk m hm e
    exact noConf_iff.1 (hos y hy).2 _ (h2.frames.flat c hk m hm y (.inl e)) ⟨rfl, .inl List.nil_prefix, .inl rfl⟩
  have covP : ∀ l, Cov th l → (∀ y ∈ os, th.own y ≠ some l.r) → Cov th' l := by
    rintro l (⟨y, hy⟩ | hl) hno
    · refine .inl ⟨y, ?_⟩
      subst hth'; simp only [Thread.after]
      rw [if_neg (fun e => hno y e hy)]; exact hy
    · exact .inr (capsP ▸ hl)
  have real_notos : ∀ l ∈ th.real bs, ∀ y ∈ os, th.own y ≠ some l.r := by
    intro l hl y hy e
    obtain ⟨_, _, x, hx, ha⟩ := capOK l hl
    exact hx (hL.namedInj (addr_named ha) (.inl e) ▸ hy)
  have locC : Loc ch := by
    refine ⟨⟨bs, os, [], ?_, ⟨?_, ?_, ?_⟩⟩, ?_, ?_, ?_, ?_⟩
    · subst hch
      exact ⟨Ob, [], by simpa using hb, by simp, okFree⟩
    · intro b0 hb0
      obtain ⟨⟨hm, hn⟩, hno⟩ := hbs b0 hb0
      have hex : ∃ a, th.addr b0.r = some a := by
        simp only [may, Bool.or_eq_true, decide_eq_true_eq, List.any_eq_true] at hm
        rcases hm with hm | ⟨l, hl, e1, _⟩
        · obtain ⟨a, ha⟩ := h2.own _ hm; exact ⟨a, addr_own ha⟩
        · obtain ⟨e0, a, ha, _⟩ := h2.bor l hl
          exact ⟨a, by rw [e1]; simp [Thread.addr, e0, ha]⟩
      obtain ⟨a, ha⟩ := hex
      rw [capsC]
      refine ⟨?_, a, ?_, real_mem hb0 ha⟩
      · subst hch; simp [Thread.child, hno]
      · subst hch; simp [Thread.child, hno, ha]
    · intro y hy
      obtain ⟨a, ha⟩ := osOwn y hy
      exact ⟨a, by subst hch; simp [Thread.child, hy, ha]⟩
    · rw [frC]; trivial
    · exact fun x y a hx hy => hL.ownInj x y a (ownC x a hx).2 (ownC y a hy).2
    · exact fun x y a hx hy => hL.namedInj (addr_named (borC x a hx).2) (addr_named (borC y a hy).2)
    · intro x y a hx hy
      have := hL.namedInj (.inl (ownC x a hx).2) (addr_named (borC y a hy).2)
      exact (borC y a hy).1 (this ▸ (ownC x a hx).1)
    · intro x a hx l hl e
      rw [capsC] at hl
      exact real_notos l hl x (ownC x a hx).1 (e ▸ (ownC x a hx).2)
  have locP : Loc th' := by
    refine ⟨⟨B, O'', addL bs Ls, by subst hth'; exact c2, ⟨?_, ?_, ?_⟩⟩, ?_, ?_, ?_, ?_⟩
    · intro b0 hb0
      obtain ⟨e0, a, ha, hm⟩ := h2.bor b0 hb0
      have hno : b0.r ∉ os := by
        intro hy; obtain ⟨a, ha⟩ := osOwn _ hy; rw [e0] at ha; cases ha
      rw [capsP]
      exact ⟨by subst hth'; simp [Thread.after, e0], a, by subst hth'; simp [Thread.after, hno, ha], hm⟩
    · intro y hy
      have := List.mem_filter.1 (hO y hy)
      obtain ⟨a, ha⟩ := h2.own y this.1
      have hno : y ∉ os := by simpa using this.2
      exact ⟨a, by subst hth'; simp [Thread.after, hno, ha]⟩
    · have base : FRel th' th.frames (addL bs Ls) :=
        FRel.imp (fun _ _ l _ y hy => nmP y _ hy) (h2.frames.add bs)
      rw [frP]; split
      · exact base
      · have hF := h2.frames
        cases eF : th.frames with
        | nil => rw [eF] at base; exact base
        | cons F Fs =>
          cases Ls with
          | nil => rw [eF] at hF; exact hF.elim
          | cons L Ls =>
            rw [eF] at base
            refine ⟨?_, base.2⟩
            intro c hk l hl y hy
            rcases List.mem_cons.1 hk with rfl | hk
            · obtain ⟨b0, hb0, ha, e1, e2⟩ := mem_real hl
              have := hL.namedInj (nmP y _ hy) (addr_named ha)
              subst this
              rw [e1, e2]
              exact List.mem_append_right _ hb0
            · exact base.1 c hk l hl y hy
    · exact fun x y a hx hy => hL.ownInj x y a (ownP x a hx).2 (ownP y a hy).2
    · intro x y a hx hy
      exact hL.namedInj (nmP x a (.inr hx)) (nmP y a (.inr hy))
    · intro x y a hx hy
      have := hL.namedInj (nmP x a (.inl hx)) (nmP y a (.inr hy))
      subst this
      rcases borP x a hy with ⟨e, _⟩ | ⟨_, hy⟩
      · exact (ownP x a hx).1 e
      · exact hL.disj x x a (ownP x a hx).2 hy
    · intro x a hx l hl e
      rw [capsP] at hl
      exact hL.capOwn x a (ownP x a hx).2 l hl e
  have look : ∀ u uh, fset (fset T t (some th')) (th.nextC :: t) (some ch) u = some uh →
      (u = th.nextC :: t ∧ uh = ch) ∨ (u = t ∧ uh = th') ∨ (u ≠ t ∧ u ≠ th.nextC :: t ∧ T u = some uh) := by
    intro u uh hu
    by_cases h1 : u = th.nextC :: t
    · subst h1; rw [fset_eq] at hu; exact .inl ⟨rfl, (Option.some.inj hu).symm⟩
    · rw [fset_ne _ _ h1] at hu
      by_cases h2 : u = t
      · subst h2; rw [fset_eq] at hu; exact .inr (.inl ⟨rfl, (Option.some.inj hu).symm⟩)
      · rw [fset_ne _ _ h2] at hu; exact .inr (.inr ⟨h2, h1, hu⟩)
  generalize hT' : fset (fset T t (some th')) (th.nextC :: t) (some ch) = T' at look
  have getC : T' (th.nextC :: t) = some ch := by rw [← hT', fset_eq]
  have getP : T' t = some th' := by rw [← hT', fset_ne _ _ hnt.symm, fset_eq]
  have getO : ∀ u uh, u ≠ t → T u = some uh → T' u = some uh := by
    intro u uh h1 h3
    have : u ≠ th.nextC :: t := by rintro rfl; rw [hnew] at h3; cases h3
    rw [← hT', fset_ne _ _ this, fset_ne _ _ h1]; exact h3
  have ex : ∀ u uh, T u = some uh → ∃ uh', T' u = some uh' := by
    intro u uh hu
    by_cases e : u = t
    · exact ⟨th', e ▸ getP⟩
    · exact ⟨uh, getO u uh e hu⟩
  have kn : ∀ a, Known T a → Known T' a := by
    intro a ⟨uh, hu, hn⟩
    by_cases e : a.1 = t
    · rw [e, ht] at hu; cases hu
      exact ⟨th', by rw [e]; exact getP, by subst hth'; exact hn⟩
    · exact ⟨uh, getO _ _ e hu, hn⟩
  have realK : ∀ l ∈ th.real bs, Mentions th l.r := by
    intro l hl; obtain ⟨_, _, x, _, ha⟩ := capOK l hl; exact .inl ⟨x, addr_named ha⟩
  constructor
  · intro u uh hu
    rcases look u uh hu with ⟨rfl, rfl⟩ | ⟨rfl, rfl⟩ | ⟨_, _, hu⟩
    · exact locC
    · exact locP
    · exact h.loc u uh hu
  · intro u uh hu a ha
    rcases look u uh hu with ⟨rfl, rfl⟩ | ⟨rfl, rfl⟩ | ⟨_, _, hu⟩
    · refine kn a (h.known t th ht a ?_)
      rcases ha with ⟨y, hy⟩ | ⟨l, hl, rfl⟩ | ⟨c, hk, _⟩
      · exact .inl ⟨y, nmC y a hy⟩
      · exact realK l (capsC ▸ hl)
      · rw [frC] at hk; simp at hk
    · refine kn a (h.known u th ht a ?_)
      rcases ha with ⟨y, hy⟩ | ⟨l, hl, rfl⟩ | ⟨c, hk, l, hl, rfl⟩
      · exact .inl ⟨y, nmP y a hy⟩
      · exact .inr (.inl ⟨l, capsP ▸ hl, rfl⟩)
      · rcases frsub c hk with ⟨rfl, _⟩ | hk
        · exact realK l hl
        · exact .inr (.inr ⟨c, hk, l, hl, rfl⟩)
    · exact kn a (h.known u uh hu a ha)
  · intro u uh hu c hk
    rcases look u uh hu with ⟨rfl, rfl⟩ | ⟨rfl, rfl⟩ | ⟨_, _, hu⟩
    · rw [frC] at hk; simp at hk
    · rcases frsub c hk with ⟨rfl, _⟩ | hk
      · exact ⟨_, rfl, _, getC⟩
      · obtain ⟨n, h1, ch, h2⟩ := h.kids _ _ ht c hk
        exact ⟨n, h1, ex _ _ h2⟩
    · obtain ⟨n, h1, ch, h2⟩ := h.kids _ _ hu c hk
      exact ⟨n, h1, ex _ _ h2⟩
  · intro u uh hu g c hk
    rcases look u uh hu with ⟨rfl, rfl⟩ | ⟨rfl, rfl⟩ | ⟨_, _, hu⟩
    · subst hch; simp [Thread.child] at hk
    · by_cases e : g = f
      · subst hth'; subst e; simp only [Thread.after, fset_eq, Option.some.injEq] at hk
        subst hk; exact ⟨_, rfl, _, getC⟩
      · have : th.futs g = some c := by subst hth'; simpa only [Thread.after, fset_ne _ _ e] using hk
        obtain ⟨n, h1, ch, h2⟩ := h.futs _ _ ht g c this
        exact ⟨n, h1, ex _ _ h2⟩
    · obtain ⟨n, h1, ch, h2⟩ := h.futs _ _ hu g c hk
      exact ⟨n, h1, ex _ _ h2⟩
  · intro n u c hu
    rcases look _ c hu with ⟨e, _⟩ | ⟨e, _⟩ | ⟨_, _, hu⟩
    · cases e; exact ⟨th', getP, by subst hth'; exact Nat.lt_succ_self _⟩
    · obtain ⟨uh, h1, h2⟩ := h.par n u th (e ▸ ht)
      by_cases e' : u = t
      · subst e'; have := congrArg List.length e; simp at this
      · exact ⟨uh, getO _ _ e' h1, h2⟩
    · obtain ⟨uh, h1, h2⟩ := h.par n u c hu
      by_cases e' : u = t
      · subst e'; rw [ht] at h1; cases h1
        exact ⟨th', getP, by subst hth'; exact Nat.lt_succ_of_lt h2⟩
      · exact ⟨uh, getO _ _ e' h1, h2⟩
  · rintro n u c uh ⟨hu, hl⟩ hp
    -- the parent of an old task
    have old : ∀ c0, Live T (n :: u) c0 → c0.caps = c.caps → c0.det = c.det →
        if c.det then c.caps = [] else ⟨n :: u, c.caps⟩ ∈ uh.frames.flatten ∧ ∀ l ∈ c.caps, Cov uh l := by
      intro c0 hc0 e1 e2
      rcases look u uh hp with ⟨rfl, rfl⟩ | ⟨rfl, rfl⟩ | ⟨_, _, hp⟩
      · obtain ⟨th2, e3, _⟩ := h.par _ _ _ hc0.1
        rw [hnew] at e3; cases e3
      · have := h.held n u c0 th hc0 ht
        rw [e1, e2] at this
        split at this
        · next hd => rw [if_pos hd]; exact this
        · next hd =>
          rw [if_neg hd]
          exact ⟨frold _ this.1, fun l hl => covP l (this.2 l hl) (fun y hy => osOK y hy _ this.1 l hl)⟩
      · have := h.held n u c0 uh hc0 hp
        rwa [e1, e2] at this
    rcases look _ c hu with ⟨e, rfl⟩ | ⟨e, rfl⟩ | ⟨_, _, hu⟩
    · cases e
      rw [getP] at hp; cases hp
      have ed : c.det = det := by subst hch; rfl
      rw [ed, capsC, frP]
      cases det with
      | true =>
        have : bs = [] := by simpa using hsc
        simp [this, Thread.real]
      | false =>
        have hne : th.frames ≠ [] := by
          intro e; have := h2.frames; rw [e] at this
          cases Ls with
          | nil => simp at hsc
          | cons => exact this.elim
        exact ⟨pushKid_new hne, fun l hl => covP l (capOK l hl).1 (real_notos l hl)⟩
    · exact old th (e ▸ ⟨ht, by simp [hc]⟩) capsP.symm (by subst hth'; rfl)
    · exact old c ⟨hu, hl⟩ rfl rfl
  · intro u v uh vh hu hv huv x y a hx hy
    rcases look u uh hu with ⟨rfl, rfl⟩ | ⟨rfl, rfl⟩ | ⟨hu1, _, hu2⟩ <;>
      rcases look v vh hv with ⟨rfl, rfl⟩ | ⟨rfl, rfl⟩ | ⟨hv1, _, hv2⟩
    · exact huv rfl
    · have := hL.ownInj _ _ _ (ownC _ _ hx).2 (ownP _ _ hy).2
      exact (ownP _ _ hy).1 (this ▸ (ownC _ _ hx).1)
    · exact h.owner _ _ _ _ ht hv2 (Ne.symm hv1) _ _ _ (ownC _ _ hx).2 hy
    · have := hL.ownInj _ _ _ (ownC _ _ hy).2 (ownP _ _ hx).2
      exact (ownP _ _ hx).1 (this ▸ (ownC _ _ hy).1)
    · exact huv rfl
    · exact h.owner _ _ _ _ ht hv2 (Ne.symm hv1) _ _ _ (ownP _ _ hx).2 hy
    · exact h.owner _ _ _ _ ht hu2 (Ne.symm hu1) _ _ _ (ownC _ _ hy).2 hx
    · exact h.owner _ _ _ _ ht hu2 (Ne.symm hu1) _ _ _ (ownP _ _ hy).2 hx
    · exact h.owner _ _ _ _ hu2 hv2 huv _ _ _ hx hy
  · -- the new task against its older siblings
    have key : ∀ m d, Live T (m :: t) d → ∀ l ∈ th.real bs, ∀ q ∈ d.caps, ¬ Conf l q := by
      intro m d hd l hl q hq
      have := h.held m t d th hd ht
      split at this
      · rw [this] at hq; simp at hq
      · exact (capOK l hl).2.1 _ this.1 q hq
    have old : ∀ m u d, T' (m :: u) = some d → d.code ≠ [] → ¬ (m = th.nextC ∧ u = t) →
        ∃ d0, Live T (m :: u) d0 ∧ d0.caps = d.caps := by
      intro m u d hd hl hne
      rcases look _ d hd with ⟨e, _⟩ | ⟨e, rfl⟩ | ⟨_, _, hd⟩
      · cases e; exact absurd ⟨rfl, rfl⟩ hne
      · exact ⟨th, e ▸ ⟨ht, by simp [hc]⟩, capsP.symm⟩
      · exact ⟨d, ⟨hd, hl⟩, rfl⟩
    rintro n m u c d ⟨hc1, hc2⟩ ⟨hd1, hd2⟩ hnm l hl q hq
    by_cases e1 : n = th.nextC ∧ u = t
    · obtain ⟨rfl, rfl⟩ := e1
      rw [getC] at hc1; cases hc1
      obtain ⟨d0, h3, h4⟩ := old m u d hd1 hd2 (fun e => hnm e.1.symm)
      exact key m d0 h3 l (capsC ▸ hl) q (h4 ▸ hq)
    · obtain ⟨c0, h5, h6⟩ := old n u c hc1 hc2 e1
      by_cases e2 : m = th.nextC ∧ u = t
      · obtain ⟨rfl, rfl⟩ := e2
        rw [getC] at hd1; cases hd1
        exact fun cf => key n c0 h5 q (capsC ▸ hq) l (h6 ▸ hl) cf.symm
      · obtain ⟨d0, h3, h4⟩ := old m u d hd1 hd2 e2
        exact h.sibs n m u c0 d0 h5 h3 hnm l (h6 ▸ hl) q (h4 ▸ hq)
  · obtain ⟨ids, hi⟩ := h.fin
    refine ⟨(th.nextC :: t) :: ids, fun u uh hu => ?_⟩
    rcases look u uh hu with ⟨rfl, _⟩ | ⟨rfl, _⟩ | ⟨_, _, hu⟩
    · simp
    · exact List.mem_cons_of_mem _ (hi _ _ ht)
    · exact List.mem_cons_of_mem _ (hi _ _ hu)
  · intro uh hu
    rcases look _ uh hu with ⟨e, _⟩ | ⟨e, rfl⟩ | ⟨_, _, hu⟩
    · cases e
    · rw [capsP]; exact h.top _ (e ▸ ht)
    · exact h.top _ hu

/-! ### all steps together -/

/-- what one operation does to the threads keeps the invariant -/
def OpOK (T : Id → Option Thread) (t : Id) (th : Thread) : Op → Prop
  | .tau th' => Evolves T t th th'
  | .rd _ _ k => ∀ v, Evolves T t th (k v)
  | .wr _ _ _ th' => Evolves T t th th'
  | .spawn n th' ch => n = th.nextC ∧ WF (fset (fset T t (some th')) (n :: t) (some ch))
  | .wait cs k => cs.all (doneB T) = true → ∀ vs, Evolves T t th (k vs)

theorem next_ok {T t th op} (h : WF T) (ht : T t = some th) (hn : next t th = some op) : OpOK T t th op := by
  obtain ⟨B, O, Ls, h1, h2⟩ := (h.loc t th ht).chk
  unfold next at hn
  split at hn
  · cases hn
  · next x k hc =>
    split at hn <;> cases hn
    · next hx =>
      rw [hc] at h1
      refine evolve_code h ht (by simp [hc]) k th.regs ⟨B, _, Ls, h1.2, ⟨h2.bor, ?_, h2.frames⟩⟩
      intro y hy; exact h2.own y (List.mem_filter.1 hy).1
    · next a hx => exact evolve_free h ht hc hx
  · next k hc =>
    cases hn
    intro hd _
    refine evolve_pop h ht hc ?_
    intro c hk
    exact List.all_eq_true.1 hd _ (List.mem_map_of_mem hk)
  · next s k hc =>
    have h1' := h1
    rw [hc] at h1
    obtain ⟨O', O'', c1, hO, c2⟩ := h1
    -- statements after which the task just goes on with `k`
    have go : (∀ x ∈ O', x ∈ O) → loans s = [] → ∀ rs, Evolves T t th { th with code := k, regs := rs } := by
      intro hs hl rs
      rw [hl, addL_nil] at c2
      have := h2.weaken [] fun x hx => hs x (hO x hx)
      rw [addL_nil] at this
      exact evolve_code h ht (by simp [hc]) k rs ⟨B, O'', Ls, c2, this⟩
    split at hn
    · cases hn; exact go (by simp [check] at c1; simp [c1]) rfl _
    · cases hn; exact go (by simp [check] at c1; simp [c1]) rfl _
    · next r x p sfx f =>
      have : ∀ y ∈ O', y ∈ O := by simp [check] at c1; simp [c1.2]
      split at hn <;> cases hn
      · exact go this rfl _
      · exact fun v => go this rfl _
    · next x p sfx g =>
      have : ∀ y ∈ O', y ∈ O := by simp [check] at c1; simp [c1.2]
      split at hn <;> cases hn
      · exact go this rfl _
      · exact go this rfl _
    · next a b =>
      cases hn
      simp only [check, Option.bind_eq_some_iff] at c1
      obtain ⟨Oa, ha, hb⟩ := c1
      refine evolve_code h ht (by simp [hc]) _ th.regs ⟨B, O, Ls, ⟨Oa, Oa, ha, fun _ h => h, O', O'', ?_, hO, ?_⟩, h2⟩
      · rw [addL_empty]
        exact check_mono b (fun l hl => List.mem_append.2 (mem_flat_add hl)) hb
      · rw [addL_add]; exact c2
    · next c a b =>
      cases hn
      simp only [check, Option.bind_eq_some_iff, Option.some.injEq] at c1
      obtain ⟨Oa, ha, Ob, hb, rfl⟩ := c1
      simp only [loans] at c2
      have hO' := fun x hx => List.mem_filter.1 (hO x hx)
      refine evolve_code h ht (by simp [hc]) _ th.regs ⟨B, O, Ls, ?_, h2⟩
      by_cases e : c th.regs = true
      · simp only [e, if_true]
        exact ⟨Oa, O'', ha, fun x hx => (hO' x hx).1,
          okCode_mono k (LsSub.add (fun _ h => List.mem_append_left _ h) (LsSub.refl _)) c2⟩
      · simp only [e, if_false]
        exact ⟨Ob, O'', hb, fun x hx => by simpa using (hO' x hx).2,
          okCode_mono k (LsSub.add (fun _ h => List.mem_append_right _ h) (LsSub.refl _)) c2⟩
    · next c b =>
      cases hn
      have hw := c1
      simp only [check, Option.bind_eq_some_iff, Option.ite_none_right_eq_some, Option.some.injEq,
        List.all_eq_true, decide_eq_true_eq] at c1
      obtain ⟨Ob, hb, hsub, rfl⟩ := c1
      simp only [loans] at c2
      by_cases e : c th.regs = true
      · simp only [e, if_true]
        refine evolve_code h ht (by simp [hc]) _ th.regs ⟨B, O, Ls, ⟨Ob, O, ?_, hsub, O, O'', ?_, hO, ?_⟩, h2⟩
        · exact check_mono b (fun _ h => List.mem_append_left _ h) hb
        · rw [addL_empty]
          -- the second pass, with the first pass's tasks still running
          simp only [check, Option.bind_eq_some_iff, Option.ite_none_right_eq_some, Option.some.injEq,
            List.all_eq_true, decide_eq_true_eq]
          refine ⟨Ob, check_mono b ?_ hb, hsub, trivial⟩
          intro l hl
          rcases List.mem_append.1 hl with hl | hl
          · exact List.mem_append.2 (mem_flat_add hl)
          · exact List.mem_append_right _ hl
        · rw [addL_add]
          exact okCode_mono k (LsSub.add (fun x hx => by simpa [loans] using hx) (LsSub.refl _)) c2
      · simp only [e]
        refine evolve_code h ht (by simp [hc]) _ th.regs ⟨B, O'', _, c2, h2.weaken _ hO⟩
    · cases hn; exact evolve_decl h ht hc
    · cases hn; exact evolve_scope h ht hc
    · cases hn; exact ⟨rfl, wf_spawn h ht hc⟩
    · next r f =>
      have : ∀ y ∈ O', y ∈ O := by simp [check] at c1; simp [c1]
      split at hn <;> cases hn
      · exact go this rfl _
      · exact fun _ _ => go this rfl _

theorem step_split {C D : Config} {t} (h : step C t = some D) :
    ∃ th op, C.thr t = some th ∧ next t th = some op ∧ exec C t op = some D := by
  simp only [step, opOf, Option.bind_eq_some_iff] at h
  obtain ⟨op, ⟨th, h1, h2⟩, h3⟩ := h
  exact ⟨th, op, h1, h2, h3⟩

theorem step_wf {C D : Config} {t} (h : WF C.thr) (hs : step C t = some D) : WF D.thr := by
  obtain ⟨th, op, ht, hn, he⟩ := step_split hs
  have hk := next_ok h ht hn
  cases op with
  | tau th' => cases he; exact wf_evolve h ht hk
  | rd a p k => cases he; exact wf_evolve h ht (hk _)
  | wr a p g th' => cases he; exact wf_evolve h ht hk
  | spawn n th' ch => cases he; exact hk.2
  | wait cs k =>
    simp only [exec, Option.ite_none_right_eq_some] at he
    obtain ⟨h1, h2⟩ := he
    cases h2; exact wf_evolve h ht (hk h1 _)

theorem steps_wf {C D : Config} {n} (h : WF C.thr) (hs : Steps n C D) : WF D.thr := by
  induction hs with
  | refl => exact h
  | cons h1 _ ih => exact ih (step_wf h h1)

theorem start_wf {xs p} (mem0 : Var → Tree) (rs : Regs) (h : accepts xs p = true) :
    WF (start xs mem0 rs p).thr := by
  obtain ⟨O', hO⟩ := Option.isSome_iff_exists.1 h
  have get : ∀ t th, (start xs mem0 rs p).thr t = some th → t = [] ∧ th =
    { code := [.run p], regs := rs
      own := fun x => if x ∈ xs then some ([], x) else none
      bor := fun _ => none, futs := fun _ => none, frames := []
      nextA := xs.foldr (fun x n => max (x + 1) n) 0, nextC := 0, caps := [], det := true } := by
    intro t th ht
    simp only [start] at ht; split at ht
    · next e => exact ⟨e, (Option.some.inj ht).symm⟩
    · cases ht
  have ow : ∀ x a, (if x ∈ xs then some (([] : Id), x) else none) = some a → x ∈ xs ∧ a = ([], x) := by
    intro x a h; split at h
    · next e => exact ⟨e, (Option.some.inj h).symm⟩
    · cases h
  have bound : ∀ (l : List Nat) (x : Nat), x ∈ l → x < l.foldr (fun x n => max (x + 1) n) 0 := by
    intro l
    induction l with
    | nil => simp
    | cons y l ih =>
      intro x hx
      simp only [List.foldr_cons]
      rcases List.mem_cons.1 hx with rfl | hx
      · omega
      · have := ih x hx; omega
  constructor
  · intro t th ht
    obtain ⟨rfl, rfl⟩ := get t th ht
    refine ⟨⟨[], xs, [], ⟨O', [], hO, by simp, rfl⟩, ⟨by simp, ?_, trivial⟩⟩, ?_, ?_, ?_, ?_⟩
    · intro x hx; exact ⟨([], x), by simp [hx]⟩
    · intro x y a hx hy
      have := (ow x a hx).2.symm.trans (ow y a hy).2
      simpa using this
    · intro x y a hx; cases hx
    · intro x y a _ hy; cases hy
    · intro x a _ l hl; cases hl
  · intro t th ht a ha
    obtain ⟨rfl, rfl⟩ := get t th ht
    rcases ha with ⟨x, hx | hx⟩ | ⟨l, hl, _⟩ | ⟨k, hk, _⟩
    · obtain ⟨h1, rfl⟩ := ow x a hx
      exact ⟨_, by simp only [start, if_true]; rfl, bound _ _ h1⟩
    · cases hx
    · cases hl
    · cases hk
  · intro t th ht k hk; obtain ⟨rfl, rfl⟩ := get t th ht; cases hk
  · intro t th ht f c hk; obtain ⟨rfl, rfl⟩ := get t th ht; cases hk
  · intro n t ch ht; cases (get _ _ ht).1
  · intro n t ch th ht; cases (get _ _ ht.1).1
  · intro t u th uh ht hu htu; exact absurd ((get _ _ ht).1.trans (get _ _ hu).1.symm) htu
  · intro n m t c d ht; cases (get _ _ ht.1).1
  · exact ⟨[[]], fun t th ht => by simp [(get _ _ ht).1]⟩
  · intro th ht; rw [(get _ _ ht).2]

/-! ## 7. No races, under any schedule -/

/-- Two different tasks whose very next steps are colliding accesses: both could be doing them at
    this moment. Waiting tasks do no access. A task and its parent count like any other two. -/
def Race (C : Config) : Prop :=
  ∃ t u o1 o2 a b, t ≠ u ∧ opOf C t = some o1 ∧ opOf C u = some o2 ∧ o1.acc = some a ∧ o2.acc = some b ∧
    Conf a b

/-- every access is to something the task owns or borrowed, and hits no borrow its open scopes hold -/
theorem next_acc {t th op a} (h : Loc th) (hn : next t th = some op) (ha : op.acc = some a) :
    Cov th a ∧ ∀ k ∈ th.frames.flatten, ∀ l ∈ k.lent, ¬ Conf a l := by
  obtain ⟨B, O, Ls, h1, h2⟩ := h.chk
  unfold next at hn
  split at hn
  · cases hn
  · next x k hc =>
    split at hn <;> cases hn
    · cases ha
    · next b hx =>
      cases ha
      rw [hc] at h1
      refine ⟨.inl ⟨x, hx⟩, fun k hk l hl c => ?_⟩
      exact noConf_iff.1 h1.1 _ (h2.frames.flat k hk l hl x (.inl (by rw [hx, ← c.1])))
        ⟨rfl, .inl List.nil_prefix, .inl rfl⟩
  · cases hn; cases ha
  · next s k hc =>
    rw [hc] at h1
    obtain ⟨O', O'', c1, hO, c2⟩ := h1
    split at hn
    · cases hn; cases ha
    · cases hn; cases ha
    · next r x p sfx f =>
      simp only [check, Bool.and_eq_true, Option.ite_none_right_eq_some] at c1
      split at hn <;> cases hn
      · cases ha
      · next b hb => cases ha; exact use_ok h2 c1.1.1 hb _ c1.1.2
    · next x p sfx g =>
      simp only [check, Bool.and_eq_true, Option.ite_none_right_eq_some] at c1
      split at hn <;> cases hn
      · cases ha
      · next b hb => cases ha; exact use_ok h2 c1.1.1 hb _ c1.1.2
    · cases hn; cases ha
    · cases hn; cases ha
    · cases hn; cases ha
    · cases hn; cases ha
    · cases hn; cases ha
    · cases hn; cases ha
    · split at hn <;> cases hn <;> cases ha

theorem frames_live {T t th k} (h : WF T) (ht : T t = some th) (hk : k ∈ th.frames.flatten) : Live T t th := by
  refine ⟨ht, fun hc => ?_⟩
  obtain ⟨B, O, Ls, h1, h2⟩ := (h.loc t th ht).chk
  rw [hc] at h1
  have h3 := h2.frames
  rw [show Ls = [] from h1] at h3
  cases e : th.frames with
  | nil => rw [e] at hk; cases hk
  | cons => rw [e] at h3; exact h3.elim

/-- a borrow a running task holds is of a cell that a running ancestor still owns -/
theorem cap_owner {T} (h : WF T) : ∀ t th, Live T t th → ∀ l ∈ th.caps,
    ∃ w wh x, Live T w wh ∧ wh.own x = some l.r ∧ w <:+ t ∧ w.length < t.length
  | [], th, ht, l, hl => by rw [h.top th ht.1] at hl; cases hl
  | n :: u, ch, hc, l, hl => by
    obtain ⟨uh, hu, _⟩ := h.par n u ch hc.1
    have := h.held n u ch uh hc hu
    split at this
    · rw [this] at hl; cases hl
    · have hul := frames_live h hu this.1
      rcases this.2 l hl with ⟨x, hx⟩ | ⟨l', hl', hle⟩
      · exact ⟨u, uh, x, hul, hx, List.suffix_cons _ _, by simp⟩
      · obtain ⟨w, wh, x, h1, h2, h3, h4⟩ := cap_owner h u uh hul l' hl'
        exact ⟨w, wh, x, h1, by rw [h2, hle.1], h3.trans (List.suffix_cons _ _), by simp; omega⟩

/-- `u` runs below a running task that `t`'s open scope holds with a borrow that `a` collides with -/
def Under (T : Id → Option Thread) (t u : Id) (a : Ln Addr) : Prop :=
  ∃ n c th, T t = some th ∧ T (n :: t) = some c ∧ ⟨n :: t, c.caps⟩ ∈ th.frames.flatten ∧ (n :: t) <:+ u ∧
    ∃ l ∈ c.caps, Conf a l

/-- Colliding claims of two running tasks only exist along one line of descent, and there the
    ancestor's scope is holding the borrow. -/
theorem separated {T} (h : WF T) : ∀ N t u th uh, t.length + u.length ≤ N → Live T t th → Live T u uh → t ≠ u →
    ∀ a b, Cov th a → Cov uh b → Conf a b → Under T t u a ∨ Under T u t b := by
  intro N
  induction N with
  | zero =>
    intro t u th uh hl _ _ hne
    cases t <;> cases u <;> simp at hl hne
  | succ N ih =>
    have core : ∀ t u th uh, t.length + u.length ≤ N + 1 → t.length ≤ u.length → Live T t th → Live T u uh →
        t ≠ u → ∀ a b, Cov th a → Cov uh b → Conf a b → Under T t u a ∨ Under T u t b := by
      intro t u th uh hlen hle ht hu hne a b ha hb hab
      rcases hb with ⟨y, hy⟩ | ⟨l, hl, hbl⟩
      · exfalso
        rcases ha with ⟨x, hx⟩ | ⟨l, hl, hal⟩
        · exact h.owner _ _ _ _ ht.1 hu.1 hne x y _ hx (by rw [hab.1]; exact hy)
        · obtain ⟨w, wh, x, h1, h2, _, h4⟩ := cap_owner h t th ht l hl
          have : w ≠ u := by rintro rfl; omega
          exact h.owner _ _ _ _ h1.1 hu.1 this x y _ h2 (by rw [← hal.1, hab.1]; exact hy)
      · cases u with
        | nil => rw [h.top _ hu.1] at hl; cases hl
        | cons m v =>
          obtain ⟨vh, hv, _⟩ := h.par m v uh hu.1
          have hd := h.held m v uh vh hu hv
          split at hd
          · rw [hd] at hl; cases hl
          · obtain ⟨hd1, hd2⟩ := hd
            by_cases e : t = v
            · subst e
              exact .inl ⟨m, uh, vh, hv, hu.1, hd1, List.suffix_refl _, l, hl, (le_conf hbl hab.symm).symm⟩
            · have hvl := frames_live h hv hd1
              have := ih t v th vh (by simp at hlen; omega) ht hvl e a b ha ((hd2 l hl).le hbl) hab
              rcases this with ⟨n, c, th2, h1, h2, h3, h4, h5⟩ | ⟨n, c, th2, h1, h2, h3, h4, l', h5, h6⟩
              · exact .inl ⟨n, c, th2, h1, h2, h3, h4.trans (List.suffix_cons _ _), h5⟩
              · exfalso
                have e2 : n :: v = t := h4.eq_of_length_le (by simpa using hle)
                subst e2
                have := h2.symm.trans ht.1; cases this
                exact h.sibs n m v th uh ht hu (by rintro rfl; exact hne rfl) l' h5 l hl
                  (le_conf hbl h6).symm
    intro t u th uh hlen ht hu hne a b ha hb hab
    rcases Nat.le_total t.length u.length with hle | hle
    · exact core t u th uh hlen hle ht hu hne a b ha hb hab
    · exact (core u t uh th (by omega) hle hu ht hne.symm b a hb ha hab.symm).symm

theorem opOf_live {C : Config} {t op} (h : opOf C t = some op) :
    ∃ th, Live C.thr t th ∧ next t th = some op := by
  simp only [opOf, Option.bind_eq_some_iff] at h
  obtain ⟨th, h1, h2⟩ := h
  exact ⟨th, ⟨h1, fun e => by simp [next, e] at h2⟩, h2⟩

theorem wf_no_race {C : Config} (h : WF C.thr) : ¬ Race C := by
  rintro ⟨t, u, o1, o2, a, b, hne, h1, h2, h3, h4, hc⟩
  obtain ⟨th, ht, n1⟩ := opOf_live h1
  obtain ⟨uh, hu, n2⟩ := opOf_live h2
  obtain ⟨c1, f1⟩ := next_acc (h.loc _ _ ht.1) n1 h3
  obtain ⟨c2, f2⟩ := next_acc (h.loc _ _ hu.1) n2 h4
  rcases separated h _ t u th uh (Nat.le_refl _) ht hu hne a b c1 c2 hc with
    ⟨_, _, _, e, _, hk, _, l, hl, hx⟩ | ⟨_, _, _, e, _, hk, _, l, hl, hx⟩
  · cases ht.1.symm.trans e; exact f1 _ hk l hl hx
  · cases hu.1.symm.trans e; exact f2 _ hk l hl hx

/-- **Claim 1.** An accepted program never reaches a race, whatever the schedule. -/
theorem race_free {xs p} (h : accepts xs p = true) (mem0 rs) {C} (hr : Reach (start xs mem0 rs p) C) :
    ¬ Race C := by
  obtain ⟨n, hr⟩ := hr
  exact wf_no_race (steps_wf (start_wf mem0 rs h) hr)

/-! ## 8. Schedules don't matter -/

/-! ### two steps that don't collide can be swapped

  An operation is split into: may it go, what the task becomes, who is born, what memory becomes. -/

def ready (T : Id → Option Thread) : Op → Bool
  | .wait cs _ => cs.all (doneB T)
  | _ => true
def self (T : Id → Option Thread) (m : Mem) : Op → Thread
  | .tau th => th
  | .rd a p k => k (obs m a p)
  | .wr _ _ _ th => th
  | .spawn _ th _ => th
  | .wait cs k => k (cs.map (result T))
def born (t : Id) : Op → (Id → Option Thread) → Id → Option Thread
  | .spawn n _ ch, T => fset T (n :: t) (some ch)
  | _, T => T
def memf : Op → Mem → Mem
  | .wr a p g _, m => put m a p (g (obs m a p))
  | _, m => m

theorem exec_eq (C : Config) (t : Id) (op : Op) : exec C t op =
    if ready C.thr op then some ⟨born t op (fset C.thr t (some (self C.thr C.mem op))), memf op C.mem⟩ else none := by
  cases op <;> simp [exec, ready, self, born, memf]

theorem obs_put {m : Mem} {a b p q v} (h : ¬ (b = a ∧ ov p q)) : obs (put m a p v) b q = obs m b q := by
  funext s
  simp only [obs, put]
  rw [if_neg]
  rintro ⟨e, hp⟩
  exact h ⟨e, List.prefix_or_prefix_of_prefix hp (List.prefix_append _ _)⟩

theorem put_comm {m : Mem} {a b p q v w} (h : ¬ (b = a ∧ ov p q)) :
    put (put m a p v) b q w = put (put m b q w) a p v := by
  funext c r
  simp only [put]
  by_cases h1 : c = b ∧ q <+: r <;> by_cases h2 : c = a ∧ p <+: r
  · exact absurd ⟨h1.1.symm.trans h2.1, List.prefix_or_prefix_of_prefix h2.2 h1.2⟩ h
  · rw [if_pos h1, if_neg h2, if_pos h1]
  · rw [if_neg h1, if_pos h2, if_pos h2]
  · rw [if_neg h1, if_neg h2, if_neg h2, if_neg h1]

/-- the accesses of two operations don't collide -/
def Apart (o1 o2 : Op) : Prop := ∀ a b, o1.acc = some a → o2.acc = some b → ¬ Conf a b

theorem Apart.symm {o1 o2} (h : Apart o1 o2) : Apart o2 o1 := fun a b ha hb c => h b a hb ha c.symm

theorem memf_comm {o1 o2 : Op} (h : Apart o1 o2) (m : Mem) : memf o1 (memf o2 m) = memf o2 (memf o1 m) := by
  cases o1 <;> cases o2 <;> simp only [memf]
  next a p g th b q g' th' =>
    have h1 : ¬ (b = a ∧ ov p q) := fun e => h _ _ rfl rfl ⟨e.1.symm, e.2, .inl rfl⟩
    have h2 : ¬ (a = b ∧ ov q p) := fun e => h1 ⟨e.1.symm, Or.symm e.2⟩
    rw [obs_put h1, obs_put h2, put_comm h2]

theorem self_mem {o1 o2 : Op} (h : Apart o1 o2) (T) (m : Mem) : self T (memf o1 m) o2 = self T m o2 := by
  cases o1 <;> cases o2 <;> simp only [memf, self]
  next a p g th b q k =>
    rw [obs_put fun e => h _ _ rfl rfl ⟨e.1.symm, e.2, .inl rfl⟩]

/-- `T'` still has every finished task of `T`, unchanged -/
def Keeps (T T' : Id → Option Thread) : Prop := ∀ t th, T t = some th → th.code = [] → T' t = some th

theorem keeps_done {T T'} (h : Keeps T T') {t} (hd : doneB T t = true) :
    doneB T' t = true ∧ result T' t = result T t := by
  cases e : T t with
  | none => simp [doneB, e] at hd
  | some th =>
    simp only [doneB, e, List.isEmpty_iff] at hd
    have := h t th e hd
    simp [doneB, result, e, this, hd]

theorem keeps_ready {T T'} (h : Keeps T T') {o : Op} (m : Mem) (hr : ready T o = true) :
    ready T' o = true ∧ self T' m o = self T m o := by
  cases o with
  | wait cs k =>
    simp only [ready, List.all_eq_true] at hr ⊢
    refine ⟨fun c hc => (keeps_done h (hr c hc)).1, ?_⟩
    simp only [self]
    congr 1
    exact List.map_congr_left fun c hc => (keeps_done h (hr c hc)).2
  | _ => exact ⟨rfl, rfl⟩

/-- the name a spawn picks is unused -/
theorem born_new {T t th op n th' ch} (h : WF T) (ht : T t = some th) (hn : next t th = some op)
    (e : op = .spawn n th' ch) : T (n :: t) = none := by
  have := next_ok h ht hn
  subst e
  cases e : T (n :: t) with
  | none => rfl
  | some c =>
    obtain ⟨th2, e1, e2⟩ := h.par _ _ _ e
    rw [ht] at e1; cases e1
    rw [this.1] at e2; exact absurd e2 (Nat.lt_irrefl _)

/-- a step leaves every other existing task alone -/
theorem step_other {C D : Config} {t u uh} (h : WF C.thr) (hs : step C t = some D) (hu : C.thr u = some uh)
    (hne : u ≠ t) : D.thr u = some uh := by
  obtain ⟨th, op, ht, hn, he⟩ := step_split hs
  rw [exec_eq, Option.ite_none_right_eq_some] at he
  obtain ⟨_, he⟩ := he
  cases he
  cases op with
  | spawn n th' ch =>
    have := born_new h ht hn rfl
    simp only [born]
    rw [fset_ne _ _ (by rintro rfl; rw [this] at hu; cases hu), fset_ne _ _ hne]; exact hu
  | _ => simp only [born]; rw [fset_ne _ _ hne]; exact hu

theorem step_keeps {C D : Config} {t} (h : WF C.thr) (hs : step C t = some D) : Keeps C.thr D.thr := by
  intro u uh hu hc
  refine step_other h hs hu ?_
  rintro rfl
  obtain ⟨th, op, ht, hn, _⟩ := step_split hs
  rw [hu] at ht; cases ht
  simp [next, hc] at hn

theorem fset_comm {α β : Type} [DecidableEq α] (f : α → β) {a b : α} (x y : β) (h : a ≠ b) :
    fset (fset f a x) b y = fset (fset f b y) a x := by
  funext c
  simp only [fset]
  by_cases h1 : c = a <;> by_cases h2 : c = b
  · exact absurd (h1.symm.trans h2) h
  · rw [if_neg h2, if_pos h1, if_pos h1]
  · rw [if_pos h2, if_neg h1, if_pos h2]
  · rw [if_neg h2, if_neg h1, if_neg h1, if_neg h2]

/-- **Swap.** Two different tasks can each take a step: do them in either order, same result. -/
theorem diamond {C D E : Config} {t u} (h : WF C.thr) (hne : t ≠ u) (h1 : step C t = some D)
    (h2 : step C u = some E) : ∃ F, step D u = some F ∧ step E t = some F := by
  have k1 := step_keeps h h1
  have k2 := step_keeps h h2
  obtain ⟨th, o1, ht, n1, e1⟩ := step_split h1
  obtain ⟨uh, o2, hu, n2, e2⟩ := step_split h2
  have hu' := step_other h h1 hu hne.symm
  have ht' := step_other h h2 ht hne
  have ap : Apart o1 o2 := fun a b ha hb c => wf_no_race h
    ⟨t, u, o1, o2, a, b, hne, by simp [opOf, ht, n1], by simp [opOf, hu, n2], ha, hb, c⟩
  have b1 : ∀ n x y, o1 = .spawn n x y → C.thr (n :: t) = none := fun n x y e => born_new h ht n1 e
  have b2 : ∀ n x y, o2 = .spawn n x y → C.thr (n :: u) = none := fun n x y e => born_new h hu n2 e
  rw [exec_eq, Option.ite_none_right_eq_some] at e1 e2
  obtain ⟨r1, e1⟩ := e1
  obtain ⟨r2, e2⟩ := e2
  have q1 := keeps_ready k2 E.mem r1
  have q2 := keeps_ready k1 D.mem r2
  have m1 : D.mem = memf o1 C.mem := by cases e1; rfl
  have m2 : E.mem = memf o2 C.mem := by cases e2; rfl
  refine ⟨⟨born u o2 (fset D.thr u (some (self D.thr D.mem o2))), memf o2 D.mem⟩, ?_, ?_⟩
  · simp only [step, opOf, hu', Option.bind_some, n2]
    rw [exec_eq, if_pos q2.1]
  · simp only [step, opOf, ht', Option.bind_some, n1]
    rw [exec_eq, if_pos q1.1, q1.2, q2.2, m1, m2, self_mem ap, self_mem ap.symm, memf_comm ap]
    congr 2
    have d1 : D.thr = born t o1 (fset C.thr t (some (self C.thr C.mem o1))) := by cases e1; rfl
    have d2 : E.thr = born u o2 (fset C.thr u (some (self C.thr C.mem o2))) := by cases e2; rfl
    rw [d1, d2]
    generalize self C.thr C.mem o1 = x
    generalize self C.thr C.mem o2 = y
    have tne : ∀ n, C.thr (n :: t) = none → n :: t ≠ u ∧ n :: t ≠ t := fun n hn =>
      ⟨(by rintro rfl; rw [hn] at hu; cases hu), by intro e; have := congrArg List.length e; simp at this⟩
    have une : ∀ n, C.thr (n :: u) = none → n :: u ≠ t ∧ n :: u ≠ u := fun n hn =>
      ⟨(by rintro rfl; rw [hn] at ht; cases ht), by intro e; have := congrArg List.length e; simp at this⟩
    funext c
    cases o1 with
    | spawn n x' ch =>
      have a1 := tne n (b1 n _ _ rfl)
      cases o2 with
      | spawn m y' ch' =>
        have a2 := une m (b2 m _ _ rfl)
        simp only [born, fset]
        grind
      | _ => simp only [born, fset]; grind
    | _ =>
      cases o2 with
      | spawn m y' ch' =>
        have a2 := une m (b2 m _ _ rfl)
        simp only [born, fset]
        grind
      | _ => simp only [born, fset]; grind

/-! ### so all schedules meet -/

theorem Steps.trans {C D E : Config} {n m} (h : Steps n C D) (k : Steps m D E) : Steps (n + m) C E := by
  induction h with
  | refl => simpa using k
  | cons h1 _ ih => rw [Nat.add_right_comm]; exact .cons h1 (ih k)

theorem Steps.one {C D : Config} {t} (h : step C t = some D) : Steps 1 C D := .cons h .refl

/-- one step against many -/
theorem strip {C D E : Config} {n t} (h : WF C.thr) (hs : Steps n C D) (h1 : step C t = some E) :
    ∃ F m k, Steps m D F ∧ Steps k E F ∧ n + m = k + 1 ∧ m ≤ 1 := by
  induction hs generalizing E t with
  | refl => exact ⟨E, 1, 0, .one h1, .refl, rfl, Nat.le_refl _⟩
  | @cons n C D G u hu hs ih =>
    by_cases e : t = u
    · subst e; rw [hu] at h1; cases h1
      exact ⟨G, 0, n, .refl, hs, rfl, by omega⟩
    · obtain ⟨F, f1, f2⟩ := diamond h (Ne.symm e) hu h1
      obtain ⟨H, m, k, a, b, c, d⟩ := ih (step_wf h hu) f1
      exact ⟨H, m, k + 1, a, .cons f2 b, by omega, d⟩

theorem meet {C D E : Config} {n m} (h : WF C.thr) (h1 : Steps n C D) (h2 : Steps m C E) :
    ∃ F i j, Steps i D F ∧ Steps j E F ∧ n + i = m + j ∧ i ≤ m := by
  induction h2 generalizing D n with
  | refl => exact ⟨D, 0, n, .refl, h1, by omega, by omega⟩
  | @cons m C C' E t ht hs ih =>
    obtain ⟨F, i, j, a, b, c, d⟩ := strip h h1 ht
    obtain ⟨G, i', j', a', b', c', d'⟩ := ih (step_wf h ht) b
    exact ⟨G, i + i', j', a.trans a', b', by omega, by omega⟩

/-- nothing can move -/
def Stuck (C : Config) : Prop := ∀ t, step C t = none
/-- every task has finished -/
def AllDone (C : Config) : Prop := ∀ t th, C.thr t = some th → th.code = []

theorem AllDone.stuck {C : Config} (h : AllDone C) : Stuck C := by
  intro t
  cases e : step C t with
  | none => rfl
  | some D =>
    obtain ⟨th, op, h1, h2, _⟩ := step_split e
    simp [next, h t th h1] at h2

theorem stuck_steps {C D : Config} {n} (h : Stuck C) (hs : Steps n C D) : n = 0 ∧ D = C := by
  cases hs with
  | refl => exact ⟨rfl, rfl⟩
  | cons h1 _ => rw [h] at h1; cases h1

theorem steps_keeps {C D : Config} {n} (h : WF C.thr) (hs : Steps n C D) : Keeps C.thr D.thr := by
  induction hs with
  | refl => exact fun _ _ h _ => h
  | cons h1 _ ih => exact fun t th a b => ih (step_wf h h1) t th (step_keeps h h1 t th a b) b

/-- **Claim 3a.** Take an accepted program and any run that ends with every task finished. Every other
    run, cut off anywhere, can still go on to exactly that end state (memory, results, everything),
    and the total number of steps is the same. So no schedule runs forever, or ends differently. -/
theorem deterministic {xs p} (h : accepts xs p = true) (mem0 rs) {n m C D}
    (h1 : Steps n (start xs mem0 rs p) C) (hC : AllDone C) (h2 : Steps m (start xs mem0 rs p) D) :
    m ≤ n ∧ Steps (n - m) D C := by
  obtain ⟨F, i, j, a, b, c, _⟩ := meet (start_wf mem0 rs h) h1 h2
  obtain ⟨rfl, rfl⟩ := stuck_steps hC.stuck a
  exact ⟨by omega, by rw [show n - m = j by omega]; exact b⟩

/-- **Claim 3b.** Same end state for any two finished runs. -/
theorem same_end {xs p} (h : accepts xs p = true) (mem0 rs) {C D}
    (h1 : Reach (start xs mem0 rs p) C) (hC : AllDone C)
    (h2 : Reach (start xs mem0 rs p) D) (hD : AllDone D) : C = D := by
  obtain ⟨n, h1⟩ := h1
  obtain ⟨m, h2⟩ := h2
  exact (stuck_steps hD.stuck (deterministic h mem0 rs h1 hC h2).2).2

/-- **Claim 3c.** A task that finishes has the same result (all its registers, in fact) under every
    schedule, even if other tasks never finish. -/
theorem same_result {xs p} (h : accepts xs p = true) (mem0 rs) {C D t th uh}
    (h1 : Reach (start xs mem0 rs p) C) (ht : C.thr t = some th) (hc : th.code = [])
    (h2 : Reach (start xs mem0 rs p) D) (hu : D.thr t = some uh) (hd : uh.code = []) : th = uh := by
  obtain ⟨n, h1⟩ := h1
  obtain ⟨m, h2⟩ := h2
  have hw := start_wf mem0 rs h
  obtain ⟨F, i, j, a, b, _, _⟩ := meet hw h1 h2
  have e1 := steps_keeps (steps_wf hw h1) a t th ht hc
  have e2 := steps_keeps (steps_wf hw h2) b t uh hu hd
  rw [e1] at e2; exact Option.some.inj e2

/-! ### and nothing gets stuck -/

theorem longest {T : Id → Option Thread} (ids : List Id) (hi : ∀ t th, T t = some th → t ∈ ids) {t th}
    (ht : Live T t th) : ∃ u uh, Live T u uh ∧ ∀ v vh, Live T v vh → v.length ≤ u.length := by
  have : ∀ N, ∀ t th, Live T t th → (∀ v vh, Live T v vh → v.length ≤ N) → N ≤ t.length + N →
      ∃ u uh, Live T u uh ∧ ∀ v vh, Live T v vh → v.length ≤ u.length := by
    intro N
    induction N with
    | zero => exact fun t th ht hv _ => ⟨t, th, ht, fun v vh h => Nat.le_trans (hv v vh h) (Nat.zero_le _)⟩
    | succ N ih =>
      intro t th ht hv _
      by_cases e : ∃ v vh, Live T v vh ∧ v.length = N + 1
      · obtain ⟨v, vh, h1, h2⟩ := e
        exact ⟨v, vh, h1, fun w wh h => by rw [h2]; exact hv w wh h⟩
      · refine ih t th ht (fun v vh h => ?_) (by omega)
        have := hv v vh h
        have : v.length ≠ N + 1 := fun e' => e ⟨v, vh, h, e'⟩
        omega
  have bd : ∀ l : List Id, ∃ N, ∀ v ∈ l, v.length ≤ N := by
    intro l
    induction l with
    | nil => exact ⟨0, by simp⟩
    | cons x l ih =>
      obtain ⟨N, h⟩ := ih
      refine ⟨N + x.length, fun v hv => ?_⟩
      rcases List.mem_cons.1 hv with rfl | hv
      · omega
      · have := h v hv; omega
  obtain ⟨N, hN⟩ := bd ids
  exact this N t th ht (fun v vh h => hN v (hi v vh h.1)) (by omega)

theorem next_some {t : Id} {th : Thread} (h : th.code ≠ []) : ∃ op, next t th = some op := by
  unfold next
  split
  · next e => exact absurd e h
  · split <;> exact ⟨_, rfl⟩
  · exact ⟨_, rfl⟩
  · split
    any_goals exact ⟨_, rfl⟩
    all_goals split <;> exact ⟨_, rfl⟩

/-- everything a task can wait for is a task it spawned -/
theorem next_wait {T t th cs k} (h : WF T) (ht : T t = some th) (hn : next t th = some (.wait cs k)) :
    ∀ c ∈ cs, ∃ n, c = n :: t ∧ ∃ ch, T c = some ch := by
  unfold next at hn
  split at hn
  · cases hn
  · split at hn <;> cases hn
  · cases hn
    intro c hc
    obtain ⟨kid, h1, rfl⟩ := List.mem_map.1 hc
    refine h.kids t th ht kid ?_
    cases e : th.frames with
    | nil => rw [e] at h1; cases h1
    | cons F Fs => rw [e] at h1; exact List.mem_append_left _ h1
  · split at hn
    any_goals cases hn
    any_goals (split at hn <;> cases hn)
    next hf =>
    intro c hc
    rw [List.mem_singleton] at hc; subst hc
    exact h.futs t th ht _ _ hf

theorem wf_progress {C : Config} (h : WF C.thr) (hn : ¬ AllDone C) : ∃ t D, step C t = some D := by
  simp only [AllDone, Classical.not_forall] at hn
  obtain ⟨t, th, ht, hc⟩ := hn
  obtain ⟨ids, hi⟩ := h.fin
  obtain ⟨u, uh, hu, hmax⟩ := longest ids hi (T := C.thr) ⟨ht, hc⟩
  obtain ⟨op, ho⟩ := next_some (t := u) hu.2
  have hr : ready C.thr op = true := by
    cases op with
    | wait cs k =>
      simp only [ready, List.all_eq_true]
      intro c hc
      obtain ⟨n, rfl, ch, hch⟩ := next_wait h hu.1 ho c hc
      simp only [doneB, hch, List.isEmpty_iff]
      apply Classical.byContradiction
      intro hl
      have := hmax _ ch ⟨hch, hl⟩
      simp at this; omega
    | _ => rfl
  have := exec_eq C u op
  rw [if_pos hr] at this
  exact ⟨u, _, by simp only [step, opOf, hu.1, Option.bind_some, ho]; exact this⟩

/-- An accepted program is never stuck: until every task has finished, some task can step.
    (There are no locks or channels here.) -/
theorem no_deadlock {xs p} (h : accepts xs p = true) (mem0 rs) {C} (hr : Reach (start xs mem0 rs p) C)
    (hn : ¬ AllDone C) : ∃ t D, step C t = some D := by
  obtain ⟨n, hr⟩ := hr
  exact wf_progress (steps_wf (start_wf mem0 rs h) hr) hn

/-! ## 9. Leaving a scope -/

/-- a running task's borrows are of cells still owned by a running ancestor: nothing dangles -/
theorem borrows_alive {xs p} (h : accepts xs p = true) (mem0 rs) {C} (hr : Reach (start xs mem0 rs p) C)
    {t th} (ht : Live C.thr t th) : ∀ l ∈ th.caps,
    ∃ w wh x, Live C.thr w wh ∧ wh.own x = some l.r ∧ w <:+ t ∧ w ≠ t := by
  intro l hl
  obtain ⟨n, hr⟩ := hr
  obtain ⟨w, wh, x, h1, h2, h3, h4⟩ := cap_owner (steps_wf (start_wf mem0 rs h) hr) t th ht l hl
  exact ⟨w, wh, x, h1, h2, h3, by rintro rfl; omega⟩

/-- a running task below a finished one got there through a detached task -/
theorem orphan {T} (h : WF T) : ∀ u uh, Live T u uh → ∀ c, c <:+ u → doneB T c = true →
    ∃ d dh, T d = some dh ∧ dh.det = true ∧ c <:+ d ∧ c ≠ d ∧ d <:+ u
  | [], uh, hu, c, hc, hd => by
    have : c = [] := by simpa using hc
    subst this; exact absurd hu (not_live_of_done hd)
  | n :: u, uh, hu, c, hc, hd => by
    have hne : c ≠ n :: u := by rintro rfl; exact not_live_of_done hd hu
    have hcu : c <:+ u := by
      rcases List.suffix_cons_iff.1 hc with e | e
      · exact absurd e hne
      · exact e
    obtain ⟨ph, hp, _⟩ := h.par n u uh hu.1
    have := h.held n u uh ph hu hp
    split at this
    · next e => exact ⟨n :: u, uh, hu.1, e, hc, hne, List.suffix_refl _⟩
    · obtain ⟨d, dh, h1, h2, h3, h4, h5⟩ := orphan h u ph (frames_live h hp this.1) c hcu hd
      exact ⟨d, dh, h1, h2, h3, h4, h5.trans (List.suffix_cons _ _)⟩

/-- **Claim 4a.** When a task leaves a scope, every task of that scope has finished, and so has
    everything below them, except what runs under a detached task. -/
theorem scope_exit {xs p} (h : accepts xs p = true) (mem0 rs) {C D} (hr : Reach (start xs mem0 rs p) C)
    {t th k} (hs : step C t = some D) (ht : C.thr t = some th) (hc : th.code = .pop :: k) :
    ∀ c ∈ th.frames.headD [], doneB C.thr c.id = true ∧
      ∀ u uh, Live C.thr u uh → c.id <:+ u →
        ∃ d dh, C.thr d = some dh ∧ dh.det = true ∧ c.id <:+ d ∧ c.id ≠ d ∧ d <:+ u := by
  obtain ⟨n, hr⟩ := hr
  have hw := steps_wf (start_wf mem0 rs h) hr
  obtain ⟨th', op, h1, h2, h3⟩ := step_split hs
  rw [ht] at h1; cases h1
  simp only [next, hc, Option.some.injEq] at h2
  subst h2
  simp only [exec, Option.ite_none_right_eq_some, List.all_eq_true] at h3
  intro c hk
  have hd := h3.1 _ (List.mem_map_of_mem hk)
  exact ⟨hd, fun u uh hu hcu => orphan hw u uh hu _ hcu hd⟩

/-- **Claim 4b.** The scope lets go of a task's borrows at that step and at no other: finishing or
    being awaited doesn't do it. -/
theorem lent_until_exit {xs p} (h : accepts xs p = true) (mem0 rs) {C D} (hr : Reach (start xs mem0 rs p) C)
    {t u th th'} (hs : step C u = some D) (ht : C.thr t = some th) (ht' : D.thr t = some th')
    {c} (hk : c ∈ th.frames.flatten) : c ∈ th'.frames.flatten ∨
      (u = t ∧ (∃ k, th.code = .pop :: k) ∧ c ∈ th.frames.headD [] ∧ doneB C.thr c.id = true) := by
  obtain ⟨n, hr⟩ := hr
  have hw := steps_wf (start_wf mem0 rs h) hr
  by_cases hut : u = t
  · subst hut
    obtain ⟨th0, op, h1, h2, h3⟩ := step_split hs
    rw [ht] at h1; cases h1
    rw [exec_eq, Option.ite_none_right_eq_some] at h3
    obtain ⟨hready, h3⟩ := h3
    have e : th' = self C.thr C.mem op := by
      cases h3
      cases op with
      | spawn n a b =>
        simp only [born] at ht'
        rw [fset_ne _ _ (by intro e; have := congrArg List.length e; simp at this), fset_eq] at ht'
        exact (Option.some.inj ht').symm
      | _ => simp only [born, fset_eq] at ht'; exact (Option.some.inj ht').symm
    subst e
    unfold next at h2
    split at h2
    · cases h2
    · split at h2 <;> cases h2 <;> exact .inl hk
    · next k hc =>
      cases h2
      rcases headD_flat hk with h' | h'
      · refine .inr ⟨rfl, ⟨k, hc⟩, h', ?_⟩
        simp only [ready, List.all_eq_true] at hready
        exact hready _ (List.mem_map_of_mem h')
      · exact .inl h'
    · left
      split at h2
      any_goals (cases h2; exact hk)
      any_goals (split at h2 <;> cases h2 <;> exact hk)
      cases h2
      simp only [self, Thread.after]
      split
      · exact hk
      · exact pushKid_old hk
  · have := step_other hw hs ht (Ne.symm hut)
    rw [this] at ht'; cases ht'; exact .inl hk

/-- **Claim 4c.** Until then the lending task's next access never collides with those borrows, even
    if the borrowing task itself is long finished. -/
theorem lent_respected {xs p} (h : accepts xs p = true) (mem0 rs) {C} (hr : Reach (start xs mem0 rs p) C)
    {t th op a} (ht : C.thr t = some th) (ho : opOf C t = some op) (ha : op.acc = some a) :
    ∀ c ∈ th.frames.flatten, ∀ l ∈ c.lent, ¬ Conf a l := by
  obtain ⟨n, hr⟩ := hr
  obtain ⟨th', h1, h2⟩ := opOf_live ho
  have e := h1.1
  rw [ht] at e; cases e
  exact (next_acc ((steps_wf (start_wf mem0 rs h) hr).loc t th ht) h2 ha).2

/-! ### without detached tasks, "the main task is done" means "all is done" -/

def noDetached : Stmt → Bool
  | .seq a b => noDetached a && noDetached b
  | .ite _ a b => noDetached a && noDetached b
  | .while _ b => noDetached b
  | .decl _ _ b => noDetached b
  | .scope b => noDetached b
  | .spawn _ det _ _ b => !det && noDetached b
  | _ => true

def CleanT (th : Thread) : Prop := ∀ s, .run s ∈ th.code → noDetached s = true

theorem clean_next {t th op} (h : CleanT th) (hn : next t th = some op) : ∀ T m,
    CleanT (self T m op) ∧ (self T m op).det = th.det ∧
    ∀ n a ch, op = .spawn n a ch → CleanT ch ∧ ch.det = false := by
  intro T m
  unfold next at hn
  unfold CleanT at h
  split at hn
  · cases hn
  · next hc =>
    rw [hc] at h
    split at hn <;> cases hn <;> exact ⟨fun s hs => h s (List.mem_cons_of_mem _ hs), rfl, by simp⟩
  · next hc =>
    rw [hc] at h
    cases hn; exact ⟨fun s hs => h s (List.mem_cons_of_mem _ hs), rfl, by simp⟩
  · next s0 k hc =>
    rw [hc] at h
    have h0 := h s0 (by simp)
    have hk : ∀ s, .run s ∈ k → noDetached s = true := fun s hs => h s (List.mem_cons_of_mem _ hs)
    split at hn
    all_goals first
      | (cases hn; refine ⟨hk, rfl, ?_⟩; simp; done)
      | (split at hn <;> cases hn <;> (refine ⟨hk, rfl, ?_⟩; simp; done))
      | cases hn
    · simp only [noDetached, Bool.and_eq_true] at h0
      refine ⟨?_, rfl, by simp⟩
      intro s hs
      simp only [self, List.mem_cons, Item.run.injEq] at hs
      rcases hs with rfl | rfl | hs
      · exact h0.1
      · exact h0.2
      · exact hk s hs
    · simp only [noDetached, Bool.and_eq_true] at h0
      refine ⟨?_, rfl, by simp⟩
      intro s hs
      simp only [self, List.mem_cons, Item.run.injEq] at hs
      rcases hs with rfl | hs
      · split
        · exact h0.1
        · exact h0.2
      · exact hk s hs
    · refine ⟨?_, rfl, by simp⟩
      intro s hs
      simp only [self] at hs
      split at hs
      · simp only [List.mem_cons, Item.run.injEq] at hs
        rcases hs with rfl | rfl | hs
        · exact h0
        · exact h0
        · exact hk s hs
      · exact hk s hs
    · refine ⟨?_, rfl, by simp⟩
      intro s hs
      simp only [self, List.mem_cons, Item.run.injEq, reduceCtorEq, false_or] at hs
      rcases hs with rfl | rfl | hs
      · rfl
      · exact h0
      · exact hk s hs
    · refine ⟨?_, rfl, by simp⟩
      intro s hs
      simp only [self, List.mem_cons, Item.run.injEq, reduceCtorEq, false_or] at hs
      rcases hs with rfl | hs
      · exact h0
      · exact hk s hs
    · simp only [noDetached, Bool.and_eq_true, Bool.not_eq_true'] at h0
      refine ⟨hk, rfl, ?_⟩
      intro n a ch e
      cases e
      refine ⟨?_, h0.1⟩
      intro s hs
      simp only [Thread.child, List.mem_cons, Item.run.injEq, List.mem_map, reduceCtorEq, and_false,
        exists_false, or_false] at hs
      subst hs; exact h0.2

def Clean (T : Id → Option Thread) : Prop := ∀ t th, T t = some th → CleanT th ∧ (t ≠ [] → th.det = false)

theorem clean_step {C D : Config} {t} (h : Clean C.thr) (hs : step C t = some D) : Clean D.thr := by
  obtain ⟨th, op, ht, hn, he⟩ := step_split hs
  have hc := clean_next (h t th ht).1 hn C.thr C.mem
  rw [exec_eq, Option.ite_none_right_eq_some] at he
  obtain ⟨_, he⟩ := he
  cases he
  have base : Clean (fset C.thr t (some (self C.thr C.mem op))) := by
    intro u uh hu
    by_cases e : u = t
    · subst e; rw [fset_eq] at hu; cases hu
      exact ⟨hc.1, fun hne => by rw [hc.2.1]; exact (h u th ht).2 hne⟩
    · rw [fset_ne _ _ e] at hu; exact h u uh hu
  cases op with
  | spawn n a ch =>
    intro u uh hu
    simp only [born] at hu
    by_cases e : u = n :: t
    · subst e; rw [fset_eq] at hu; cases hu
      have := hc.2.2 n a ch rfl
      exact ⟨this.1, fun _ => this.2⟩
    · rw [fset_ne _ _ e] at hu; exact base u uh hu
  | _ => exact base

theorem clean_steps {C D : Config} {n} (hs : Steps n C D) (h : Clean C.thr) : Clean D.thr := by
  induction hs with
  | refl => exact h
  | cons h1 _ ih => exact ih (clean_step h h1)

theorem main_done_all_done {xs p} (h : accepts xs p = true) (hnd : noDetached p = true) (mem0 rs) {C th}
    (hr : Reach (start xs mem0 rs p) C) (hm : C.thr [] = some th) (hc : th.code = []) : AllDone C := by
  obtain ⟨n, hr⟩ := hr
  have hw := steps_wf (start_wf mem0 rs h) hr
  have hcl : Clean C.thr := by
    have h0 : Clean (start xs mem0 rs p).thr := by
      intro t th ht
      simp only [start] at ht; split at ht
      · next e =>
        cases ht
        refine ⟨?_, fun hne => absurd e hne⟩
        intro s hs
        simp only [List.mem_singleton, Item.run.injEq] at hs
        subst hs; exact hnd
      · cases ht
    exact clean_steps hr h0
  intro u uh hu
  apply Classical.byContradiction
  intro hl
  obtain ⟨d, dh, h1, h2, h3, h4, _⟩ := orphan hw u uh ⟨hu, hl⟩ [] List.nil_suffix (by simp [doneB, hm, hc])
  have := (hcl d dh h1).2 (Ne.symm h4)
  rw [h2] at this; cases this

/-- **Claim 3, as asked.** No detached tasks: whenever the main task is done, under any two schedules,
    memory and every task's result are the same. -/
theorem same_outcome {xs p} (h : accepts xs p = true) (hnd : noDetached p = true) (mem0 rs) {C D th uh}
    (h1 : Reach (start xs mem0 rs p) C) (hC : C.thr [] = some th) (hc : th.code = [])
    (h2 : Reach (start xs mem0 rs p) D) (hD : D.thr [] = some uh) (hd : uh.code = []) :
    C.mem = D.mem ∧ ∀ t, C.thr t = D.thr t := by
  have := same_end h mem0 rs h1 (main_done_all_done h hnd mem0 rs h1 hC hc) h2
    (main_done_all_done h hnd mem0 rs h2 hD hd)
  subst this; exact ⟨rfl, fun _ => rfl⟩

/-! ## 10. N workers

  A worker holds at most one task. Tasks are put on idle workers, taken off, and moved to another
  worker at any moment, even in the middle of an access. An access takes time: `begin` reads the
  place, and for a change leaves arbitrary junk there; `finish` writes the new contents. Between the
  two, every other worker keeps going. So accesses really overlap, and colliding ones would show. -/

structure Job where
  task : Id
  /-- in the middle of an access: what was read when it began -/
  got  : Option Tree

structure Mach (N : Nat) where
  cfg : Config
  on  : Fin N → Option Job

inductive Act (N : Nat)
  | assign (w : Fin N) (t : Id)
  | yield (w : Fin N)
  | move (w w' : Fin N)
  /-- a step that is no memory access -/
  | go (w : Fin N)
  | begin (w : Fin N) (junk : Tree)
  | finish (w : Fin N)

def commit (C : Config) (t : Id) (v : Tree) : Op → Option Config
  | .rd _ _ k => some { C with thr := fset C.thr t (some (k v)) }
  | .wr a p g th => some { thr := fset C.thr t (some th), mem := put C.mem a p (g v) }
  | _ => none

def mstep {N : Nat} (M : Mach N) : Act N → Option (Mach N)
  | .assign w t => if (M.on w).isNone = true ∧ ∀ w', (M.on w').map Job.task ≠ some t then
      some { M with on := fset M.on w (some ⟨t, none⟩) } else none
  | .yield w =>
    match M.on w with
    | some ⟨_, none⟩ => some { M with on := fset M.on w none }
    | _ => none
  | .move w w' =>
    match M.on w, M.on w' with
    | some j, none => some { M with on := fset (fset M.on w none) w' (some j) }
    | _, _ => none
  | .go w =>
    match M.on w with
    | some ⟨t, none⟩ => (opOf M.cfg t).bind fun op =>
        if op.acc.isNone then (exec M.cfg t op).map fun D => { M with cfg := D } else none
    | _ => none
  | .begin w junk =>
    match M.on w with
    | some ⟨t, none⟩ => ((opOf M.cfg t).bind Op.acc).map fun a =>
        { cfg := { M.cfg with mem := if a.m = .mut then put M.cfg.mem a.r a.p junk else M.cfg.mem }
          on := fset M.on w (some ⟨t, some (obs M.cfg.mem a.r a.p)⟩) }
    | _ => none
  | .finish w =>
    match M.on w with
    | some ⟨t, some v⟩ => ((opOf M.cfg t).bind (commit M.cfg t v)).map fun D =>
        { cfg := D, on := fset M.on w (some ⟨t, none⟩) }
    | _ => none

def mrun {N : Nat} (M : Mach N) : List (Act N) → Option (Mach N)
  | [] => some M
  | a :: as => (mstep M a).bind (mrun · as)

def MReach {N : Nat} (M M' : Mach N) : Prop := ∃ as, mrun M as = some M'

/-- all workers idle -/
def boot (N : Nat) (C : Config) : Mach N := ⟨C, fun _ => none⟩

/-- worker `w` is in the middle of access `a` -/
def Busy {N : Nat} (M : Mach N) (w : Fin N) (a : Ln Addr) : Prop :=
  ∃ t v op, M.on w = some ⟨t, some v⟩ ∧ opOf M.cfg t = some op ∧ op.acc = some a

/-- The machine `M` is at program state `C`, apart from the places being changed right now. -/
structure Sim {N : Nat} (M : Mach N) (C : Config) : Prop where
  thr : M.cfg.thr = C.thr
  uniq : ∀ w w' j j', M.on w = some j → M.on w' = some j' → j.task = j'.task → w = w'
  snap : ∀ w t v, M.on w = some ⟨t, some v⟩ → ∃ op a, opOf C t = some op ∧ op.acc = some a ∧
    v = obs C.mem a.r a.p
  mem : ∀ b q, M.cfg.mem b q = C.mem b q ∨ ∃ w a, Busy M w a ∧ a.m = .mut ∧ b = a.r ∧ a.p <+: q

theorem opOf_thr {C D : Config} (h : C.thr = D.thr) (t : Id) : opOf C t = opOf D t := by simp [opOf, h]

theorem opOf_other {C D : Config} {t u op} (h : WF C.thr) (hs : step C t = some D) (hu : opOf C u = some op)
    (hne : u ≠ t) : opOf D u = some op := by
  obtain ⟨uh, h1, h2⟩ := opOf_live hu
  simp [opOf, step_other h hs h1.1 hne, h2]

theorem busy_apart {N} {M : Mach N} {C : Config} (h : Sim M C) (hw : WF C.thr) {w a t op b}
    (hb : Busy M w a) (ho : opOf C t = some op) (ha : op.acc = some b)
    (hne : ∀ j, M.on w = some j → j.task ≠ t) : ¬ Conf a b := by
  obtain ⟨u, v, o, h1, h2, h3⟩ := hb
  exact fun c => wf_no_race hw ⟨u, t, o, op, a, b, hne _ h1, by rw [← opOf_thr h.thr]; exact h2, ho, h3, ha, c⟩

/-- what a task reads at `begin` is what it would read in the interleaving semantics -/
theorem reads_same {N} {M : Mach N} {C : Config} (h : Sim M C) (hw : WF C.thr) {t op b}
    (ho : opOf C t = some op) (ha : op.acc = some b)
    (hne : ∀ w a, Busy M w a → ∀ j, M.on w = some j → j.task ≠ t) : obs M.cfg.mem b.r b.p = obs C.mem b.r b.p := by
  funext s
  simp only [obs]
  rcases h.mem b.r (b.p ++ s) with e | ⟨w, a, h1, h2, h3, h4⟩
  · exact e
  · exact absurd ⟨h3.symm, List.prefix_or_prefix_of_prefix h4 (List.prefix_append _ _), .inl h2⟩
      (busy_apart h hw h1 ho ha (hne w a h1))

theorem sim_step {N} {M M' : Mach N} {C : Config} {act} (h : Sim M C) (hw : WF C.thr)
    (hm : mstep M act = some M') : ∃ C', (C' = C ∨ ∃ t, step C t = some C') ∧ Sim M' C' := by
  cases act with
  | assign w t =>
    simp only [mstep, Option.ite_none_right_eq_some, Option.isNone_iff_eq_none] at hm
    obtain ⟨⟨h1, h2⟩, e⟩ := hm
    cases e
    refine ⟨C, .inl rfl, h.thr, ?_, ?_, ?_⟩
    · intro w1 w2 j1 j2 e1 e2 e3
      simp only [fset] at e1 e2
      split at e1 <;> split at e2
      · next a b => rw [a, b]
      · cases e1; exact absurd (by rw [e2]; exact congrArg some e3.symm) (h2 w2)
      · cases e2; exact absurd (by rw [e1]; exact congrArg some e3) (h2 w1)
      · exact h.uniq _ _ _ _ e1 e2 e3
    · intro w1 u v e1
      simp only [fset] at e1; split at e1
      · cases e1
      · exact h.snap _ _ _ e1
    · intro b q
      refine (h.mem b q).imp id ?_
      rintro ⟨w1, a, ⟨u, v, o, e1, e2⟩, e3⟩
      refine ⟨w1, a, ⟨u, v, o, ?_, e2⟩, e3⟩
      show fset M.on w _ w1 = _
      rw [fset_ne _ _ (by rintro rfl; rw [h1] at e1; cases e1)]; exact e1
  | yield w =>
    simp only [mstep] at hm
    split at hm
    · next t0 h1 =>
      cases hm
      refine ⟨C, .inl rfl, h.thr, ?_, ?_, ?_⟩
      · intro w1 w2 j1 j2 e1 e2 e3
        simp only [fset] at e1 e2
        split at e1 <;> split at e2
        any_goals cases e1
        any_goals cases e2
        exact h.uniq _ _ _ _ (by assumption) (by assumption) e3
      · intro w1 u v e1
        simp only [fset] at e1; split at e1
        · cases e1
        · exact h.snap _ _ _ e1
      · intro b q
        refine (h.mem b q).imp id ?_
        rintro ⟨w1, a, ⟨u, v, o, e1, e2⟩, e3⟩
        refine ⟨w1, a, ⟨u, v, o, ?_, e2⟩, e3⟩
        show fset M.on w _ w1 = _
        rw [fset_ne _ _ (by rintro rfl; rw [h1] at e1; cases e1)]; exact e1
    · cases hm
  | move w w' =>
    simp only [mstep] at hm
    split at hm
    · next j h1 h2 =>
      cases hm
      have on' : ∀ w1 j1, fset (fset M.on w none) w' (some j) w1 = some j1 →
          (w1 = w' ∧ j1 = j) ∨ (w1 ≠ w' ∧ w1 ≠ w ∧ M.on w1 = some j1) := by
        intro w1 j1 e
        simp only [fset] at e; split at e
        · next e' => exact .inl ⟨e', (Option.some.inj e).symm⟩
        · next e1 => split at e
                     · cases e
                     · next e2 => exact .inr ⟨e1, e2, e⟩
      refine ⟨C, .inl rfl, h.thr, ?_, ?_, ?_⟩
      · intro w1 w2 j1 j2 e1 e2 e3
        rcases on' _ _ e1 with ⟨a1, a2⟩ | ⟨_, a2, a3⟩ <;> rcases on' _ _ e2 with ⟨b1, b2⟩ | ⟨_, b2, b3⟩
        · rw [a1, b1]
        · subst a2; exact absurd (h.uniq _ _ _ _ h1 b3 e3).symm b2
        · subst b2; exact absurd (h.uniq _ _ _ _ a3 h1 e3) a2
        · exact h.uniq _ _ _ _ a3 b3 e3
      · intro w1 u v e1
        rcases on' _ _ e1 with ⟨_, a2⟩ | ⟨_, _, a3⟩
        · exact h.snap w u v (by rw [h1, a2])
        · exact h.snap _ _ _ a3
      · intro b q
        refine (h.mem b q).imp id ?_
        rintro ⟨w1, a, ⟨u, v, o, e1, e2⟩, e3⟩
        by_cases e : w1 = w
        · subst e; rw [h1] at e1
          exact ⟨w', a, ⟨u, v, o, by show fset _ _ _ _ = _; rw [fset_eq]; exact e1, e2⟩, e3⟩
        · refine ⟨w1, a, ⟨u, v, o, ?_, e2⟩, e3⟩
          show fset _ _ _ _ = _
          rw [fset_ne _ _ (by rintro rfl; rw [h2] at e1; cases e1), fset_ne _ _ e]; exact e1
    · cases hm
  | go w =>
    simp only [mstep] at hm
    split at hm
    · next t h1 =>
      simp only [Option.bind_eq_some_iff, Option.ite_none_right_eq_some, Option.map_eq_some_iff,
        Option.isNone_iff_eq_none] at hm
      obtain ⟨op, h2, h3, D, h4, e⟩ := hm
      cases e
      rw [opOf_thr h.thr] at h2
      rw [exec_eq, Option.ite_none_right_eq_some, h.thr] at h4
      obtain ⟨h4, e⟩ := h4
      cases e
      have hself : self C.thr M.cfg.mem op = self C.thr C.mem op := by cases op <;> first | rfl | cases h3
      have hmem : ∀ m, memf op m = m := by intro m; cases op <;> first | rfl | cases h3
      have hs : step C t = some ⟨born t op (fset C.thr t (some (self C.thr C.mem op))), memf op C.mem⟩ := by
        simp only [step, h2, Option.bind_some]; rw [exec_eq, if_pos h4]
      have oth : ∀ w1 u v, M.on w1 = some ⟨u, some v⟩ → u ≠ t := by
        rintro w1 u v e1 rfl
        have := h.uniq _ _ _ _ e1 h1 rfl
        subst this; rw [h1] at e1; cases e1
      refine ⟨_, .inr ⟨t, hs⟩, by rw [hself], h.uniq, ?_, ?_⟩
      · intro w1 u v e1
        obtain ⟨o, a, a1, a2, a3⟩ := h.snap w1 u v e1
        exact ⟨o, a, opOf_other hw hs a1 (oth _ _ _ e1), a2, by rw [hmem]; exact a3⟩
      · intro b q
        simp only [hmem]
        refine (h.mem b q).imp id ?_
        rintro ⟨w1, a, ⟨u, v, o, e1, e2, e4⟩, e3⟩
        rw [opOf_thr h.thr] at e2
        refine ⟨w1, a, ⟨u, v, o, e1, ?_, e4⟩, e3⟩
        rw [← opOf_other hw hs e2 (oth _ _ _ e1)]
        exact opOf_thr (by rw [hself]) u
    · cases hm
  | begin w junk =>
    simp only [mstep] at hm
    split at hm
    · next t h1 =>
      simp only [Option.map_eq_some_iff, Option.bind_eq_some_iff] at hm
      obtain ⟨a, ⟨op, h2, h3⟩, e⟩ := hm
      cases e
      have h2' := h2
      rw [opOf_thr h.thr] at h2
      have oth : ∀ w1 j, M.on w1 = some j → w1 ≠ w → j.task ≠ t := by
        intro w1 j e1 hne e
        exact hne (h.uniq _ _ _ _ e1 h1 e)
      have hr := reads_same h hw h2 h3 (by
        rintro w1 a1 ⟨u, v, o, e1, _⟩ j e2
        exact oth w1 j e2 (by rintro rfl; rw [h1] at e1; cases e1))
      have old : ∀ w1 a1, Busy M w1 a1 → w1 ≠ w := by
        rintro w1 a1 ⟨u, v, o, e1, _⟩ rfl; rw [h1] at e1; cases e1
      refine ⟨C, .inl rfl, h.thr, ?_, ?_, ?_⟩
      · intro w1 w2 j1 j2 e1 e2 e3
        simp only [fset] at e1 e2
        split at e1 <;> split at e2
        · next a b => rw [a, b]
        · next hne => cases e1; exact absurd e3.symm (oth _ _ e2 hne)
        · next hne _ => cases e2; exact absurd e3 (oth _ _ e1 hne)
        · exact h.uniq _ _ _ _ e1 e2 e3
      · intro w1 u v e1
        simp only [fset] at e1; split at e1
        · cases e1; exact ⟨op, a, h2, h3, hr⟩
        · exact h.snap _ _ _ e1
      · intro b q
        have keep : ∀ (cfg : Config), cfg.thr = M.cfg.thr → (∃ w1 a1, Busy M w1 a1 ∧ a1.m = .mut ∧ b = a1.r ∧ a1.p <+: q) →
            ∃ w1 a1, Busy ⟨cfg, fset M.on w (some ⟨t, some (obs M.cfg.mem a.r a.p)⟩)⟩ w1 a1 ∧
              a1.m = .mut ∧ b = a1.r ∧ a1.p <+: q := by
          rintro cfg hcfg ⟨w1, a1, hb, e3⟩
          have := old w1 a1 hb
          obtain ⟨u, v, o, e1, e2, e4⟩ := hb
          exact ⟨w1, a1, ⟨u, v, o, by show fset _ _ _ _ = _; rw [fset_ne _ _ this]; exact e1,
            by rw [← e2]; exact opOf_thr hcfg u, e4⟩, e3⟩
        by_cases hin : a.m = .mut ∧ b = a.r ∧ a.p <+: q
        · refine .inr ⟨w, a, ⟨t, _, op, by show fset _ _ _ _ = _; rw [fset_eq], ?_, h3⟩, hin⟩
          rw [← h2']; exact opOf_thr rfl t
        · have e : (if a.m = .mut then put M.cfg.mem a.r a.p junk else M.cfg.mem) b q = M.cfg.mem b q := by
            split
            · next hmut => simp only [put]; rw [if_neg]; exact fun e => hin ⟨hmut, e⟩
            · rfl
          simp only [e]
          exact (h.mem b q).imp id (keep _ rfl)
    · cases hm
  | finish w =>
    simp only [mstep] at hm
    split at hm
    · next t v h1 =>
      simp only [Option.map_eq_some_iff, Option.bind_eq_some_iff] at hm
      obtain ⟨D, ⟨op, h2, h3⟩, e⟩ := hm
      cases e
      rw [opOf_thr h.thr] at h2
      obtain ⟨op', a, a1, a2, a3⟩ := h.snap w t v h1
      rw [h2] at a1; cases a1
      have oth : ∀ w1 j, M.on w1 = some j → w1 ≠ w → j.task ≠ t := by
        intro w1 j e1 hne e
        exact hne (h.uniq _ _ _ _ e1 h1 e)
      -- the same step in the interleaving semantics
      have hs : ∃ E, step C t = some E ∧ D.thr = E.thr ∧
          (∀ b q, M.cfg.mem b q = C.mem b q ∨ (a.m = .mut ∧ b = a.r ∧ a.p <+: q) → D.mem b q = E.mem b q) ∧
          (∀ b, ¬ Conf a b → obs E.mem b.r b.p = obs C.mem b.r b.p) ∧
          (∀ b q, ¬ (a.m = .mut ∧ b = a.r ∧ a.p <+: q) → D.mem b q = M.cfg.mem b q ∧ E.mem b q = C.mem b q) := by
        cases op with
        | rd b q k =>
          cases a2; cases h3
          refine ⟨⟨fset C.thr t (some (k (obs C.mem b q))), C.mem⟩, ?_, ?_, ?_, fun _ _ => rfl, fun _ _ _ => ⟨rfl, rfl⟩⟩
          · simp only [step, h2, Option.bind_some, exec]
          · simp only [h.thr, a3]
          · rintro b' q' (e | ⟨e, _⟩)
            · exact e
            · cases e
        | wr b q g th =>
          cases a2; cases h3
          refine ⟨⟨fset C.thr t (some th), put C.mem b q (g (obs C.mem b q))⟩, ?_, ?_, ?_, ?_, ?_⟩
          · simp only [step, h2, Option.bind_some, exec]
          · simp only [h.thr]
          · intro b' q' e
            simp only [put, a3]
            split
            · rfl
            · next hn =>
              rcases e with e | e
              · exact e
              · exact absurd e.2 hn
          · intro c hc
            exact obs_put fun e => hc ⟨e.1.symm, e.2, .inl rfl⟩
          · intro b' q' e
            have : ¬ (b' = b ∧ q <+: q') := fun e' => e ⟨rfl, e'⟩
            simp only [put]; rw [if_neg this, if_neg this]; exact ⟨rfl, rfl⟩
        | _ => cases a2
      obtain ⟨E, s1, s2, s3, s4, s5⟩ := hs
      refine ⟨E, .inr ⟨t, s1⟩, s2, ?_, ?_, ?_⟩
      · intro w1 w2 j1 j2 e1 e2 e3
        simp only [fset] at e1 e2
        split at e1 <;> split at e2
        · next a b => rw [a, b]
        · next hne => cases e1; exact absurd e3.symm (oth _ _ e2 hne)
        · next hne _ => cases e2; exact absurd e3 (oth _ _ e1 hne)
        · exact h.uniq _ _ _ _ e1 e2 e3
      · intro w1 u v' e1
        simp only [fset] at e1; split at e1
        · cases e1
        · next hne =>
          obtain ⟨o, b, b1, b2, b3⟩ := h.snap w1 u v' e1
          have hut := oth _ _ e1 hne
          refine ⟨o, b, opOf_other hw s1 b1 hut, b2, ?_⟩
          rw [s4 b (fun c => wf_no_race hw ⟨t, u, op, o, a, b, Ne.symm hut, h2, b1, a2, b2, c⟩)]
          exact b3
      · intro b q
        rcases h.mem b q with e | ⟨w1, a1, hb, e3⟩
        · exact .inl (s3 b q (.inl e))
        · by_cases hww : w1 = w
          · subst hww
            obtain ⟨u, v', o, e1, e2, e4⟩ := hb
            rw [h1] at e1; cases e1
            rw [opOf_thr h.thr, h2] at e2; cases e2
            rw [a2] at e4; cases e4
            exact .inl (s3 b q (.inr e3))
          · obtain ⟨u, v', o, e1, e2, e4⟩ := hb
            rw [opOf_thr h.thr] at e2
            refine .inr ⟨w1, a1, ⟨u, v', o, by show fset _ _ _ _ = _; rw [fset_ne _ _ hww]; exact e1, ?_, e4⟩, e3⟩
            rw [← opOf_other hw s1 e2 (oth _ _ e1 hww)]
            exact opOf_thr s2 u
    · cases hm

theorem sim_run {N} {M' : Mach N} : ∀ as {M : Mach N} {C : Config}, Sim M C → WF C.thr →
    mrun M as = some M' → ∃ C', Reach C C' ∧ Sim M' C'
  | [], M, C, h, hw, e => by cases e; exact ⟨C, ⟨0, .refl⟩, h⟩
  | a :: as, M, C, h, hw, e => by
    simp only [mrun, Option.bind_eq_some_iff] at e
    obtain ⟨M1, e1, e2⟩ := e
    obtain ⟨C1, hC, h1⟩ := sim_step h hw e1
    rcases hC with rfl | ⟨t, hC⟩
    · exact sim_run as h1 hw e2
    · obtain ⟨C2, ⟨n, r⟩, h2⟩ := sim_run as h1 (step_wf hw hC) e2
      exact ⟨C2, ⟨n + 1, .cons hC r⟩, h2⟩

theorem boot_sim (N C) : Sim (boot N C) C :=
  ⟨rfl, (by intro w w' j j' e; cases e), (by intro w t v e; cases e), fun _ _ => .inl rfl⟩

/-- **Claim 2, nothing new.** Whatever N workers do with an accepted program, the tasks are in a state
    the interleaving semantics reaches, and memory is that state's memory except inside places being
    changed at this moment. -/
theorem workers_add_nothing {xs p} (h : accepts xs p = true) (mem0 rs) {N} {M : Mach N}
    (hr : MReach (boot N (start xs mem0 rs p)) M) : ∃ C, Reach (start xs mem0 rs p) C ∧
      M.cfg.thr = C.thr ∧
      (∀ b q, M.cfg.mem b q = C.mem b q ∨ ∃ w a, Busy M w a ∧ a.m = .mut ∧ b = a.r ∧ a.p <+: q) ∧
      ((∀ w a, ¬ Busy M w a) → M.cfg = C) := by
  obtain ⟨as, hr⟩ := hr
  obtain ⟨C, h1, h2⟩ := sim_run as (boot_sim N _) (start_wf mem0 rs h) hr
  refine ⟨C, h1, h2.thr, h2.mem, fun hb => ?_⟩
  have hm : M.cfg.mem = C.mem := by
    funext b q
    rcases h2.mem b q with e | ⟨w, a, e, _⟩
    · exact e
    · exact absurd e (hb w a)
  have := h2.thr
  cases hM : M.cfg; cases C; rw [hM] at hm this; simp at hm this; rw [hm, this]

/-- **Claim 1 on workers.** Two workers are never in the middle of colliding accesses. -/
theorem no_overlap {xs p} (h : accepts xs p = true) (mem0 rs) {N} {M : Mach N}
    (hr : MReach (boot N (start xs mem0 rs p)) M) {w w' a b} (hne : w ≠ w') (ha : Busy M w a)
    (hb : Busy M w' b) : ¬ Conf a b := by
  obtain ⟨as, hr⟩ := hr
  obtain ⟨C, ⟨n, h1⟩, h2⟩ := sim_run as (boot_sim N _) (start_wf mem0 rs h) hr
  obtain ⟨u, v, o, e1, e2, e3⟩ := hb
  rw [opOf_thr h2.thr] at e2
  exact busy_apart h2 (steps_wf (start_wf mem0 rs h) h1) ha e2 e3 fun j e4 e5 => hne (h2.uniq _ _ _ _ e4 e1 e5)

theorem put_put (m : Mem) (a p v w) : put (put m a p v) a p w = put m a p w := by
  funext b q; simp only [put]; split <;> rfl

theorem mrun_app {N} {M M1 : Mach N} : ∀ {as bs}, mrun M as = some M1 → mrun M (as ++ bs) = mrun M1 bs
  | [], bs, e => by cases e; rfl
  | a :: as, bs, e => by
    simp only [List.cons_append, mrun, Option.bind_eq_some_iff] at e ⊢
    obtain ⟨M2, e1, e2⟩ := e
    rw [e1, Option.bind_some]; exact mrun_app e2

theorem one_step {N} (w : Fin N) {C D : Config} {t} (hs : step C t = some D) :
    ∃ as, mrun (boot N C) as = some (boot N D) := by
  have ho := hs
  simp only [step, Option.bind_eq_some_iff] at ho
  obtain ⟨op, h1, h2⟩ := ho
  have idle : ∀ j j' : Option Job, fset (fset (fun _ : Fin N => none) w j) w j' = fset (fun _ => none) w j' := by
    intro j j'; funext x; simp only [fset]; split <;> rfl
  have idle' : fset (fun _ : Fin N => (none : Option Job)) w none = fun _ => none := by
    funext x; simp only [fset]; split <;> rfl
  have hh : ∀ m, opOf ⟨C.thr, m⟩ t = opOf C t := fun _ => rfl
  cases ha : op.acc with
  | none =>
    refine ⟨[.assign w t, .go w, .yield w], ?_⟩
    simp [mrun, mstep, boot, fset_eq, h1, h2, ha, idle, idle']
  | some a =>
    refine ⟨[.assign w t, .begin w (fun _ => 0), .finish w, .yield w], ?_⟩
    cases op with
    | rd b q k =>
      cases ha; cases h2
      simp [mrun, mstep, boot, fset_eq, h1, Op.acc, commit, hh, idle, idle']
    | wr b q g th =>
      cases ha; cases h2
      simp [mrun, mstep, boot, fset_eq, h1, Op.acc, commit, hh, idle, idle',
        put_put]
    | _ => cases ha

/-- **Claim 2, nothing lost.** With at least one worker, every state of the interleaving semantics is
    reached, for any program, accepted or not. -/
theorem workers_lose_nothing {N} (hN : 1 ≤ N) {C D : Config} (hr : Reach C D) : MReach (boot N C) (boot N D) := by
  obtain ⟨n, hr⟩ := hr
  induction hr with
  | refl => exact ⟨[], rfl⟩
  | cons h1 _ ih =>
    obtain ⟨as, e1⟩ := one_step ⟨0, hN⟩ h1
    obtain ⟨bs, e2⟩ := ih
    exact ⟨as ++ bs, by rw [mrun_app e1]; exact e2⟩

/-- **Claim 2, both ways.** Looking only at moments when no access is under way, N workers reach
    exactly the states of the interleaving semantics, for every N ≥ 1. -/
theorem workers_irrelevant {xs p} (h : accepts xs p = true) (mem0 rs) {N} (hN : 1 ≤ N) (C : Config) :
    (∃ M : Mach N, MReach (boot N (start xs mem0 rs p)) M ∧ (∀ w a, ¬ Busy M w a) ∧ M.cfg = C) ↔
      Reach (start xs mem0 rs p) C := by
  constructor
  · rintro ⟨M, h1, h2, rfl⟩
    obtain ⟨C, a, _, _, e⟩ := workers_add_nothing h mem0 rs h1
    rw [e h2]; exact a
  · intro hr
    exact ⟨_, workers_lose_nothing hN hr, (by rintro w a ⟨t, v, op, e, _⟩; cases e), rfl⟩

/-- **Claims 2 and 3 together.** Any two numbers of workers, any two schedules: once every task has
    finished, tasks and memory are the same. -/
theorem workers_same_end {xs p} (h : accepts xs p = true) (mem0 rs) {N N'} {M : Mach N} {M' : Mach N'}
    (h1 : MReach (boot N (start xs mem0 rs p)) M) (hd : AllDone M.cfg)
    (h2 : MReach (boot N' (start xs mem0 rs p)) M') (hd' : AllDone M'.cfg) : M.cfg = M'.cfg := by
  have nb : ∀ {K} {Q : Mach K}, AllDone Q.cfg → ∀ w a, ¬ Busy Q w a := by
    rintro K Q hq w a ⟨t, v, op, _, e, _⟩
    obtain ⟨th, a1, _⟩ := opOf_live e
    exact a1.2 (hq t th a1.1)
  obtain ⟨C, a, _, _, e⟩ := workers_add_nothing h mem0 rs h1
  obtain ⟨C', a', _, _, e'⟩ := workers_add_nothing h mem0 rs h2
  have e := e (nb hd)
  have e' := e' (nb hd')
  rw [e] at hd ⊢
  rw [e'] at hd' ⊢
  exact same_end h mem0 rs a hd a' hd'

/-! ## 11. Examples: the theorems are not about nothing

  Input `0` is a class value with fields, input `1` a list. Register functions are written out. -/

namespace Ex

/-- run a given schedule -/
def runs (C : Config) : List Id → Option Config
  | [] => some C
  | t :: ts => (step C t).bind (runs · ts)

theorem runs_reach : ∀ ts {C D : Config}, runs C ts = some D → Reach C D
  | [], C, D, h => by cases h; exact ⟨0, .refl⟩
  | t :: ts, C, D, h => by
    simp only [runs, Option.bind_eq_some_iff] at h
    obtain ⟨E, h1, h2⟩ := h
    obtain ⟨n, h3⟩ := runs_reach ts h2
    exact ⟨n + 1, .cons h1 h3⟩

/-- the access task `t` does next, after the schedule `ts` -/
def nextAcc (C : Config) (ts : List Id) (t : Id) : Option (Ln Addr) :=
  ((runs C ts).bind (opOf · t)).bind Op.acc

theorem race_by {C : Config} (ts : List Id) (t u : Id) (a b : Ln Addr) (hne : t ≠ u)
    (h1 : nextAcc C ts t = some a) (h2 : nextAcc C ts u = some b) (hc : Conf a b) :
    ∃ D, Reach C D ∧ Race D := by
  simp only [nextAcc, Option.bind_eq_some_iff] at h1 h2
  obtain ⟨o1, ⟨D, d1, d2⟩, d3⟩ := h1
  obtain ⟨o2, ⟨D', e1, e2⟩, e3⟩ := h2
  rw [d1] at e1; cases e1
  exact ⟨D, runs_reach ts d1, t, u, o1, o2, a, b, hne, d2, e2, d3, e3, hc⟩

/-- register `r` of task `t` after the schedule `ts`, if `t` has finished by then -/
def endReg (C : Config) (ts : List Id) (t : Id) (r : Reg) : Option Nat :=
  ((runs C ts).bind (·.thr t)).bind fun th => if th.code.isEmpty then some (th.regs r) else none

def mem0 : Var → Tree := fun _ _ => 5
def rs0 : Regs := fun _ => 0
def go (p : Stmt) : Config := start [0, 1] mem0 rs0 p

/-- `x.p += n` -/
def bump (x : Var) (p : Path) (n : Nat) : Stmt := .write x p (fun _ => []) fun _ v s => v s + n
/-- `x.p = n` -/
def assign (x : Var) (p : Path) (n : Nat) : Stmt := .write x p (fun _ => []) fun _ _ _ => n
/-- `r = x.p` -/
def get (r : Reg) (x : Var) (p : Path) : Stmt := .read r x p (fun _ => []) fun _ v => v []
/-- `n` statements in a row -/
def all : List Stmt → Stmt
  | [] => .skip
  | [s] => s
  | s :: ss => .seq s (all ss)
def look (x : Var) (p : Path) : Ln Var := ⟨.shr, x, p⟩
def chg (x : Var) (p : Path) : Ln Var := ⟨.mut, x, p⟩

/-! ### accepted -/

/-- two tasks change two fields, the parent awaits one, then uses the whole value after the scope -/
def twoFields : Stmt := all [
  .scope (all [
    .spawn 0 false [chg 0 [0]] [] (all [bump 0 [0] 1, get 0 0 [0]]),
    .spawn 1 false [chg 0 [1]] [] (all [bump 0 [1] 2, get 0 0 [1]]),
    .await 3 0]),
  bump 0 [] 10, get 0 0 [0]]
example : accepts [0, 1] twoFields = true := by decide

/-- both tasks really are at their write at the same moment ... -/
example : nextAcc (go twoFields) [[], [], [], [], [], [], [0], [1]] [0] = some ⟨.mut, ([], 0), [0]⟩ ∧
    nextAcc (go twoFields) [[], [], [], [], [], [], [0], [1]] [1] = some ⟨.mut, ([], 0), [1]⟩ := by
  constructor <;> rfl

/-- ... and two quite different schedules both finish: 5 + 1 + 10 in register 0, the awaited 6 in 3 -/
example :
    let s1 := [[], [], [], [], [], [], [0], [0], [0], [1], [1], [1], [], [], [], [], []]
    let s2 := [[], [], [], [], [0], [], [], [1], [0], [1], [1], [0], [], [], [], [], []]
    (endReg (go twoFields) s1 [] 0, endReg (go twoFields) s1 [] 3) = (some 16, some 6) ∧
    (endReg (go twoFields) s2 [] 0, endReg (go twoFields) s2 [] 3) = (some 16, some 6) := by
  refine ⟨?_, ?_⟩ <;> rfl

/-- nested: a task with a `mut` borrow opens its own scope and lends the two halves on; an array
    element with an index only known at run time; a loop giving each task its own fresh value;
    looks shared between tasks and with the parent; a detached task that owns its data. -/
def nested : Stmt := all [
  .scope (.spawn 0 false [chg 0 []] [] (all [
    .scope (all [
      .spawn 1 false [chg 0 [0]] [] (.write 0 [0] (fun rs => [rs 7]) fun _ v s => v s + 1),
      .spawn 2 false [chg 0 [1]] [] (bump 0 [1] 1)]),
    bump 0 [] 1])),
  .scope (.while (fun rs => rs 5 < 2) (all [
    .set 5 fun rs => rs 5 + 1,
    .decl 9 (fun rs _ => rs 5) (.spawn 3 false [look 0 []] [9] (all [get 1 0 [0], bump 9 [] 1])),
    get 2 0 [1]])),
  .spawn 4 true [] [1] (bump 1 [] 1)]
example : accepts [0, 1] nested = true := by decide

/-- giving away on one path only is fine as long as nobody uses the name after -/
example : accepts [0, 1] (.scope (.ite (fun rs => rs 0 == 0) (.spawn 0 false [] [1] (bump 1 [] 1)) .skip)) = true := by decide

/-! ### rejected, and really racy -/

/-- two tasks change one list -/
def twoWriters : Stmt := all [
  .scope (all [
    .spawn 0 false [chg 1 []] [] (assign 1 [] 1),
    .spawn 1 false [chg 1 []] [] (assign 1 [] 2)]),
  get 0 1 []]
example : accepts [0, 1] twoWriters = false := by decide
theorem twoWriters_races : ∃ D, Reach (go twoWriters) D ∧ Race D :=
  race_by [[], [], [], [], []] [0] [1] _ _ (by decide) rfl rfl (by decide)

/-- **Determinism needs acceptance.** `twoWriters` has two finished runs with different results. -/
theorem twoWriters_differs :
    endReg (go twoWriters) [[], [], [], [], [], [0], [1], [], []] [] 0 = some 2 ∧
    endReg (go twoWriters) [[], [], [], [], [], [1], [0], [], []] [] 0 = some 1 := by
  constructor <;> rfl

/-- the parent changes what a task looks at -/
def parentWrites : Stmt :=
  .scope (all [.spawn 0 false [look 1 []] [] (get 0 1 []), bump 1 [] 1])
example : accepts [0, 1] parentWrites = false := by decide
theorem parentWrites_races : ∃ D, Reach (go parentWrites) D ∧ Race D :=
  race_by [[], [], []] [0] [] _ _ (by decide) rfl rfl (by decide)

/-- a task changes something it did not list -/
def unlisted : Stmt :=
  .scope (all [.spawn 0 false [] [] (bump 1 [] 1), get 0 1 []])
example : accepts [0, 1] unlisted = false := by decide
theorem unlisted_races : ∃ D, Reach (go unlisted) D ∧ Race D :=
  race_by [[], [], []] [0] [] _ _ (by decide) rfl rfl (by decide)

/-- the parent uses what it gave away -/
def useAfterGive : Stmt :=
  .scope (all [.spawn 0 false [] [1] (bump 1 [] 1), get 0 1 []])
example : accepts [0, 1] useAfterGive = false := by decide
theorem useAfterGive_races : ∃ D, Reach (go useAfterGive) D ∧ Race D :=
  race_by [[], [], []] [0] [] _ _ (by decide) rfl rfl (by decide)

/-- a task borrows a local of the scope: the local is freed while the task may be reading it -/
def scopeLocal : Stmt :=
  .scope (.decl 9 (fun _ _ => 1) (.spawn 0 false [look 9 []] [] (get 0 9 [])))
example : accepts [0, 1] scopeLocal = false := by decide
theorem scopeLocal_races : ∃ D, Reach (go scopeLocal) D ∧ Race D :=
  race_by [[], [], [], []] [0] [] _ _ (by decide) rfl rfl (by decide)

/-- one `spawn |mut|` in a loop collides with itself -/
def loopSpawn : Stmt :=
  .scope (.while (fun rs => rs 5 < 2) (all [.set 5 fun rs => rs 5 + 1,
    .spawn 0 false [chg 1 []] [] (bump 1 [] 1)]))
example : accepts [0, 1] loopSpawn = false := by decide
theorem loopSpawn_races : ∃ D, Reach (go loopSpawn) D ∧ Race D :=
  race_by [[], [], [], [], [], [], [], [], []] [0] [1] _ _ (by decide) rfl rfl (by decide)

/-- a detached task borrows -/
def detachedBorrow : Stmt := all [.spawn 0 true [look 1 []] [] (get 0 1 []), bump 1 [] 1]
example : accepts [0, 1] detachedBorrow = false := by decide
theorem detachedBorrow_races : ∃ D, Reach (go detachedBorrow) D ∧ Race D :=
  race_by [[], []] [0] [] _ _ (by decide) rfl rfl (by decide)

/-- stricter than needed, on purpose: awaiting a task doesn't give its borrow back -/
example : accepts [0, 1] (.scope (all [.spawn 0 false [look 1 []] [] (get 0 1 []), .await 0 0, bump 1 [] 1])) = false := by decide

/-! ### detached tasks: the one place where timing shows

  `same_end` and `same_result` cover detached tasks. `same_outcome` leaves them out for a reason:
  "memory when the main task ends" is not determined, because the background task may or may not have
  run by then. Nothing the program computes can see the difference: the memory belongs to the task. -/

def background : Stmt := .spawn 0 true [] [1] (bump 1 [] 1)
example : accepts [0, 1] background = true := by decide

def memAtEnd (ts : List Id) : Option Nat :=
  (runs (go background) ts).bind fun C =>
    if doneB C.thr [] then some (C.mem ([], 1) []) else none

theorem background_timing : memAtEnd [[]] = some 5 ∧ memAtEnd [[], [0]] = some 6 := by
  constructor <;> rfl

/-! ### workers matter for rejected programs

  Two tasks do `x += 1` on one number, both listing it as `mut`. If accesses are atomic the result is
  always 7. On two workers the accesses overlap and one update can be lost. So `workers_add_nothing`
  is really about accepted programs. -/

def lostUpdate : Stmt := all [
  .scope (all [
    .spawn 0 false [chg 1 []] [] (bump 1 [] 1),
    .spawn 1 false [chg 1 []] [] (bump 1 [] 1)]),
  get 0 1 []]
example : accepts [0, 1] lostUpdate = false := by decide

/-- every schedule of length `< n`, all states satisfy `P`, and all runs are over by then -/
def explore : Nat → List Id → Config → (Config → Bool) → Bool
  | 0, _, _, _ => false
  | n + 1, ids, C, P => P C && ids.all fun t =>
      match step C t with
      | none => true
      | some D => explore n (match opOf C t with | some (.spawn k _ _) => (k :: t) :: ids | _ => ids) D P

theorem explore_ok {P} : ∀ n ids {C D : Config} {m}, (∀ t th, C.thr t = some th → t ∈ ids) →
    explore n ids C P = true → Steps m C D → P D = true
  | 0, _, _, _, _, _, h, _ => by cases h
  | n + 1, ids, C, D, m, hi, h, hs => by
    simp only [explore, Bool.and_eq_true, List.all_eq_true] at h
    cases hs with
    | refl => exact h.1
    | @cons m _ E _ t h1 hs =>
      obtain ⟨th, op, ht, hn, he⟩ := step_split h1
      have h2 := h.2 t (hi t th ht)
      rw [h1] at h2
      have ho : opOf C t = some op := by simp [opOf, ht, hn]
      rw [ho] at h2
      refine explore_ok n _ ?_ h2 hs
      intro u uh hu
      rw [exec_eq, Option.ite_none_right_eq_some] at he
      obtain ⟨_, he⟩ := he
      cases he
      have base : ∀ u uh, fset C.thr t (some (self C.thr C.mem op)) u = some uh → u ∈ ids := by
        intro u uh hu
        by_cases e : u = t
        · exact e ▸ hi t th ht
        · rw [fset_ne _ _ e] at hu; exact hi u uh hu
      cases op with
      | spawn k a ch =>
        simp only [born] at hu
        by_cases e : u = k :: t
        · simp [e]
        · rw [fset_ne _ _ e] at hu; exact List.mem_cons_of_mem _ (base u uh hu)
      | _ => exact base u uh hu

/-- main's register 0, once main is done, is 7 -/
def seven (C : Config) : Bool :=
  match C.thr [] with
  | some th => !th.code.isEmpty || th.regs 0 == 7
  | none => true

/-- interleaving whole accesses: always 7 -/
theorem atomic_always_seven {D} (h : Reach (go lostUpdate) D) : seven D = true := by
  obtain ⟨m, h⟩ := h
  refine explore_ok 20 [[]] ?_ (by decide +kernel) h
  intro t th ht
  simp only [go, start] at ht; split at ht
  · next e => simp [e]
  · cases ht

/-- worker 0 runs the main task until it waits; then two workers do the two updates at once -/
def overlap : List (Act 2) :=
  [.assign 0 [], .go 0, .go 0, .go 0, .go 0, .go 0, .yield 0,
   .assign 0 [0], .assign 1 [1], .begin 0 (fun _ => 5), .begin 1 (fun _ => 5), .finish 0, .finish 1,
   .yield 0, .assign 0 [], .go 0, .begin 0 (fun _ => 0), .finish 0]

/-- two workers: the result can be 6, a state the interleaving semantics never reaches -/
theorem two_workers_lose_update : ∃ M, MReach (boot 2 (go lostUpdate)) M ∧
    (∀ w a, ¬ Busy M w a) ∧ seven M.cfg = false ∧ ¬ Reach (go lostUpdate) M.cfg := by
  have h : (mrun (boot 2 (go lostUpdate)) overlap).any (fun M => !seven M.cfg &&
      ((M.on 0).all (·.got.isNone) && (M.on 1).all (·.got.isNone))) = true := by decide +kernel
  cases e : mrun (boot 2 (go lostUpdate)) overlap with
  | none => rw [e] at h; cases h
  | some M =>
    rw [e] at h
    simp only [Option.any_some, Bool.and_eq_true, Bool.not_eq_true'] at h
    refine ⟨M, ⟨_, e⟩, ?_, h.1, fun hr => ?_⟩
    · rintro w a ⟨t, v, op, hw, _⟩
      match w with
      | 0 => have := h.2.1; rw [hw] at this; cases this
      | 1 => have := h.2.2; rw [hw] at this; cases this
    · have := atomic_always_seven hr
      rw [h.1] at this; cases this

end Ex

end Sched

#print axioms Sched.race_free
#print axioms Sched.no_overlap
#print axioms Sched.workers_add_nothing
#print axioms Sched.workers_lose_nothing
#print axioms Sched.workers_irrelevant
#print axioms Sched.workers_same_end
#print axioms Sched.deterministic
#print axioms Sched.same_end
#print axioms Sched.same_result
#print axioms Sched.same_outcome
#print axioms Sched.no_deadlock
#print axioms Sched.scope_exit
#print axioms Sched.lent_until_exit
#print axioms Sched.lent_respected
#print axioms Sched.borrows_alive
#print axioms Sched.Ex.twoWriters_races
#print axioms Sched.Ex.twoWriters_differs
#print axioms Sched.Ex.background_timing
#print axioms Sched.Ex.atomic_always_seven
#print axioms Sched.Ex.two_workers_lose_update
