/-
  Closures, futures and handing out loans: the rules `Ownership.lean` doesn't cover.

  Lean 4 (v4.24.0), no Mathlib, no lake:   lean Closures.lean

  Rules checked (see `../../ownership.md` sections 4, 7, 9, 10, with these replacing its text):
    R1  a closure is `look`, `mut` or `once`; giving away OR DROPPING an owned capture makes it `once`.
        look fits mut, look and mut fit once, never the reverse.
    R2  copying a closure copies what it owns. One that borrows with `mut`, and a future or anything
        holding one, can't be copied.
    R3  a name on loan can't be the value of its block. Nor can anything that holds the loan.

  Proved, for every accepted program, any branches taken, any task schedule:
    no_dead_use    nothing dead is used: value, name, or loan whose cleanup has begun
    one_owner      no value has two owners
    mut_alone      no two callers inside one `mut` closure
    once_once      no `once` body started twice
    cleanup_waits  when a cleanup is next, the value leaving the block doesn't hold its loan
                   (`dead_stays`: what is dead stays dead)
    no_race        no two tasks about to touch one thing while one changes it
  Section 8: with any one rule off, an accepted program goes wrong. Section 9: a program that runs.

  Layout
    1. Syntax          2. The runtime (knows nothing of the rules)      3. What "bad" means
    4. The compiler: a computable function     5. The invariant and its proof
    6. Main theorems   7. An executable machine   8. Dropping a rule    9. A program that runs

  How this differs from the document
  - A borrow keeps the name of what it borrows: inside `loan m x e d` the name `x` IS the loan, so the
    owner can't be reached there. A function that loans is written out where it is called, with its
    `defer` as `d`. There are no `loans` clauses.
  - Whole variables only: no fields, arrays, views. Data has no parts.
  - What a `look` or `mut` closure OWNS is frozen inside it: its body can look at that, not change it.
    `mut` is for changing what it borrowed with `mut`.
  - Closures take no arguments and return nothing. A task's result is plain data.
  - Each spawn is its own scope. No detached tasks, `Mutex` or channels.
  - No errors, throws or cancellation: a cleanup runs only at the normal end of its block.
  - Drops are written out; a value nobody drops leaks. Leaks, deadlock, getting stuck and
    termination are not covered by any theorem.
  - A type says, besides the closure's kind, whether it may be copied and whether it borrows. The kind
    alone is not enough: see `kind_is_not_enough_to_copy`.
  - `own x = ...` over a LIVE `x` is rejected (rename it); over a dead one it is a new name.
  - Tasks interleave one step at a time. A deep copy is one step.
-/
set_option autoImplicit false
set_option linter.unusedVariables false
set_option linter.unusedSimpArgs false

namespace Clo

/-! ## 1. Syntax -/

abbrev Var  := Nat
abbrev Addr := Nat
abbrev Fn   := Nat

/-- `look`: many at once. `mut`: one caller at a time. `once`: its owner, one call. -/
inductive Kind | look | mut | once
deriving DecidableEq, Repr

/-- `look ≤ mut ≤ once`: a closure of a lower kind fits where a higher one is asked for -/
def Kind.le : Kind → Kind → Bool
  | .look, _ => true
  | .mut, .look => false
  | .mut, _ => true
  | .once, .once => true
  | .once, _ => false

inductive Mode | shr | mut
deriving DecidableEq, Repr

/-- how a name holds its value: it owns it, or has it on loan for change, or for a look -/
inductive Perm | own | mut | shr
deriving DecidableEq, Repr

/-- `fn k cp bor`: a closure of kind `k`. `cp`: it may be copied. `bor`: it may hold borrows. -/
inductive Ty
  | dat
  | fut
  | fn (k : Kind) (cp bor : Bool)
deriving DecidableEq, Repr

inductive Exp
  | nil
  /-- make a new piece of data -/
  | new
  /-- give `x` away: `own y = own x`, `return x`, or `x` as the value of a block -/
  | mv (x : Var)
  /-- look at (`shr`) or change (`mut`) the data in `x` -/
  | acc (m : Mode) (x : Var)
  | drop (x : Var)
  | copy (x : Var)
  /-- `() -> |caps| { body }`. A capture moves in as the name holds it: an owner gives the value
      away, a borrow gives the borrow away. -/
  | clo (k : Kind) (caps : List Var) (body : Exp)
  | call (k : Kind) (x : Var)
  /-- `{ own/borrow x = a; b }` -/
  | lett (x : Var) (a b : Exp)
  /-- `{ borrow [mut] x = <a function that loans x, with `defer { d }`>; e }`. Inside `e` the name `x`
      is the loan. When `e` is done, `d` runs. A plain borrow has `d = nil`. -/
  | loan (m : Mode) (x : Var) (e d : Exp)
  /-- `scope { own f = spawn |caps| { a }; b }` -/
  | spawn (caps : List Var) (a : Exp) (f : Var) (b : Exp)
  | await (x : Var)
  /-- call a declared function -/
  | app (g : Fn) (xs : List Var)
  /-- either branch: the test may come out both ways -/
  | ite (a b : Exp)
deriving Repr

/-- A declared function. Inside, its parameters are the names 0, 1, 2 ... -/
structure FnDef where
  params : List (Ty × Perm)
  ret    : Option Ty
  body   : Exp
deriving Repr

def up {α β : Type} [DecidableEq α] (f : α → β) (x : α) (b : β) : α → β :=
  fun y => if y = x then b else f y

/-! ## 2. The runtime -/

/-- What a name holds at run time. `bor a ls`: a pointer to `a`, got through the loans `ls`. -/
inductive Bind | gone | own (a : Addr) | bor (a : Addr) (ls : List Addr)
deriving DecidableEq, Repr

def Bind.addr : Bind → Option Addr
  | .gone => none | .own a => some a | .bor a _ => some a
def Bind.toks : Bind → List Addr
  | .bor _ ls => ls | _ => []

abbrev Env := Var → Bind

/-- `fut c`: a future; the task will put its result in the box `c`. `tok`: one loan. -/
inductive Obj
  | dat
  | clo (k : Kind) (caps : List Var) (C : Env) (body : Exp)
  | fut (c : Addr)
  | box
  | tok

/-- `runs` counts how often a closure was called; `res` is what a finished task left in a box. -/
structure Cell where
  obj  : Obj
  live : Bool
  runs : Nat
  res  : Option Addr

def Cell.mk0 (o : Obj) : Cell := ⟨o, true, 0, none⟩
abbrev Heap := Addr → Option Cell

/-- A running program. `par` is the only place where two things are ready at once. -/
inductive Tree
  | ev (E : Env) (e : Exp)
  | ret (v : Bind) (E : Env)
  | bnd (T : Tree) (x : Var) (e : Exp)
  /-- `T` is using the loan `l`; then `x` holds `b` again and the cleanup `d` runs -/
  | fin (T : Tree) (x : Var) (b : Bind) (l : Addr) (d : Exp)
  /-- cleanup is running; the block's value `v` waits -/
  | aft (v : Bind) (T : Tree)
  /-- drop these, and what they own; then hand on `v` -/
  | drp (as : List Addr) (v : Bind) (E : Env)
  /-- in a call. `o` is the closure being run, if it lives on. Then drop `as`. -/
  | frm (o : Option Addr) (T : Tree) (E : Env) (as : List Addr)
  /-- a task that will answer in box `c`, next to the rest of its scope -/
  | par (c : Addr) (T U : Tree)
  | over

def capEnv (xs : List Var) (E : Env) : Env := fun y => if y ∈ xs then E y else .gone

/-- a closure that lives on lends its body what it owns -/
def lendEnv (xs : List Var) (E : Env) : Env := fun y =>
  if y ∈ xs then (match E y with | .own a => .bor a [] | b => b) else .gone

/-- what is left after giving `xs` away: an owner is emptied, a pointer is just a pointer -/
def restEnv (E : Env) (xs : List Var) : Env := fun y =>
  if y ∈ xs then (match E y with | .own _ => .gone | b => b) else E y

def argEnv (E : Env) (xs : List Var) : Env := fun i =>
  match xs[i]? with | some x => E x | none => .gone

def ownOf : Bind → Option Addr | .own a => some a | _ => none
def Obj.owned : Obj → List Addr
  | .clo _ caps C _ => caps.filterMap fun y => ownOf (C y)
  | _ => []

def kill (H : Heap) (a : Addr) : Heap :=
  fun b => if b = a then (H a).map fun c => { c with live := false } else H b

/-- a copy job: one thing, or the captures of a closure -/
inductive Job | one (b b' : Bind) | many (xs : List Var) (C C' : Env)

/-- Copying copies what a thing owns, all the way down, and shares what it borrows. The machine
    will happily copy a future; both copies then wait on the same box. -/
inductive Cp : Nat → Heap → Job → Nat → Heap → Prop
  | dat {N H b a c} : b.addr = some a → H a = some c → c.obj = .dat →
      Cp N H (.one b (.own N)) (N+1) (up H N (some (.mk0 .dat)))
  | fut {N H b a c f} : b.addr = some a → H a = some c → c.obj = .fut f →
      Cp N H (.one b (.own N)) (N+1) (up H N (some (.mk0 (.fut f))))
  | clo {N H b a c k caps C body C' N' H'} : b.addr = some a → H a = some c →
      c.obj = .clo k caps C body → Cp N H (.many caps C C') N' H' →
      Cp N H (.one b (.own N')) (N'+1) (up H' N' (some (.mk0 (.clo k caps C' body))))
  | nil {N H C} : Cp N H (.many [] C (fun _ => .gone)) N H
  | own {N H y ys C a b N1 H1 C' N2 H2} : C y = .own a → Cp N H (.one (.own a) b) N1 H1 →
      Cp N1 H1 (.many ys C C') N2 H2 → Cp N H (.many (y :: ys) C (up C' y b)) N2 H2
  | bor {N H y ys C a ls C' N2 H2} : C y = .bor a ls →
      Cp N H (.many ys C C') N2 H2 → Cp N H (.many (y :: ys) C (up C' y (C y))) N2 H2

/-- One step of the machine: next free address, heap, running program. It checks no ownership
    rule, and it doesn't check whether what it touches is still alive. -/
inductive Step (Δ : List FnDef) : Nat → Heap → Tree → Nat → Heap → Tree → Prop
  | nil {N H E} : Step Δ N H (.ev E .nil) N H (.ret .gone E)
  | new {N H E} : Step Δ N H (.ev E .new) (N+1) (up H N (some (.mk0 .dat))) (.ret (.own N) E)
  | mv {N H E x} : Step Δ N H (.ev E (.mv x)) N H (.ret (E x) (restEnv E [x]))
  | acc {N H E m x} : Step Δ N H (.ev E (.acc m x)) N H (.ret .gone E)
  | drop {N H E x a} : (E x).addr = some a →
      Step Δ N H (.ev E (.drop x)) N H (.drp [a] .gone (up E x .gone))
  | copy {N H E x b N' H'} : Cp N H (.one (E x) b) N' H' →
      Step Δ N H (.ev E (.copy x)) N' H' (.ret b E)
  | clo {N H E k caps body} : Step Δ N H (.ev E (.clo k caps body)) (N+1)
      (up H N (some (.mk0 (.clo k caps (capEnv caps E) body)))) (.ret (.own N) (restEnv E caps))
  /-- its owner calls a `once` closure: the captures move into the body, and it is used up -/
  | callOnce {N H E x a c caps C body} : (E x).addr = some a → H a = some c →
      c.obj = .clo .once caps C body →
      Step Δ N H (.ev E (.call .once x)) N
        (up H a (some { c with live := false, runs := c.runs + 1 }))
        (.frm none (.ev (capEnv caps C) body) (up E x .gone) [])
  /-- any other call lends the body what the closure holds. If the caller used it up, it is dropped
      afterwards. -/
  | call {N H E k' x a c k caps C body} : (E x).addr = some a → H a = some c →
      c.obj = .clo k caps C body → (k' ≠ .once ∨ k ≠ .once) →
      Step Δ N H (.ev E (.call k' x)) N (up H a (some { c with runs := c.runs + 1 }))
        (.frm (some a) (.ev (lendEnv caps C) body) (if k' = .once then up E x .gone else E)
          (if k' = .once then [a] else []))
  | lett {N H E x a b} : Step Δ N H (.ev E (.lett x a b)) N H (.bnd (.ev E a) x b)
  | loan {N H E m x e d a} : (E x).addr = some a →
      Step Δ N H (.ev E (.loan m x e d)) (N+1) (up H N (some (.mk0 .tok)))
        (.fin (.ev (up E x (.bor a (N :: (E x).toks))) e) x (E x) N d)
  | spawn {N H E caps a f b} : Step Δ N H (.ev E (.spawn caps a f b)) (N+2)
      (up (up H N (some (.mk0 .box))) (N+1) (some (.mk0 (.fut N))))
      (.par N (.ev (capEnv caps E) a) (.ev (up (restEnv E caps) f (.own (N+1))) b))
  | await {N H E x a c f r v} : (E x).addr = some a → H a = some c → c.obj = .fut f →
      H f = some r → r.res = some v →
      Step Δ N H (.ev E (.await x)) N (kill H a) (.ret (.own v) (up E x .gone))
  | app {N H E g xs fd} : Δ[g]? = some fd →
      Step Δ N H (.ev E (.app g xs)) N H (.frm none (.ev (argEnv E xs) fd.body) (restEnv E xs) [])
  | iteL {N H E a b} : Step Δ N H (.ev E (.ite a b)) N H (.ev E a)
  | iteR {N H E a b} : Step Δ N H (.ev E (.ite a b)) N H (.ev E b)
  | bnd {N H T x e N' H' T'} : Step Δ N H T N' H' T' → Step Δ N H (.bnd T x e) N' H' (.bnd T' x e)
  | bndRet {N H v E x e} : Step Δ N H (.bnd (.ret v E) x e) N H (.ev (up E x v) e)
  | fin {N H T x b l d N' H' T'} : Step Δ N H T N' H' T' →
      Step Δ N H (.fin T x b l d) N' H' (.fin T' x b l d)
  /-- the block is over: the loan ends and its cleanup starts -/
  | finRet {N H v E x b l d} :
      Step Δ N H (.fin (.ret v E) x b l d) N (kill H l) (.aft v (.ev (up E x b) d))
  | aft {N H T v N' H' T'} : Step Δ N H T N' H' T' → Step Δ N H (.aft v T) N' H' (.aft v T')
  | aftRet {N H u v E} : Step Δ N H (.aft v (.ret u E)) N H (.ret v E)
  | drp {N H a c as v E} : H a = some c →
      Step Δ N H (.drp (a :: as) v E) N (kill H a) (.drp (c.obj.owned ++ as) v E)
  | drpNil {N H v E} : Step Δ N H (.drp [] v E) N H (.ret v E)
  | frm {N H T o E as N' H' T'} : Step Δ N H T N' H' T' →
      Step Δ N H (.frm o T E as) N' H' (.frm o T' E as)
  | frmRet {N H v E' o E as} : Step Δ N H (.frm o (.ret v E') E as) N H (.drp as v E)
  | parL {N H c T U N' H' T'} : Step Δ N H T N' H' T' → Step Δ N H (.par c T U) N' H' (.par c T' U)
  | parR {N H c T U N' H' U'} : Step Δ N H U N' H' U' → Step Δ N H (.par c T U) N' H' (.par c T U')
  | parEnd {N H c v E U a r} : v.addr = some a → H c = some r →
      Step Δ N H (.par c (.ret v E) U) N (up H c (some { r with res := some a })) (.par c .over U)
  | parRet {N H c v E} : Step Δ N H (.par c .over (.ret v E)) N H (.ret v E)

inductive Steps (Δ : List FnDef) : Nat → Heap → Tree → Nat → Heap → Tree → Prop
  | refl {N H T} : Steps Δ N H T N H T
  | tail {N H T N1 H1 T1 N2 H2 T2} : Steps Δ N H T N1 H1 T1 → Step Δ N1 H1 T1 N2 H2 T2 →
      Steps Δ N H T N2 H2 T2

def H0 : Heap := fun _ => none
def E0 : Env := fun _ => .gone

/-- some schedule and some choice of branches takes `main` to this state -/
def Reach (Δ : List FnDef) (main : Exp) (N : Nat) (H : Heap) (T : Tree) : Prop :=
  Steps Δ 0 H0 (.ev E0 main) N H T

/-! ## 3. What "goes wrong" means. Said about the runtime only. -/

def liveA (H : Heap) (a : Addr) : Prop := ∃ c, H a = some c ∧ c.live = true

/-- the value is there, and every loan it was reached through is still running -/
def usable (H : Heap) (b : Bind) : Prop :=
  ∃ a, b.addr = some a ∧ liveA H a ∧ ∀ t, t ∈ b.toks → liveA H t

/-- names an expression uses as its very next action -/
def Exp.uses : Exp → List Var
  | .mv x | .acc _ x | .drop x | .copy x | .call _ x | .await x | .loan _ x _ _ => [x]
  | .clo _ caps _ => caps
  | .spawn caps _ _ _ => caps
  | .app _ xs => xs
  | _ => []

/-- `a` owns `d`, directly or through others -/
inductive OwnReach (H : Heap) : Addr → Addr → Prop
  | refl {a} : OwnReach H a a
  | step {a c b d} : H a = some c → b ∈ c.obj.owned → OwnReach H b d → OwnReach H a d

/-- Some task is about to use a dead value, a dead name, or a loan whose cleanup has started. -/
def DeadUse (H : Heap) : Tree → Prop
  | .ev E e => (∃ x, x ∈ e.uses ∧ ¬ usable H (E x)) ∨
      (∃ x a d, e = .copy x ∧ (E x).addr = some a ∧ OwnReach H a d ∧ ¬ liveA H d)
  | .bnd T _ _ | .fin T _ _ _ _ | .aft _ T | .frm _ T _ _ => DeadUse H T
  | .drp as _ _ => ∃ a, a ∈ as ∧ ¬ liveA H a
  | .par _ T U => DeadUse H T ∨ DeadUse H U
  | _ => False

/-- the place `p` of the running program owns `a`: a name, a value being handed on, a name that is
    lent out, or something queued to be dropped -/
def Tree.holds : Tree → List Nat → Addr → Prop
  | .ev E _, p, a => ∃ x, p = [x] ∧ E x = .own a
  | .ret v E, p, a => (p = [] ∧ v = .own a) ∨ ∃ x, p = [x] ∧ E x = .own a
  | .bnd T _ _, p, a => T.holds p a
  | .fin T _ b _ _, p, a => (p = [] ∧ b = .own a) ∨ ∃ q, p = 0 :: q ∧ T.holds q a
  | .aft v T, p, a => (p = [] ∧ v = .own a) ∨ ∃ q, p = 0 :: q ∧ T.holds q a
  | .drp as v E, p, a => (p = [] ∧ v = .own a) ∨ (∃ x, p = [0, x] ∧ E x = .own a) ∨
      ∃ i : Nat, p = [1, i] ∧ as[i]? = some a
  | .frm _ T E as, p, a => (∃ q, p = 0 :: q ∧ T.holds q a) ∨ (∃ x, p = [1, x] ∧ E x = .own a) ∨
      ∃ i : Nat, p = [2, i] ∧ as[i]? = some a
  | .par _ T U, p, a => (∃ q, p = 0 :: q ∧ T.holds q a) ∨ ∃ q, p = 1 :: q ∧ U.holds q a
  | .over, _, _ => False

/-- slot `y` of the live object `p` owns `v`: a closure owns a capture, a future owns its result -/
def HOwn (H : Heap) (p : Addr × Var) (v : Addr) : Prop :=
  ∃ c, H p.1 = some c ∧ c.live = true ∧
    ((∃ k caps C body, c.obj = .clo k caps C body ∧ p.2 ∈ caps ∧ C p.2 = .own v) ∨
     (∃ f r, c.obj = .fut f ∧ H f = some r ∧ r.res = some v ∧ p.2 = 0))

def Owner (H : Heap) (T : Tree) : List Nat ⊕ (Addr × Var) → Addr → Prop
  | .inl p, a => T.holds p a
  | .inr p, a => HOwn H p a

def TwoOwners (H : Heap) (T : Tree) : Prop :=
  ∃ p q a, p ≠ q ∧ Owner H T p a ∧ Owner H T q a

/-- the place `p` of the running program is inside a call of the closure `c` -/
def Tree.inside : Tree → List Nat → Addr → Prop
  | .bnd T _ _, p, c | .fin T _ _ _ _, p, c | .aft _ T, p, c => T.inside p c
  | .frm o T _ _, p, c => (p = [] ∧ o = some c) ∨ ∃ q, p = 0 :: q ∧ T.inside q c
  | .par _ T U, p, c => (∃ q, p = 0 :: q ∧ T.inside q c) ∨ ∃ q, p = 1 :: q ∧ U.inside q c
  | _, _, _ => False

def Obj.kindIs (k : Kind) : Obj → Prop
  | .clo k' _ _ _ => k' = k
  | _ => False

/-- two callers are inside one `mut` closure -/
def TwoInside (H : Heap) (T : Tree) : Prop :=
  ∃ p q a c, p ≠ q ∧ T.inside p a ∧ T.inside q a ∧ H a = some c ∧ c.obj.kindIs .mut

/-- the body of one `once` closure was started twice -/
def OnceTwice (H : Heap) : Prop :=
  ∃ a c, H a = some c ∧ c.obj.kindIs .once ∧ 2 ≤ c.runs

/-- the loan `l` can be reached from `b`: it came through `l`, or it is a closure holding such a thing -/
inductive Via (H : Heap) (l : Addr) : Bind → Prop
  | tok {b} : l ∈ b.toks → Via H l b
  | cap {b a c k caps C body y} : b.addr = some a → H a = some c → c.obj = .clo k caps C body →
      y ∈ caps → Via H l (C y) → Via H l b

/-- a waiting cleanup is next, and the block's value still holds the loan it is waiting for -/
def EarlyCleanup (H : Heap) : Tree → Prop
  | .fin (.ret v _) _ _ l _ => Via H l v
  | .fin T _ _ _ _ | .bnd T _ _ | .aft _ T | .frm _ T _ _ => EarlyCleanup H T
  | .par _ T U => EarlyCleanup H T ∨ EarlyCleanup H U
  | _ => False

/-- what an expression touches as its very next action, and how -/
def Exp.touch : Exp → Option (Mode × Var)
  | .acc m x => some (m, x)
  | .drop x | .await x | .call .once x | .call .mut x => some (.mut, x)
  | .copy x | .call .look x => some (.shr, x)
  | _ => none

def Tree.does : Tree → Mode → Addr → Prop
  | .ev E e, m, a => ∃ x, e.touch = some (m, x) ∧ (E x).addr = some a
  | .bnd T _ _, m, a | .fin T _ _ _ _, m, a | .aft _ T, m, a | .frm _ T _ _, m, a => T.does m a
  | .drp as _ _, m, a => m = .mut ∧ a ∈ as
  | .par _ T U, m, a => T.does m a ∨ U.does m a
  | _, _, _ => False

/-- two tasks are both about to touch one thing, and one of them is about to change it -/
def Tree.race : Tree → Prop
  | .bnd T _ _ | .fin T _ _ _ _ | .aft _ T | .frm _ T _ _ => T.race
  | .par _ T U => (∃ a m n, T.does m a ∧ U.does n a ∧ (m = .mut ∨ n = .mut)) ∨ T.race ∨ U.race
  | _ => False

/-! ## 4. The compiler -/

/-- The rules under test. `strict` is the design; each counterexample turns one off. -/
structure Rules where
  /-- a closure that drops what it owns is `once` -/
  dropIsOnce : Bool
  /-- a `mut` closure doesn't fit where `look` is asked for -/
  mutNotLook : Bool
  /-- a future can't be copied -/
  futNoCopy  : Bool
  /-- a name on loan, or something holding it, can't be the value of its block -/
  noLoanOut  : Bool
  /-- ... and "something holding it" includes a closure that captured it -/
  loanDeep   : Bool
  /-- a closure's type says whether it may be copied; its kind alone isn't enough -/
  copyInType : Bool

def strict : Rules := ⟨true, true, true, true, true, true⟩

/-- What the compiler knows about a live name. `srcs`: names whose loans it may hold.
    `ownCap`: something the closure being checked owns; only a relaxed rule looks at this. -/
structure Ent where
  ty     : Ty
  perm   : Perm
  srcs   : List Var
  ownCap : Bool
deriving DecidableEq, Repr

abbrev Ctx := Var → Option Ent

def Mode.perm : Mode → Perm | .shr => .shr | .mut => .mut

def cpTy (ru : Rules) : Ty → Bool
  | .dat => true
  | .fut => !ru.futNoCopy
  | .fn k cp _ => cp || (!ru.copyInType && k != .mut)

def Ty.bor : Ty → Bool | .fn _ _ b => b | _ => false

def fits (ru : Rules) : Ty → Ty → Bool
  | .dat, .dat | .fut, .fut => true
  | .fn k cp b, .fn k' cp' b' =>
      (k.le k' || (!ru.mutNotLook && k == .mut && k' == .look)) && (cp || !cp') && (!b || b')
  | _, _ => false

/-- How the body of a closure of kind `k` sees a capture. Only `once` gets it as it was. -/
def viewEnt (k : Kind) (e : Ent) : Ent :=
  match k with
  | .once => ⟨e.ty, e.perm, [], false⟩
  | .mut => ⟨e.ty, if e.perm = .own then .shr else e.perm, [], e.perm = .own⟩
  | .look => ⟨e.ty, .shr, [], e.perm = .own⟩

def capCtx (k : Kind) (Γ : Ctx) (xs : List Var) : Ctx :=
  fun y => if y ∈ xs then (Γ y).map (viewEnt k) else none

/-- after giving `xs` away: a look can be handed on and kept, nothing else can -/
def restCtx (Γ : Ctx) (xs : List Var) : Ctx := fun y =>
  if y ∈ xs then (Γ y).bind fun e => if e.perm = .shr then some e else none else Γ y

def capCp (ru : Rules) (Γ : Ctx) (xs : List Var) : Bool :=
  xs.all fun y => match Γ y with
    | some e => (e.perm == .own && cpTy ru e.ty) || e.perm == .shr
    | none => false
def capBor (Γ : Ctx) (xs : List Var) : Bool :=
  !xs.all fun y => match Γ y with
    | some e => e.perm == .own && !e.ty.bor
    | none => false
def srcsOf (Γ : Ctx) (xs : List Var) : List Var :=
  xs.flatMap fun y => match Γ y with | some e => e.srcs | none => []

/-- when a loan of `x` ends, so does every name that may hold it -/
def purge (x : Var) (Γ : Ctx) : Ctx :=
  fun y => (Γ y).bind fun e => if x ∈ e.srcs then none else some e

def joinCtx (Γ1 Γ2 : Ctx) : Ctx := fun y => if Γ1 y = Γ2 y then Γ1 y else none
def joinTy : Option Ent → Option Ent → Option (Option Ent)
  | none, none => some none
  | some a, some b =>
      if a.ty = b.ty ∧ a.perm = b.perm then some (some ⟨a.ty, a.perm, a.srcs ++ b.srcs, false⟩) else none
  | _, _ => none

def loanOk : Mode → Perm → Bool
  | .shr, _ => true
  | .mut, p => p != .shr

/-- the block's value would carry the loan of `x` out of its block -/
def loanOut (ru : Rules) (x : Var) : Option Ent → Bool
  | none => false
  | some w => ru.noLoanOut && (ru.loanDeep || w.perm != .own) && w.srcs.contains x

def argsOk (ru : Rules) (Γ : Ctx) : List Var → List (Ty × Perm) → Bool
  | [], [] => true
  | x :: xs, (t, p) :: ps =>
      (match Γ x with | some e => e.perm == p && fits ru e.ty t | none => false) && argsOk ru Γ xs ps
  | _, _ => false

/-- `chk ru Δ e Γ = some (t, Γ')`: `e` is accepted with the names in `Γ`. Its value is a `t`
    (`none`: no value), and `Γ'` is what is left. -/
def chk (ru : Rules) (Δ : List FnDef) : Exp → Ctx → Option (Option Ent × Ctx)
  | .nil, Γ => some (none, Γ)
  | .new, Γ => some (some ⟨.dat, .own, [], false⟩, Γ)
  | .mv x, Γ => match Γ x with
      | some e => some (some e, restCtx Γ [x])
      | none => none
  | .acc m x, Γ => match Γ x with
      | some e => if e.ty = .dat ∧ loanOk m e.perm then some (none, Γ) else none
      | none => none
  | .drop x, Γ => match Γ x with
      | some e => if e.perm = .own ∨ (ru.dropIsOnce = false ∧ e.ownCap = true)
          then some (none, up Γ x none) else none
      | none => none
  | .copy x, Γ => match Γ x with
      | some e => if cpTy ru e.ty then
          some (some ⟨e.ty, .own, if e.ty.bor then e.srcs else [], false⟩, Γ) else none
      | none => none
  | .clo k caps body, Γ =>
      if caps.Nodup ∧ caps.all fun y => (Γ y).isSome then
        match chk ru Δ body (capCtx k Γ caps) with
        | some (none, _) =>
            some (some ⟨.fn k (capCp ru Γ caps) (capBor Γ caps), .own, srcsOf Γ caps, false⟩,
              restCtx Γ caps)
        | _ => none
      else none
  | .call k x, Γ => match Γ x with
      | some e => match k, e.ty, e.perm with
          | .look, .fn .look _ _, .shr => some (none, Γ)
          | .mut, .fn k' _ _, .mut => if k'.le .mut then some (none, Γ) else none
          | .once, .fn _ _ _, .own => some (none, up Γ x none)
          | _, _, _ => none
      | none => none
  | .lett x a b, Γ => match chk ru Δ a Γ with
      | some (t, Γ1) => if Γ1 x = none then
          match chk ru Δ b (up Γ1 x t) with
          | some (t2, Γ2) => some (t2, up Γ2 x none)
          | none => none
        else none
      | none => none
  | .loan m x e d, Γ => match Γ x with
      | some u => if loanOk m u.perm then
          match chk ru Δ e (up Γ x (some ⟨u.ty, m.perm, x :: u.srcs, false⟩)) with
          | some (t, Γ1) =>
              if loanOut ru x t = false then
                match chk ru Δ d (up (purge x Γ1) x (some u)) with
                | some (none, Γ2) => some (t, Γ2)
                | _ => none
              else none
          | none => none
        else none
      | none => none
  | .spawn caps a f b, Γ =>
      if caps.Nodup ∧ caps.all fun y => (Γ y).isSome then
        match chk ru Δ a (capCtx .once Γ caps) with
        | some (some w, _) => if w.ty = .dat ∧ w.perm = .own then
            match chk ru Δ b (up (restCtx Γ caps) f (some ⟨.fut, .own, [], false⟩)) with
            | some (t, Γ2) => some (t, up Γ2 f none)
            | none => none
          else none
        | _ => none
      else none
  | .await x, Γ => match Γ x with
      | some e => if e.ty = .fut ∧ e.perm = .own then
          some (some ⟨.dat, .own, [], false⟩, up Γ x none) else none
      | none => none
  | .app g xs, Γ => match Δ[g]? with
      | some fd => if xs.Nodup ∧ argsOk ru Γ xs fd.params then
          some (fd.ret.map fun t => ⟨t, .own, [], false⟩, restCtx Γ xs) else none
      | none => none
  | .ite a b, Γ => match chk ru Δ a Γ, chk ru Δ b Γ with
      | some (t1, Γ1), some (t2, Γ2) => match joinTy t1 t2 with
          | some t => some (t, joinCtx Γ1 Γ2)
          | none => none
      | _, _ => none

def paramCtx (ps : List (Ty × Perm)) : Ctx :=
  fun i => ps[i]?.map fun p => ⟨p.1, p.2, [], false⟩

/-- A function returns what it owns: no borrow leaves by `return`. -/
def fnOk (ru : Rules) (Δ : List FnDef) (fd : FnDef) : Bool :=
  match chk ru Δ fd.body (paramCtx fd.params), fd.ret with
  | some (none, _), none => true
  | some (some e, _), some t => e.perm == .own && fits ru e.ty t && !t.bor
  | _, _ => false

def C0 : Ctx := fun _ => none

def accepted (ru : Rules) (Δ : List FnDef) (main : Exp) : Bool :=
  Δ.all (fnOk ru Δ) && (chk ru Δ main C0).isSome

/-! ## 5. The invariant

A resource says, for each address, what one part of the program may do with it. Ghost state: the
runtime knows nothing of it. `kept` is owned through a closure rather than by a name. -/

inductive Q | own | kept | mut | shr
deriving DecidableEq

abbrev Res := Addr → Option (Q × Obj)

def Perm.q : Perm → Q | .own => .own | .mut => .mut | .shr => .shr

/-- what holding a closure with `q` gives on a capture held with `p` -/
def sub : Q → Perm → Q
  | .shr, _ => .shr
  | _, .shr => .shr
  | .mut, _ => .mut
  | _, .mut => .mut
  | _, .own => .kept

def Mode.low : Mode → Q → Q
  | .shr, _ => .shr
  | .mut, .shr => .shr
  | .mut, _ => .mut

theorem low_sub (m : Mode) (q : Q) (p : Perm) : sub (m.low q) p = m.low (sub q p) := by
  cases m <;> cases q <;> cases p <;> rfl

def viewCtx (k : Kind) (caps : List Var) (ec : Var → Ent) : Ctx :=
  fun y => if y ∈ caps then some (viewEnt k (ec y)) else none

/-- `Base R p q b F a o`: `b` points at `a`, held as `p`, and all it needs lies in `F` -/
structure Base (R : Res) (p : Perm) (q : Q) (b : Bind) (F : Addr → Prop) (a : Addr) (o : Obj) :
    Prop where
  addr : b.addr = some a
  isOwn : p = .own ↔ b = .own a
  toks : ∀ t, t ∈ b.toks → F t ∧ R t = some (.shr, .tok)
  mem  : F a
  res  : R a = some (q, o)

/-- `b` is a good value of type `ty`, held as `p`; `F` is exactly what it can reach -/
inductive VOK (Δ : List FnDef) (R : Res) : Ty → Perm → Q → Bind → (Addr → Prop) → Prop
  | dat {p q b F a} : Base R p q b F a .dat → (∀ a', F a' → a' = a ∨ a' ∈ b.toks) →
      VOK Δ R .dat p q b F
  | fut {p q b F a f} : Base R p q b F a (.fut f) → (∀ a', F a' → a' = a ∨ a' ∈ b.toks) →
      VOK Δ R .fut p q b F
  | clo {p q b F a k k' cp bor caps C body} (ec : Var → Ent) (G : Var → Addr → Prop) :
      Base R p q b F a (.clo k caps C body) →
      (∀ a', F a' → a' = a ∨ a' ∈ b.toks ∨ ∃ y, y ∈ caps ∧ G y a') →
      (∀ y, y ∈ caps → VOK Δ R (ec y).ty (ec y).perm (sub q (ec y).perm) (C y) (G y)) →
      (∀ y, y ∈ caps → ∀ a', G y a' → F a' ∧ a' ≠ a) →
      (∀ y z, y ∈ caps → z ∈ caps → y ≠ z → ∀ a', G y a' → G z a' → ∃ o, R a' = some (.shr, o)) →
      caps.Nodup →
      (∃ Γ', chk strict Δ body (viewCtx k caps ec) = some (none, Γ')) →
      k.le k' = true →
      (cp = true → ∀ y, y ∈ caps →
        ((ec y).perm = .own ∧ cpTy strict (ec y).ty = true) ∨ (ec y).perm = .shr) →
      (bor = false → ∀ y, y ∈ caps → (ec y).perm = .own ∧ (ec y).ty.bor = false) →
      VOK Δ R (.fn k' cp bor) p q b F

section
variable {Δ : List FnDef}

theorem VOK.base {R ty p q b F} (h : VOK Δ R ty p q b F) : ∃ a o, Base R p q b F a o := by
  cases h with
  | dat h _ => exact ⟨_, _, h⟩
  | fut h _ => exact ⟨_, _, h⟩
  | clo _ _ h => exact ⟨_, _, h⟩

theorem VOK.inR {R ty p q b F} (h : VOK Δ R ty p q b F) : ∀ a, F a → ∃ q o, R a = some (q, o) := by
  induction h with
  | dat h h2 =>
    intro a ha; rcases h2 a ha with rfl | h3
    · exact ⟨_, _, h.res⟩
    · exact ⟨_, _, (h.toks _ h3).2⟩
  | fut h h2 =>
    intro a ha; rcases h2 a ha with rfl | h3
    · exact ⟨_, _, h.res⟩
    · exact ⟨_, _, (h.toks _ h3).2⟩
  | clo ec G h h2 _ _ _ _ _ _ _ _ ih =>
    intro a ha; rcases h2 a ha with rfl | h3 | ⟨y, hy, hg⟩
    · exact ⟨_, _, h.res⟩
    · exact ⟨_, _, (h.toks _ h3).2⟩
    · exact ih y hy a hg

/-- through a look everything is a look -/
theorem VOK.shr {R ty p q b F} (h : VOK Δ R ty p q b F) (hq : q = .shr) :
    ∀ a, F a → ∃ o, R a = some (.shr, o) := by
  induction h with
  | dat h h2 =>
    intro a ha; rcases h2 a ha with rfl | h3
    · exact ⟨_, hq ▸ h.res⟩
    · exact ⟨_, (h.toks _ h3).2⟩
  | fut h h2 =>
    intro a ha; rcases h2 a ha with rfl | h3
    · exact ⟨_, hq ▸ h.res⟩
    · exact ⟨_, (h.toks _ h3).2⟩
  | clo ec G h h2 _ _ _ _ _ _ _ _ ih =>
    intro a ha; rcases h2 a ha with rfl | h3 | ⟨y, hy, hg⟩
    · exact ⟨_, hq ▸ h.res⟩
    · exact ⟨_, (h.toks _ h3).2⟩
    · exact ih y hy (by subst hq; cases (ec y).perm <;> rfl) a hg

theorem sub_own {q p} : sub q p ≠ .own := by cases q <;> cases p <;> simp [sub]

/-- only the value itself can be owned by the name -/
theorem VOK.top {R ty p q b F} (h : VOK Δ R ty p q b F) :
    ∀ a o, F a → R a = some (.own, o) → q = .own ∧ b.addr = some a := by
  induction h with
  | dat h h2 =>
    intro a o ha hr; rcases h2 a ha with rfl | h3
    · rw [h.res] at hr; simp at hr; exact ⟨hr.1, h.addr⟩
    · rw [(h.toks _ h3).2] at hr; simp at hr
  | fut h h2 =>
    intro a o ha hr; rcases h2 a ha with rfl | h3
    · rw [h.res] at hr; simp at hr; exact ⟨hr.1, h.addr⟩
    · rw [(h.toks _ h3).2] at hr; simp at hr
  | clo ec G h h2 _ _ _ _ _ _ _ _ ih =>
    intro a o ha hr; rcases h2 a ha with rfl | h3 | ⟨y, hy, hg⟩
    · rw [h.res] at hr; simp at hr; exact ⟨hr.1, h.addr⟩
    · rw [(h.toks _ h3).2] at hr; simp at hr
    · exact absurd (ih y hy a o hg hr).1 sub_own

/-- something that holds no borrow owns all it can reach -/
theorem VOK.nobor {R ty p q b F} (h : VOK Δ R ty p q b F) (hp : p = .own) (hb : ty.bor = false)
    (hq : q = .own ∨ q = .kept) :
    ∀ a, F a → ∃ q o, R a = some (q, o) ∧ (q = .own ∨ q = .kept) := by
  induction h with
  | dat h h2 =>
    have hb' := h.isOwn.1 hp
    intro a ha; rcases h2 a ha with rfl | h3
    · exact ⟨_, _, h.res, hq⟩
    · rw [hb'] at h3; simp [Bind.toks] at h3
  | fut h h2 =>
    have hb' := h.isOwn.1 hp
    intro a ha; rcases h2 a ha with rfl | h3
    · exact ⟨_, _, h.res, hq⟩
    · rw [hb'] at h3; simp [Bind.toks] at h3
  | clo ec G h h2 _ _ _ _ _ _ _ hbor ih =>
    have hb' := h.isOwn.1 hp
    intro a ha; rcases h2 a ha with rfl | h3 | ⟨y, hy, hg⟩
    · exact ⟨_, _, h.res, hq⟩
    · rw [hb'] at h3; simp [Bind.toks] at h3
    · have := hbor hb y hy
      refine ih y hy this.1 this.2 ?_ a hg
      rw [this.1]; rcases hq with rfl | rfl <;> simp [sub]

/-- `none`: the same; `some m`: everything lent on with `m` -/
def lw : Option Mode → Q → Q | none, q => q | some m, q => m.low q

theorem VOK.lower {R R' : Res} (l : Option Mode) {ty p q b F} (h : VOK Δ R ty p q b F)
    (hR : ∀ a q o, F a → R a = some (q, o) → R' a = some (lw l q, o)) :
    VOK Δ R' ty p (lw l q) b F := by
  have shr : lw l .shr = .shr := by rcases l with _ | _ | _ <;> rfl
  have base : ∀ {p q b F a o}, (∀ a q o, F a → R a = some (q, o) → R' a = some (lw l q, o)) →
      Base R p q b F a o → Base R' p (lw l q) b F a o := fun hR h =>
    ⟨h.addr, h.isOwn, fun t ht => ⟨(h.toks t ht).1, by
      rw [hR _ _ _ (h.toks t ht).1 (h.toks t ht).2, shr]⟩, h.mem, hR _ _ _ h.mem h.res⟩
  induction h with
  | dat h h2 => exact .dat (base hR h) h2
  | fut h h2 => exact .fut (base hR h) h2
  | clo ec G h h2 h3 h4 h5 h6 h7 h8 h9 h10 ih =>
    refine .clo ec G (base hR h) h2 (fun y hy => ?_) h4 (fun y z hy hz hne a ha hb => ?_)
      h6 h7 h8 h9 h10
    · have := ih y hy (fun a q o ha hr => hR a q o (h4 y hy a ha).1 hr)
      have e : ∀ q p, sub (lw l q) p = lw l (sub q p) := by
        intro q p; cases l; rfl; exact low_sub _ _ _
      rw [e]; exact this
    · obtain ⟨o, ho⟩ := h5 y z hy hz hne a ha hb
      exact ⟨o, by rw [hR _ _ _ (h4 y hy a ha).1 ho, shr]⟩

theorem VOK.congr {R R' : Res} {ty p q b F} (h : VOK Δ R ty p q b F)
    (hR : ∀ a, F a → R' a = R a) : VOK Δ R' ty p q b F :=
  h.lower none (fun a q o ha hr => by rw [hR a ha, hr]; rfl)

theorem Kind.le_trans {a b c : Kind} : a.le b = true → b.le c = true → a.le c = true := by
  cases a <;> cases b <;> cases c <;> simp [Kind.le]

theorem VOK.fits {R ty ty' p q b F} (h : VOK Δ R ty p q b F) (hf : fits strict ty ty' = true) :
    VOK Δ R ty' p q b F := by
  cases h with
  | dat h h2 => cases ty' <;> simp [Clo.fits] at hf; exact .dat h h2
  | fut h h2 => cases ty' <;> simp [Clo.fits] at hf; exact .fut h h2
  | clo ec G h h2 h3 h4 h5 h6 h7 h8 h9 h10 =>
    cases ty' with
    | dat | fut => simp [Clo.fits] at hf
    | fn k cp bor =>
      simp [Clo.fits, strict] at hf
      exact .clo ec G h h2 h3 h4 h5 h6 h7 (Kind.le_trans h8 hf.1.1)
        (fun hc => h9 (by grind)) (fun hc => h10 (by grind))

theorem fits_refl (ty : Ty) : Clo.fits strict ty ty = true := by
  cases ty with
  | fn k a b => cases k <;> cases a <;> cases b <;> rfl
  | _ => rfl

/-- What a family of names (or one name, or a value and some names) may rely on. `ρ x` is what a
    running loan of `x` locks. -/
structure EOKF {I : Type} (Δ : List FnDef) (ρ : Var → Addr → Prop) (Γ : I → Option Ent)
    (E : I → Bind) (R : Res) (F : I → Addr → Prop) : Prop where
  own1 : ∀ i a, E i = .own a → ∃ o, R a = some (.own, o)
  own2 : ∀ i j a, E i = .own a → E j = .own a → i = j
  val  : ∀ i e, Γ i = some e → VOK Δ R e.ty e.perm e.perm.q (E i) (F i)
  sep  : ∀ i j e e', i ≠ j → Γ i = some e → Γ j = some e' → ∀ a, F i a → F j a →
    ∃ o, R a = some (.shr, o)
  reg  : ∀ i e z a, Γ i = some e → z ∉ e.srcs → F i a → ρ z a →
    ∃ q o, R a = some (q, o) ∧ (q = .own ∨ q = .kept)

def EOK {I : Type} (Δ : List FnDef) (ρ : Var → Addr → Prop) (Γ : I → Option Ent) (E : I → Bind)
    (R : Res) : Prop := ∃ F, EOKF Δ ρ Γ E R F

/-- names, plus one unnamed value -/
def ext {α : Type} (f : Var → α) (v : α) : Option Var → α | none => v | some x => f x

def Post (Δ : List FnDef) (ρ : Var → Addr → Prop) (Γ : Ctx) (t : Option Ent) (v : Bind) (E : Env)
    (R : Res) : Prop := EOK Δ ρ (ext Γ t) (ext E v) R ∧ (t = none → v = .gone)
abbrev SOK (Δ : List FnDef) (ρ : Var → Addr → Prop) (Γ : Ctx) (E : Env) (R : Res) : Prop :=
  Post Δ ρ Γ none .gone E R

/-- rename, forget, weaken -/
theorem EOKF.reindex {I J : Type} {ρ ρ' Γ E R F} {Γ' : J → Option Ent} {E' : J → Bind}
    (h : EOKF (I := I) Δ ρ Γ E R F) (g : J → Option I)
    (hE : ∀ j a, E' j = .own a → ∃ i, g j = some i ∧ E i = .own a)
    (hΓ : ∀ j e', Γ' j = some e' → ∃ i e, g j = some i ∧ Γ i = some e ∧ E' j = E i ∧
      Clo.fits strict e.ty e'.ty = true ∧ e.perm = e'.perm ∧
      ∀ z, z ∉ e'.srcs → z ∉ e.srcs ∨ ∀ a, ¬ ρ' z a)
    (hρ : ∀ z a, ρ' z a → ρ z a)
    (hg : ∀ j j' i, g j = some i → g j' = some i → j = j' ∨ ((∀ a, E i ≠ .own a) ∧
      ∀ e, Γ i = some e → e.perm = .shr)) :
    EOK Δ ρ' Γ' E' R := by
  classical
  refine ⟨fun j => match g j with | some i => F i | none => fun _ => False, ?_, ?_, ?_, ?_, ?_⟩
  · intro j a hj; obtain ⟨i, _, h2⟩ := hE j a hj; exact h.own1 i a h2
  · intro j j' a hj hj'
    obtain ⟨i, h1, h2⟩ := hE j a hj
    obtain ⟨i', h1', h2'⟩ := hE j' a hj'
    have := h.own2 _ _ _ h2 h2'; subst this
    rcases hg _ _ _ h1 h1' with h3 | h3
    · exact h3
    · exact absurd h2 (h3.1 a)
  · intro j e' hj
    obtain ⟨i, e, h1, h2, h3, h4, h5, h6⟩ := hΓ j e' hj
    simp only [h1]; rw [h3, ← h5]; exact (h.val i e h2).fits h4
  · intro j j' e e' hne hj hj' a ha hb
    obtain ⟨i, e1, h1, h2, h3, h4, h5, h6⟩ := hΓ j e hj
    obtain ⟨i', e1', h1', h2', h3', h4', h5', h6'⟩ := hΓ j' e' hj'
    simp only [h1] at ha; simp only [h1'] at hb
    by_cases hi : i = i'
    · subst hi
      rcases hg _ _ _ h1 h1' with h | h7
      · exact absurd h hne
      · exact (h.val i e1 h2).shr (by rw [h7.2 e1 h2]; rfl) a ha
    · exact h.sep i i' _ _ hi h2 h2' a ha hb
  · intro j e' z a hj hz ha hr
    obtain ⟨i, e, h1, h2, h3, h4, h5, h6⟩ := hΓ j e' hj
    simp only [h1] at ha
    rcases h6 z hz with h7 | h7
    · exact h.reg i e z a h2 h7 ha (hρ _ _ hr)
    · exact absurd hr (h7 a)

theorem EOKF.mono {I : Type} {ρ Γ E R F R'} (h : EOKF (I := I) Δ ρ Γ E R F)
    (h1 : ∀ i e a, Γ i = some e → F i a → R' a = R a)
    (h2 : ∀ i a, E i = .own a → R' a = R a) : EOKF Δ ρ Γ E R' F := by
  refine ⟨?_, h.own2, ?_, ?_, ?_⟩
  · intro i a hi; rw [h2 i a hi]; exact h.own1 i a hi
  · intro i e hi; exact (h.val i e hi).congr (fun a ha => h1 i e a hi ha)
  · intro i j e e' hne hi hj a ha hb; rw [h1 i e a hi ha]; exact h.sep i j e e' hne hi hj a ha hb
  · intro i e z a hi hz ha hr; rw [h1 i e a hi ha]; exact h.reg i e z a hi hz ha hr

theorem EOK.grow {I : Type} {ρ Γ E R R'} (h : EOK (I := I) Δ ρ Γ E R)
    (h1 : ∀ a, R a ≠ none → R' a = R a) : EOK Δ ρ Γ E R' := by
  obtain ⟨F, h⟩ := h
  refine ⟨F, h.mono (fun i e a hi ha => h1 a ?_) (fun i a hi => h1 a ?_)⟩
  · obtain ⟨q, o, h3⟩ := (h.val i e hi).inR a ha; simp [h3]
  · obtain ⟨o, h3⟩ := h.own1 i a hi; simp [h3]

/-! ### Splitting and joining -/

def jn (R1 R2 : Res) : Res := fun a => match R1 a with | some p => some p | none => R2 a

/-- two parts of the program get along: what both can reach, both only look at -/
def Compat (R1 R2 : Res) : Prop :=
  ∀ a, R1 a = none ∨ R2 a = none ∨ ∃ o, R1 a = some (.shr, o) ∧ R2 a = some (.shr, o)

/-- borrows never go away by themselves -/
def Pers (R R' : Res) : Prop :=
  ∀ a q o, R a = some (q, o) → q = .mut ∨ q = .shr → R' a = some (q, o)

theorem Pers.refl (R : Res) : Pers R R := fun _ _ _ h _ => h
theorem Pers.trans {R1 R2 R3 : Res} (h1 : Pers R1 R2) (h2 : Pers R2 R3) : Pers R1 R3 :=
  fun a q o h hq => h2 a q o (h1 a q o h hq) hq

theorem Compat.symm {R1 R2 : Res} (h : Compat R1 R2) : Compat R2 R1 := by
  intro a; rcases h a with h | h | ⟨o, h, h'⟩
  · exact .inr (.inl h)
  · exact .inl h
  · exact .inr (.inr ⟨o, h', h⟩)

theorem jn_comm {R1 R2 : Res} (h : Compat R1 R2) : jn R1 R2 = jn R2 R1 := by
  funext a; simp only [jn]; rcases h a with h | h | ⟨o, h, h'⟩ <;> grind

theorem jn_assoc (R1 R2 R3 : Res) : jn (jn R1 R2) R3 = jn R1 (jn R2 R3) := by
  funext a; simp only [jn]; grind

theorem jn_r {R1 R2 : Res} (h : Compat R1 R2) {a p} (h2 : R2 a = some p) : jn R1 R2 a = some p := by
  simp only [jn]; have := h a; grind
theorem jn_l {R1 R2 : Res} {a p} (h2 : R1 a = some p) : jn R1 R2 a = some p := by
  simp only [jn, h2]
theorem jn_or {R1 R2 : Res} {a p} (h : jn R1 R2 a = some p) : R1 a = some p ∨ R2 a = some p := by
  simp only [jn] at h; grind
theorem jn_none {R1 R2 : Res} {a} : jn R1 R2 a = none ↔ R1 a = none ∧ R2 a = none := by
  simp only [jn]; grind

theorem Compat.assoc {R1 R2 R3 : Res} (h : Compat R1 R2) (h' : Compat (jn R1 R2) R3) :
    Compat R1 (jn R2 R3) ∧ Compat R2 R3 := by
  constructor <;> intro a <;> have h1 := h a <;> have h2 := h' a <;> simp only [jn] at * <;> grind
theorem Compat.assoc' {R1 R2 R3 : Res} (h : Compat R1 (jn R2 R3)) (h' : Compat R2 R3) :
    Compat R1 R2 ∧ Compat (jn R1 R2) R3 := by
  constructor <;> intro a <;> have h1 := h a <;> have h2 := h' a <;> simp only [jn] at * <;> grind

theorem Pers.jn {R1 R1' R2 : Res} (h : Pers R1 R1') (hc : Compat R1' R2) :
    Pers (jn R1 R2) (jn R1' R2) := by
  intro a q o h1 hq
  rcases jn_or h1 with h1 | h1
  · exact jn_l (h a q o h1 hq)
  · exact jn_r hc h1

theorem EOK.inl {I : Type} {ρ Γ E R1 R2} (h : EOK (I := I) Δ ρ Γ E R1) : EOK Δ ρ Γ E (jn R1 R2) :=
  h.grow (fun a ha => by simp only [jn]; grind)
theorem EOK.inr {I : Type} {ρ Γ E R1 R2} (hc : Compat R1 R2) (h : EOK (I := I) Δ ρ Γ E R2) :
    EOK Δ ρ Γ E (jn R1 R2) := by rw [jn_comm hc]; exact h.inl

open Classical in
noncomputable def part1 (R : Res) (U : Addr → Prop) : Res := fun a => if U a then R a else none
open Classical in
noncomputable def part2 (R : Res) (U : Addr → Prop) : Res :=
  fun a => if U a ∧ ¬ ∃ o, R a = some (.shr, o) then none else R a

theorem part_jn (R U) : jn (part1 R U) (part2 R U) = R := by
  funext a; by_cases h1 : U a <;> by_cases h2 : ∃ o, R a = some (.shr, o) <;> simp only [jn, part1, part2, h1, h2] <;> cases hr : R a <;> simp_all
theorem part_compat (R U) : Compat (part1 R U) (part2 R U) := by
  intro a; by_cases h1 : U a <;> by_cases h2 : ∃ o, R a = some (.shr, o) <;> simp [part1, part2, h1, h2]

/-- hand the names in `X` to one part, the rest to another -/
theorem EOKF.split {I : Type} {ρ Γ E R F} (h : EOKF (I := I) Δ ρ Γ E R F) (X : I → Prop)
    (hX : ∀ i, X i → ∃ e, Γ i = some e) :
    ∃ R1 R2, jn R1 R2 = R ∧ Compat R1 R2 ∧
      (∀ (Γ1 : I → Option Ent) (E1 : I → Bind), (∀ i e, Γ1 i = some e → X i ∧ Γ i = some e) →
        (∀ i a, E1 i = .own a → X i ∧ E i = .own a) → (∀ i, X i → E1 i = E i) →
        EOKF Δ ρ Γ1 E1 R1 F) ∧
      (∀ (Γ2 : I → Option Ent) (E2 : I → Bind),
        (∀ i e, Γ2 i = some e → Γ i = some e ∧ E2 i = E i ∧ (X i → e.perm = .shr)) →
        (∀ i a, E2 i = .own a → ¬ X i ∧ E i = .own a) → EOKF Δ ρ Γ2 E2 R2 F) := by
  let U : Addr → Prop := fun a => ∃ i, X i ∧ F i a
  refine ⟨part1 R U, part2 R U, part_jn R U, part_compat R U, ?_, ?_⟩
  · intro Γ1 E1 h1 h2 h3
    have hh : EOKF Δ ρ Γ1 E1 R F := by
      refine ⟨?_, ?_, ?_, ?_, ?_⟩
      · intro i a hi; exact h.own1 i a (h2 i a hi).2
      · intro i j a hi hj; exact h.own2 i j a (h2 i a hi).2 (h2 j a hj).2
      · intro i e hi; rw [h3 i (h1 i e hi).1]; exact h.val i e (h1 i e hi).2
      · intro i j e e' hne hi hj; exact h.sep i j e e' hne (h1 i e hi).2 (h1 j e' hj).2
      · intro i e z a hi; exact h.reg i e z a (h1 i e hi).2
    refine hh.mono ?_ ?_
    · intro i e a hi ha; simp only [part1]; rw [if_pos]; exact ⟨i, (h1 i e hi).1, ha⟩
    · intro i a hi; simp only [part1]; rw [if_pos]
      obtain ⟨e, he⟩ := hX i (h2 i a hi).1
      obtain ⟨a', o, hb⟩ := (h.val i e he).base
      have := hb.addr; rw [(h2 i a hi).2] at this; simp [Bind.addr] at this
      exact ⟨i, (h2 i a hi).1, this ▸ hb.mem⟩
  · intro Γ2 E2 h1 h2
    have hh : EOKF Δ ρ Γ2 E2 R F := by
      refine ⟨?_, ?_, ?_, ?_, ?_⟩
      · intro i a hi; exact h.own1 i a (h2 i a hi).2
      · intro i j a hi hj; exact h.own2 i j a (h2 i a hi).2 (h2 j a hj).2
      · intro i e hi; rw [(h1 i e hi).2.1]; exact h.val i e (h1 i e hi).1
      · intro i j e e' hne hi hj; exact h.sep i j e e' hne (h1 i e hi).1 (h1 j e' hj).1
      · intro i e z a hi; exact h.reg i e z a (h1 i e hi).1
    refine hh.mono ?_ ?_
    · intro i e a hi ha; simp only [part2]; rw [if_neg]
      rintro ⟨⟨j, hj, hf⟩, hn⟩
      by_cases hij : i = j
      · subst hij
        exact hn ((h.val i e (h1 i e hi).1).shr (by rw [(h1 i e hi).2.2 hj]; rfl) a ha)
      · obtain ⟨e', he'⟩ := hX j hj
        exact hn (h.sep i j e e' hij (h1 i e hi).1 he' a ha hf)
    · intro i a hi; simp only [part2]; rw [if_neg]
      rintro ⟨⟨j, hj, hf⟩, hn⟩
      obtain ⟨e', he'⟩ := hX j hj
      obtain ⟨o, ho⟩ := h.own1 i a (h2 i a hi).2
      obtain ⟨h4, h5⟩ := (h.val j e' he').top a o hf ho
      have h6 : e'.perm = .own := by cases hp : e'.perm <;> simp [hp, Perm.q] at h4 ⊢
      obtain ⟨a', o', hb⟩ := (h.val j e' he').base
      have h7 := hb.isOwn.1 h6
      have h8 := hb.addr; rw [h5] at h8; simp at h8; subst h8
      have := h.own2 i j a (h2 i a hi).2 h7
      exact (h2 i a hi).1 (this ▸ hj)

theorem Post.inl {ρ Γ t v E R1 R2} (h : Post Δ ρ Γ t v E R1) : Post Δ ρ Γ t v E (jn R1 R2) :=
  ⟨h.1.inl, h.2⟩
theorem Post.inr {ρ Γ t v E R1 R2} (hc : Compat R1 R2) (h : Post Δ ρ Γ t v E R2) :
    Post Δ ρ Γ t v E (jn R1 R2) := ⟨h.1.inr hc, h.2⟩

/-- a value from one part, names from another -/
theorem Post.join {ρ Γ t v E R1 R2 ρ0} {Γ0 E0'} (hc : Compat R1 R2)
    (h1 : Post Δ ρ0 Γ0 t v E0' R1) (h2 : SOK Δ ρ Γ E R2)
    (hr : ∀ e, t = some e → (e.perm = .own ∧ e.ty.bor = false) ∨ ρ0 = ρ) :
    Post Δ ρ Γ t v E (jn R1 R2) := by
  obtain ⟨⟨F1, h1⟩, hg⟩ := h1
  obtain ⟨⟨F2, h2⟩, _⟩ := h2
  refine ⟨?_, hg⟩
  have k1 : ∀ a e, t = some e → F1 none a → ∃ q o, R1 a = some (q, o) := fun a e he ha =>
    (h1.val none e he).inR a ha
  have k2 : ∀ x a e, Γ x = some e → F2 (some x) a → ∃ q o, R2 a = some (q, o) := fun x a e he ha =>
    (h2.val (some x) e he).inR a ha
  have ow : ∀ x a, v = .own a → E x = .own a → False := by
    intro x a hv hx
    obtain ⟨o, h3⟩ := h1.own1 none a hv
    obtain ⟨o', h4⟩ := h2.own1 (some x) a hx
    rcases hc a with h | h | ⟨_, h, _⟩ <;> simp_all
  have sp : ∀ x a e e', t = some e → Γ x = some e' → F1 none a → F2 (some x) a →
      ∃ o, jn R1 R2 a = some (.shr, o) := by
    intro x a e e' h3 h4 h5 h6
    obtain ⟨q, o, h7⟩ := k1 a e h3 h5
    obtain ⟨q', o', h8⟩ := k2 x a e' h4 h6
    rcases hc a with h | h | ⟨o, h, _⟩
    · simp_all
    · simp_all
    · exact ⟨o, jn_l h⟩
  refine ⟨fun i => match i with | none => F1 none | some x => F2 (some x), ?_, ?_, ?_, ?_, ?_⟩
  · intro i a hi
    cases i with
    | none => obtain ⟨o, h⟩ := h1.own1 none a hi; exact ⟨o, jn_l h⟩
    | some x => obtain ⟨o, h⟩ := h2.own1 (some x) a hi; exact ⟨o, jn_r hc h⟩
  · intro i j a hi hj
    cases i <;> cases j
    · rfl
    · exact (ow _ a hi hj).elim
    · exact (ow _ a hj hi).elim
    · exact h2.own2 _ _ a hi hj
  · intro i e hi
    cases i with
    | none =>
      refine (h1.val none e hi).congr (fun a ha => ?_)
      obtain ⟨q, o, h⟩ := k1 a e hi ha; rw [h, jn_l h]
    | some x =>
      refine (h2.val (some x) e hi).congr (fun a ha => ?_)
      obtain ⟨q, o, h⟩ := k2 x a e hi ha; rw [h, jn_r hc h]
  · intro i j e e' hne hi hj a ha hb
    cases i <;> cases j
    · exact absurd rfl hne
    · exact sp _ a _ _ hi hj ha hb
    · exact sp _ a _ _ hj hi hb ha
    · obtain ⟨o, h⟩ := h2.sep _ _ e e' hne hi hj a ha hb; exact ⟨o, jn_r hc h⟩
  · intro i e z a hi hz ha hr'
    cases i with
    | none =>
      rcases hr e hi with h | h
      · obtain ⟨q, o, h3, h4⟩ := (h1.val none e hi).nobor h.1 h.2 (by rw [h.1]; exact .inl rfl) a ha
        exact ⟨q, o, jn_l h3, h4⟩
      · subst h
        obtain ⟨q, o, h3, h4⟩ := h1.reg none e z a hi hz ha hr'
        exact ⟨q, o, jn_l h3, h4⟩
    | some x =>
      obtain ⟨q, o, h3, h4⟩ := h2.reg (some x) e z a hi hz ha hr'
      exact ⟨q, o, jn_r hc h3, h4⟩

/-! ### Lending: the inner part gets less, and what was lent comes back -/

/-- `Rin` is `R` with the places in `S` lent on -/
def Low (R Rin : Res) (S : Addr → Prop) : Prop :=
  (∀ a, ¬ S a → Rin a = R a) ∧
  ∀ a, S a → ∃ q q' o, R a = some (q, o) ∧ q ≠ .shr ∧ (q' = .mut ∨ q' = .shr) ∧ Rin a = some (q', o)

open Classical in
noncomputable def rest (S : Addr → Prop) (R R' : Res) : Res := fun a => if S a then R a else R' a

theorem rest_in {S R R'} {a : Addr} (h : S a) : rest S R R' a = R a := by simp [rest, h]
theorem rest_out {S R R'} {a : Addr} (h : ¬ S a) : rest S R R' a = R' a := by simp [rest, h]

theorem Low.compat {R Rin S Rf} (h : Low R Rin S) (hc : Compat R Rf) : Compat Rin Rf := by
  intro a
  by_cases hs : S a
  · obtain ⟨q, q', o, h1, h2, h3, h4⟩ := h.2 a hs
    have := hc a; rw [h1] at this; simp [h2] at this; exact .inr (.inl this)
  · rw [h.1 a hs]; exact hc a

/-- How the heap and the resource of the whole program fit together. -/
structure HOK (N : Nat) (H : Heap) (R : Res) : Prop where
  dom    : ∀ a, N ≤ a → H a = none
  res    : ∀ a q o, R a = some (q, o) → ∃ c, H a = some c ∧ c.obj = o ∧ c.live = true
  once   : ∀ a c, H a = some c → c.obj.kindIs .once → c.runs ≤ 1 ∧ (c.live = true → c.runs = 0)
  own_ne : ∀ p v o, HOwn H p v → R v ≠ some (.own, o)
  own_u  : ∀ p p' v, HOwn H p v → HOwn H p' v → p = p'
  own_in : ∀ p v, HOwn H p v → H v ≠ none
  fres   : ∀ a c f r v, H a = some c → c.live = true → c.obj = .fut f → H f = some r →
    r.res = some v → R v = none ∧ ∃ cv, H v = some cv ∧ cv.live = true ∧ cv.obj = .dat
  fut_u  : ∀ a a' c c' f, H a = some c → H a' = some c' → c.live = true → c'.live = true →
    c.obj = .fut f → c'.obj = .fut f → a = a'
  fut_in : ∀ a c f, H a = some c → c.obj = .fut f → H f ≠ none

/-- what a step may do to ownership inside the heap, seen from outside -/
def Guar (H H' : Heap) (R : Res) : Prop :=
  ∀ p v, HOwn H' p v → HOwn H p v ∨ (∃ o, R v = some (.own, o)) ∨ H v = none

theorem Guar.refl (H : Heap) (R : Res) : Guar H H R := fun _ _ h => .inl h
theorem Guar.jn {H H' R1 R2} (h : Guar H H' R1) : Guar H H' (jn R1 R2) := by
  intro p v hp; rcases h p v hp with h | ⟨o, h⟩ | h
  · exact .inl h
  · exact .inr (.inl ⟨o, jn_l h⟩)
  · exact .inr (.inr h)

theorem Low.guar {R Rin S H H'} (h : Low R Rin S) (hg : Guar H H' Rin) : Guar H H' R := by
  intro p v hp
  rcases hg p v hp with h1 | ⟨o, h1⟩ | h1
  · exact .inl h1
  · by_cases hs : S v
    · obtain ⟨q, q', o', _, _, h3, h4⟩ := h.2 v hs; simp_all
    · rw [h.1 v hs] at h1; exact .inr (.inl ⟨o, h1⟩)
  · exact .inr (.inr h1)

theorem Low.hok {N H R Rin S Rf} (h : Low R Rin S) (hc : Compat R Rf) (hH : HOK N H (jn R Rf)) :
    HOK N H (jn Rin Rf) := by
  have key : ∀ a, S a → ∃ q q' o, jn R Rf a = some (q, o) ∧ jn Rin Rf a = some (q', o) ∧ q' ≠ .own := by
    intro a hs; obtain ⟨q, q', o, h1, h2, h3, h4⟩ := h.2 a hs
    exact ⟨q, q', o, jn_l h1, jn_l h4, by rcases h3 with rfl | rfl <;> simp⟩
  have out : ∀ a, ¬ S a → jn Rin Rf a = jn R Rf a := by
    intro a hs; simp only [jn, h.1 a hs]
  refine ⟨hH.dom, ?_, hH.once, ?_, hH.own_u, hH.own_in, ?_, hH.fut_u, hH.fut_in⟩
  · intro a q o ha
    by_cases hs : S a
    · obtain ⟨q1, q', o', h1, h2, _⟩ := key a hs
      rw [h2] at ha; simp at ha; exact ha.2 ▸ hH.res a _ _ h1
    · rw [out a hs] at ha; exact hH.res a q o ha
  · intro p v o hp hv
    by_cases hs : S v
    · obtain ⟨q1, q', o', h1, h2, h3⟩ := key v hs
      rw [h2] at hv; simp at hv; exact h3 hv.1
    · rw [out v hs] at hv; exact hH.own_ne p v o hp hv
  · intro a c f r v h1 h2 h3 h4 h5
    obtain ⟨h6, h7⟩ := hH.fres a c f r v h1 h2 h3 h4 h5
    refine ⟨?_, h7⟩
    by_cases hs : S v
    · obtain ⟨q1, q', o', h8, _⟩ := key v hs; rw [h8] at h6; simp at h6
    · rw [out v hs]; exact h6

/-- a step inside a lent part, seen from outside -/
theorem Low.step {N H R Rin S Rf N' H' Rin'} (h : Low R Rin S) (hc : Compat R Rf)
    (hH : HOK N H (jn R Rf)) (hp : Pers Rin Rin') (hc' : Compat Rin' Rf)
    (hH' : HOK N' H' (jn Rin' Rf)) (hg : Guar H H' Rin) :
    Low (rest S R Rin') Rin' S ∧ Compat (rest S R Rin') Rf ∧ HOK N' H' (jn (rest S R Rin') Rf) ∧
      Pers R (rest S R Rin') ∧ Guar H H' R := by
  have hS : ∀ a, S a → ∃ q q' o, R a = some (q, o) ∧ q ≠ .shr ∧ (q' = .mut ∨ q' = .shr) ∧
      Rin' a = some (q', o) := by
    intro a hs; obtain ⟨q, q', o, h1, h2, h3, h4⟩ := h.2 a hs
    exact ⟨q, q', o, h1, h2, h3, hp a q' o h4 h3⟩
  have gu := h.guar hg
  refine ⟨⟨fun a hs => (rest_out hs).symm, fun a hs => ?_⟩, ?_, ?_, ?_, gu⟩
  · rw [rest_in hs]; exact hS a hs
  · intro a; by_cases hs : S a
    · rw [rest_in hs]; exact hc a
    · rw [rest_out hs]; exact hc' a
  · have out : ∀ a, ¬ S a → jn (rest S R Rin') Rf a = jn Rin' Rf a := by
      intro a hs; simp only [jn, rest_out hs]
    have key : ∀ a, S a → ∃ q q' o, R a = some (q, o) ∧ jn (rest S R Rin') Rf a = some (q, o) ∧
        jn Rin' Rf a = some (q', o) := by
      intro a hs; obtain ⟨q, q', o, h1, h2, h3, h4⟩ := hS a hs
      exact ⟨q, q', o, h1, jn_l (by rw [rest_in hs, h1]), jn_l h4⟩
    refine ⟨hH'.dom, ?_, hH'.once, ?_, hH'.own_u, hH'.own_in, ?_, hH'.fut_u, hH'.fut_in⟩
    · intro a q o ha
      by_cases hs : S a
      · obtain ⟨q1, q', o', _, h1, h2⟩ := key a hs
        rw [h1] at ha; simp at ha; exact ha.2 ▸ hH'.res a _ _ h2
      · rw [out a hs] at ha; exact hH'.res a q o ha
    · intro p v o hpv hv
      by_cases hs : S v
      · obtain ⟨q1, q2, o', h1, h2, h3, h4⟩ := h.2 v hs
        have hR := (jn_l (R2 := Rf) h1)
        rcases hg p v hpv with h5 | ⟨o2, h5⟩ | h5
        · have : jn (rest S R Rin') Rf v = jn R Rf v := by simp only [jn, rest_in hs]
          rw [this] at hv; exact hH.own_ne p v o h5 hv
        · rw [h4] at h5; simp at h5; rcases h3 with rfl | rfl <;> simp at h5
        · obtain ⟨c, h6, _⟩ := hH.res v _ _ hR; simp_all
      · rw [out v hs] at hv; exact hH'.own_ne p v o hpv hv
    · intro a c f r v h1 h2 h3 h4 h5
      obtain ⟨h6, h7⟩ := hH'.fres a c f r v h1 h2 h3 h4 h5
      refine ⟨?_, h7⟩
      by_cases hs : S v
      · obtain ⟨q1, q', o', _, _, h8⟩ := key v hs; rw [h8] at h6; simp at h6
      · rw [out v hs]; exact h6
  · intro a q o ha hq; by_cases hs : S a
    · rw [rest_in hs]; exact ha
    · rw [rest_out hs]; exact hp a q o (by rw [h.1 a hs]; exact ha) hq

theorem Low.refl (R : Res) : Low R R (fun _ => False) := ⟨fun _ _ => rfl, fun _ h => h.elim⟩

/-! ### The three ways the heap changes -/

theorem up_same {α β : Type} [DecidableEq α] (f : α → β) (x : α) (b : β) : up f x b x = b := by
  simp [up]
theorem up_ne {α β : Type} [DecidableEq α] (f : α → β) {x y : α} (b : β) (h : y ≠ x) :
    up f x b y = f y := by simp [up, h]

/-- the object `o` owns `v` in slot `y` -/
def CapOwn (o : Obj) (y : Var) (v : Addr) : Prop :=
  ∃ k caps C body, o = .clo k caps C body ∧ y ∈ caps ∧ C y = .own v

theorem HOK.lt {N H R} (h : HOK N H R) {a} (ha : H a ≠ none) : a < N := by
  by_cases h1 : a < N
  · exact h1
  · exact absurd (h.dom a (Nat.not_lt.1 h1)) ha

theorem HOwn.alloc {N H R o p v} (h : HOK N H R) (ho : ∀ f, o = .fut f → ∃ r, H f = some r ∧ r.res = none)
    (hp : HOwn (up H N (some (.mk0 o))) p v) : HOwn H p v ∨ (p.1 = N ∧ CapOwn o p.2 v) := by
  obtain ⟨c, h1, h2, h3⟩ := hp
  by_cases hN : p.1 = N
  · right; refine ⟨hN, ?_⟩
    rw [hN, up_same] at h1; simp at h1; subst h1
    rcases h3 with h3 | ⟨f, r, h3, h4, h5, _⟩
    · exact h3
    · obtain ⟨r', h6, h7⟩ := ho f h3
      have : f ≠ N := by intro hf; subst hf; rw [h.dom f (Nat.le_refl _)] at h6; simp at h6
      rw [up_ne _ _ this, h6] at h4; simp at h4; subst h4; simp_all
  · left; rw [up_ne _ _ hN] at h1
    refine ⟨c, h1, h2, ?_⟩
    rcases h3 with h3 | ⟨f, r, h3, h4, h5⟩
    · exact .inl h3
    · refine .inr ⟨f, r, h3, ?_, h5⟩
      have : f ≠ N := by
        intro hf; subst hf; exact h.fut_in _ _ _ h1 h3 (h.dom f (Nat.le_refl _))
      rwa [up_ne _ _ this] at h4

theorem HOK.alloc {N H R R' o} (h : HOK N H R)
    (ho : ∀ f, o = .fut f → (∃ r, H f = some r ∧ r.res = none) ∧
      ∀ a c, H a = some c → c.live = true → c.obj ≠ .fut f)
    (hN : R' N = some (.own, o))
    (hR : ∀ a, a ≠ N → R' a = R a ∨
      ∃ ob, R a = some (.own, ob) ∧ R' a = some (.kept, ob))
    (hcap : ∀ y v, CapOwn o y v → (∃ ob, R v = some (.own, ob)) ∧ ∀ ob, R' v ≠ some (.own, ob))
    (hu : ∀ y y' v, CapOwn o y v → CapOwn o y' v → y = y') :
    HOK (N+1) (up H N (some (.mk0 o))) R' ∧
      ∀ p v, HOwn (up H N (some (.mk0 o))) p v → HOwn H p v ∨ (p.1 = N ∧ CapOwn o p.2 v) := by
  have hold : ∀ p v, HOwn (up H N (some (.mk0 o))) p v → HOwn H p v ∨ (p.1 = N ∧ CapOwn o p.2 v) :=
    fun p v hp => HOwn.alloc h (fun f hf => (ho f hf).1) hp
  have hNn : H N = none := h.dom N (Nat.le_refl _)
  have keep : ∀ a c, H a = some c → up H N (some (.mk0 o)) a = some c := by
    intro a c ha; rw [up_ne]; exact ha; intro e; subst e; simp_all
  refine ⟨⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩, hold⟩
  · intro a ha; rw [up_ne _ _ (Nat.ne_of_gt ha)]; exact h.dom a (Nat.le_of_lt ha)
  · intro a q ob ha
    by_cases e : a = N
    · subst e; rw [hN] at ha; simp at ha; exact ⟨_, up_same _ _ _, ha.2, rfl⟩
    · rcases hR a e with h1 | ⟨ob', h1, h2⟩
      · rw [h1] at ha; obtain ⟨c, h3, h4⟩ := h.res a q ob ha; exact ⟨c, keep a c h3, h4⟩
      · rw [h2] at ha; simp at ha; obtain ⟨c, h3, h4⟩ := h.res a _ _ h1
        exact ⟨c, keep a c h3, ha.2 ▸ h4⟩
  · intro a c ha hk
    by_cases e : a = N
    · subst e; rw [up_same] at ha; simp at ha; subst ha; simp [Cell.mk0]
    · rw [up_ne _ _ e] at ha; exact h.once a c ha hk
  · intro p v ob hp hv
    rcases hold p v hp with h1 | ⟨_, h1⟩
    · have e : v ≠ N := by intro e; subst e; exact h.own_in p v h1 hNn
      rcases hR v e with h2 | ⟨ob', h2, h3⟩
      · rw [h2] at hv; exact h.own_ne p v ob h1 hv
      · rw [h3] at hv; simp at hv
    · exact (hcap _ v h1).2 ob hv
  · intro p p' v hp hp'
    rcases hold p v hp with h1 | ⟨e1, h1⟩ <;> rcases hold p' v hp' with h2 | ⟨e2, h2⟩
    · exact h.own_u p p' v h1 h2
    · obtain ⟨ob, h3⟩ := (hcap _ v h2).1; exact absurd h3 (h.own_ne p v ob h1)
    · obtain ⟨ob, h3⟩ := (hcap _ v h1).1; exact absurd h3 (h.own_ne p' v ob h2)
    · exact Prod.ext (e1.trans e2.symm) (hu _ _ v h1 h2)
  · intro p v hp hv
    have : H v ≠ none := by
      rcases hold p v hp with h1 | ⟨_, h1⟩
      · exact h.own_in p v h1
      · obtain ⟨ob, h3⟩ := (hcap _ v h1).1
        obtain ⟨c, h4, _⟩ := h.res v _ _ h3; simp [h4]
    cases hc : H v with
    | none => exact this hc
    | some c => rw [keep v c hc] at hv; simp at hv
  · intro a c f r v h1 h2 h3 h4 h5
    have hp : HOwn (up H N (some (.mk0 o))) (a, 0) v := ⟨c, h1, h2, .inr ⟨f, r, h3, h4, h5, rfl⟩⟩
    rcases hold _ v hp with h6 | ⟨e, h6⟩
    · have e : a ≠ N := by
        intro e; subst e; obtain ⟨c', h7, _⟩ := h6; simp_all
      rw [up_ne _ _ e] at h1
      have e' : f ≠ N := by intro e'; subst e'; exact h.fut_in a c _ h1 h3 hNn
      rw [up_ne _ _ e'] at h4
      obtain ⟨h7, cv, h8, h9⟩ := h.fres a c f r v h1 h2 h3 h4 h5
      refine ⟨?_, cv, keep _ _ h8, h9⟩
      rcases hR v (by intro e; subst e; simp_all) with h10 | ⟨_, h10, _⟩
      · rw [h10]; exact h7
      · rw [h7] at h10; simp at h10
    · simp at e; subst e; rw [up_same] at h1; simp at h1; subst h1
      obtain ⟨k, caps, C, body, h7, _⟩ := h6; simp [Cell.mk0] at h3; rw [h3] at h7; simp at h7
  · intro a a' c c' f h1 h1' h2 h2' h3 h3'
    by_cases e : a = N <;> by_cases e' : a' = N
    · exact e.trans e'.symm
    · subst e; rw [up_same] at h1; simp at h1; subst h1; rw [up_ne _ _ e'] at h1'
      exact absurd h3' ((ho f h3).2 a' c' h1' h2')
    · subst e'; rw [up_same] at h1'; simp at h1'; subst h1'; rw [up_ne _ _ e] at h1
      exact absurd h3 ((ho f h3').2 a c h1 h2)
    · rw [up_ne _ _ e] at h1; rw [up_ne _ _ e'] at h1'
      exact h.fut_u a a' c c' f h1 h1' h2 h2' h3 h3'
  · intro a c f h1 h3 hf
    have : H f ≠ none := by
      by_cases e : a = N
      · subst e; rw [up_same] at h1; simp at h1; subst h1
        obtain ⟨⟨r, h4, _⟩, _⟩ := ho f h3; simp [h4]
      · rw [up_ne _ _ e] at h1; exact h.fut_in a c f h1 h3
    cases hc : H f with
    | none => exact this hc
    | some c => rw [keep f c hc] at hf; simp at hf

theorem HOwn.dead {H : Heap} {a c n p v} (ha : H a = some c)
    (hp : HOwn (up H a (some { c with live := false, runs := n })) p v) : HOwn H p v ∧ p.1 ≠ a := by
  obtain ⟨c', h1, h2, h3⟩ := hp
  have e : p.1 ≠ a := by intro e; rw [e, up_same] at h1; simp at h1; subst h1; simp at h2
  refine ⟨⟨c', by rwa [up_ne _ _ e] at h1, h2, ?_⟩, e⟩
  rcases h3 with h3 | ⟨f, r, h3, h4, h5⟩
  · exact .inl h3
  · by_cases ef : f = a
    · subst ef; rw [up_same] at h4; simp at h4; subst h4; exact .inr ⟨f, c, h3, ha, h5⟩
    · rw [up_ne _ _ ef] at h4; exact .inr ⟨f, r, h3, h4, h5⟩

/-- `a` ends; what it owned may pass to whoever ended it -/
theorem HOK.dead {N H R R' a c n} (h : HOK N H R) (ha : H a = some c) (hRa : R a ≠ none)
    (hn : c.obj.kindIs .once → n ≤ 1) (h' : R' a = none)
    (hR : ∀ b, b ≠ a → R' b = R b ∨ ((∃ y, HOwn H (a, y) b) ∧
      ∃ q o cb, R' b = some (q, o) ∧ H b = some cb ∧ cb.obj = o ∧ cb.live = true)) :
    HOK N (up H a (some { c with live := false, runs := n })) R' := by
  have other : ∀ b cb, b ≠ a → H b = some cb →
      up H a (some { c with live := false, runs := n }) b = some cb := by
    intro b cb e hb; rw [up_ne _ _ e]; exact hb
  have nn : ∀ b, H b ≠ none → up H a (some { c with live := false, runs := n }) b ≠ none := by
    intro b hb; by_cases e : b = a
    · subst e; simp [up_same]
    · rw [up_ne _ _ e]; exact hb
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro b hb; rw [up_ne]; exact h.dom b hb
    intro e; subst e; rw [h.dom _ hb] at ha; simp at ha
  · intro b q o hb
    have e : b ≠ a := by intro e; subst e; simp_all
    rcases hR b e with h1 | ⟨_, q', o', cb, h1, h2, h3⟩
    · rw [h1] at hb; obtain ⟨cb, h2, h3⟩ := h.res b q o hb; exact ⟨cb, other b cb e h2, h3⟩
    · rw [h1] at hb; simp at hb; exact ⟨cb, other b cb e h2, hb.2 ▸ h3⟩
  · intro b cb hb hk
    by_cases e : b = a
    · subst e; rw [up_same] at hb; simp at hb; subst hb; exact ⟨hn hk, by simp⟩
    · rw [up_ne _ _ e] at hb; exact h.once b cb hb hk
  · intro p v o hp hv
    obtain ⟨h1, h2⟩ := HOwn.dead ha hp
    have e : v ≠ a := by intro e; subst e; simp_all
    rcases hR v e with h3 | ⟨⟨y, h3⟩, _⟩
    · rw [h3] at hv; exact h.own_ne p v o h1 hv
    · have := h.own_u _ _ _ h1 h3; subst this; exact h2 rfl
  · intro p p' v hp hp'; exact h.own_u p p' v (HOwn.dead ha hp).1 (HOwn.dead ha hp').1
  · intro p v hp; exact nn v (h.own_in p v (HOwn.dead ha hp).1)
  · intro b cb f r v h1 h2 h3 h4 h5
    have hp : HOwn (up H a (some { c with live := false, runs := n })) (b, 0) v :=
      ⟨cb, h1, h2, .inr ⟨f, r, h3, h4, h5, rfl⟩⟩
    obtain ⟨⟨cb', h6, h7, h8⟩, h9⟩ := HOwn.dead ha hp
    simp at h6 h9
    rw [up_ne _ _ h9, h6] at h1; simp at h1; subst h1
    have hp' : HOwn H (b, 0) v := ⟨cb', h6, h7, h8⟩
    rcases h8 with ⟨k, caps, C, body, h10, _⟩ | ⟨f', r', h10, h11, h12, _⟩
    · rw [h3] at h10; simp at h10
    · obtain ⟨h13, cv, h14, h15⟩ := h.fres b cb' f' r' v h6 h7 h10 h11 h12
      have e : v ≠ a := by intro e; subst e; exact hRa h13
      refine ⟨?_, cv, other v cv e h14, h15⟩
      rcases hR v e with h16 | ⟨⟨y, h16⟩, _⟩
      · rw [h16]; exact h13
      · have := h.own_u _ _ _ hp' h16; simp at this; exact absurd this.1 h9
  · intro b b' cb cb' f h1 h1' h2 h2' h3 h3'
    have e : b ≠ a := by intro e; subst e; rw [up_same] at h1; simp at h1; subst h1; simp at h2
    have e' : b' ≠ a := by intro e; subst e; rw [up_same] at h1'; simp at h1'; subst h1'; simp at h2'
    rw [up_ne _ _ e] at h1; rw [up_ne _ _ e'] at h1'
    exact h.fut_u b b' cb cb' f h1 h1' h2 h2' h3 h3'
  · intro b cb f h1 h3
    by_cases e : b = a
    · subst e; rw [up_same] at h1; simp at h1; subst h1; exact nn f (h.fut_in b c f ha h3)
    · rw [up_ne _ _ e] at h1; exact nn f (h.fut_in b cb f h1 h3)

theorem HOwn.run {H : Heap} {a c n p v} (ha : H a = some c)
    (hp : HOwn (up H a (some { c with runs := n })) p v) : HOwn H p v := by
  obtain ⟨c', h1, h2, h3⟩ := hp
  have h3' : (∃ k caps C body, c'.obj = .clo k caps C body ∧ p.2 ∈ caps ∧ C p.2 = .own v) ∨
     (∃ f r, c'.obj = .fut f ∧ H f = some r ∧ r.res = some v ∧ p.2 = 0) := by
    rcases h3 with h3 | ⟨f, r, h3, h4, h5⟩
    · exact .inl h3
    · by_cases ef : f = a
      · subst ef; rw [up_same] at h4; simp at h4; subst h4; exact .inr ⟨f, c, h3, ha, h5⟩
      · rw [up_ne _ _ ef] at h4; exact .inr ⟨f, r, h3, h4, h5⟩
  by_cases e : p.1 = a
  · rw [e, up_same] at h1; simp at h1; subst h1; exact ⟨c, e ▸ ha, h2, h3'⟩
  · rw [up_ne _ _ e] at h1; exact ⟨c', h1, h2, h3'⟩

theorem HOK.run {N H R a c n} (h : HOK N H R) (ha : H a = some c) (hk : ¬ c.obj.kindIs .once) :
    HOK N (up H a (some { c with runs := n })) R := by
  have cell : ∀ b cb, up H a (some { c with runs := n }) b = some cb →
      ∃ cb', H b = some cb' ∧ cb'.obj = cb.obj ∧ cb'.live = cb.live ∧ cb'.res = cb.res ∧
        (b ≠ a → cb' = cb) := by
    intro b cb hb; by_cases e : b = a
    · subst e; rw [up_same] at hb; simp at hb; subst hb; exact ⟨c, ha, rfl, rfl, rfl, by simp⟩
    · rw [up_ne _ _ e] at hb; exact ⟨cb, hb, rfl, rfl, rfl, fun _ => rfl⟩
  have cell' : ∀ b cb, H b = some cb → ∃ cb', up H a (some { c with runs := n }) b = some cb' ∧
      cb'.obj = cb.obj ∧ cb'.live = cb.live := by
    intro b cb hb; by_cases e : b = a
    · subst e; rw [ha] at hb; simp at hb; subst hb; exact ⟨_, up_same _ _ _, rfl, rfl⟩
    · exact ⟨cb, by rw [up_ne _ _ e]; exact hb, rfl, rfl⟩
  have nn : ∀ b, H b ≠ none → up H a (some { c with runs := n }) b ≠ none := by
    intro b hb; cases hc : H b with
    | none => exact absurd hc hb
    | some cb => obtain ⟨cb', h1, _⟩ := cell' b cb hc; simp [h1]
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro b hb; rw [up_ne]; exact h.dom b hb
    intro e; subst e; rw [h.dom _ hb] at ha; simp at ha
  · intro b q o hb; obtain ⟨cb, h1, h2, h3⟩ := h.res b q o hb
    obtain ⟨cb', h4, h5, h6⟩ := cell' b cb h1; exact ⟨cb', h4, h5.trans h2, h6.trans h3⟩
  · intro b cb hb hk'
    obtain ⟨cb', h1, h2, h3, _, h5⟩ := cell b cb hb
    have e : b ≠ a := by intro e; subst e; rw [ha] at h1; simp at h1; subst h1; rw [← h2] at hk'; exact hk hk'
    have := h5 e; subst this; exact h.once b cb' h1 hk'
  · intro p v o hp; exact h.own_ne p v o (HOwn.run ha hp)
  · intro p p' v hp hp'; exact h.own_u p p' v (HOwn.run ha hp) (HOwn.run ha hp')
  · intro p v hp; exact nn v (h.own_in p v (HOwn.run ha hp))
  · intro b cb f r v h1 h2 h3 h4 h5
    obtain ⟨cb', k1, k2, k3, _⟩ := cell b cb h1
    obtain ⟨r', l1, l2, l3, l4, _⟩ := cell f r h4
    obtain ⟨h6, cv, h7, h8, h9⟩ := h.fres b cb' f r' v k1 (k3.trans h2) (k2.trans h3) l1 (l4.trans h5)
    obtain ⟨cv', m1, m2, m3⟩ := cell' v cv h7
    exact ⟨h6, cv', m1, m3.trans h8, m2.trans h9⟩
  · intro b b' cb cb' f h1 h1' h2 h2' h3 h3'
    obtain ⟨d, k1, k2, k3, _⟩ := cell b cb h1
    obtain ⟨d', l1, l2, l3, _⟩ := cell b' cb' h1'
    exact h.fut_u b b' d d' f k1 l1 (k3.trans h2) (l3.trans h2') (k2.trans h3) (l2.trans h3')
  · intro b cb f h1 h3; obtain ⟨d, k1, k2, _⟩ := cell b cb h1
    exact nn f (h.fut_in b d f k1 (k2.trans h3))

/-- a task leaves its result `v` in the box `f` -/
theorem HOK.done {N H R R' f r v} (h : HOK N H R) (hf : H f = some r)
    (hv : R v = some (.own, .dat)) (h' : R' v = none) (hR : ∀ b, b ≠ v → R' b = R b) :
    HOK N (up H f (some { r with res := some v })) R' ∧
      ∀ p w, HOwn (up H f (some { r with res := some v })) p w → HOwn H p w ∨ w = v := by
  have cell : ∀ b cb, up H f (some { r with res := some v }) b = some cb →
      ∃ cb', H b = some cb' ∧ cb'.obj = cb.obj ∧ cb'.live = cb.live ∧ cb'.runs = cb.runs ∧
        (cb'.res = cb.res ∨ b = f ∧ cb.res = some v) := by
    intro b cb hb; by_cases e : b = f
    · subst e; rw [up_same] at hb; simp at hb; subst hb
      exact ⟨r, hf, rfl, rfl, rfl, .inr ⟨rfl, rfl⟩⟩
    · rw [up_ne _ _ e] at hb; exact ⟨cb, hb, rfl, rfl, rfl, .inl rfl⟩
  have cell' : ∀ b cb, H b = some cb → ∃ cb', up H f (some { r with res := some v }) b = some cb' ∧
      cb'.obj = cb.obj ∧ cb'.live = cb.live := by
    intro b cb hb; by_cases e : b = f
    · subst e; rw [hf] at hb; simp at hb; subst hb; exact ⟨_, up_same _ _ _, rfl, rfl⟩
    · exact ⟨cb, by rw [up_ne _ _ e]; exact hb, rfl, rfl⟩
  have nn : ∀ b, H b ≠ none → up H f (some { r with res := some v }) b ≠ none := by
    intro b hb; cases hc : H b with
    | none => exact absurd hc hb
    | some cb => obtain ⟨cb', h1, _⟩ := cell' b cb hc; simp [h1]
  have hold : ∀ p w, HOwn (up H f (some { r with res := some v })) p w → HOwn H p w ∨
      (w = v ∧ p.2 = 0 ∧ ∃ c, H p.1 = some c ∧ c.live = true ∧ c.obj = .fut f) := by
    intro p w hp; obtain ⟨c, h1, h2, h3⟩ := hp
    obtain ⟨c', k1, k2, k3, _⟩ := cell _ c h1
    rcases h3 with h3 | ⟨g, r', h3, h4, h5, h6⟩
    · rw [← k2] at h3; exact .inl ⟨c', k1, k3.trans h2, .inl h3⟩
    · obtain ⟨r'', l1, _, _, _, l2⟩ := cell g r' h4
      rcases l2 with l2 | ⟨l2, l3⟩
      · exact .inl ⟨c', k1, k3.trans h2, .inr ⟨g, r'', k2.trans h3, l1, l2.trans h5, h6⟩⟩
      · subst l2; rw [l3] at h5; simp at h5
        exact .inr ⟨h5.symm, h6, c', k1, k3.trans h2, k2.trans h3⟩
  obtain ⟨cv, hv1, hv2, hv3⟩ := h.res v _ _ hv
  refine ⟨⟨?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩, fun p w hp => (hold p w hp).imp id (·.1)⟩
  · intro b hb; rw [up_ne]; exact h.dom b hb
    intro e; subst e; rw [h.dom _ hb] at hf; simp at hf
  · intro b q o hb
    have e : b ≠ v := by intro e; subst e; simp_all
    rw [hR b e] at hb
    obtain ⟨cb, h1, h2, h3⟩ := h.res b q o hb
    obtain ⟨cb', h4, h5, h6⟩ := cell' b cb h1; exact ⟨cb', h4, h5.trans h2, h6.trans h3⟩
  · intro b cb hb hk'
    obtain ⟨cb', h1, h2, h3, h4, h5⟩ := cell b cb hb
    rw [← h2] at hk'; rw [← h3, ← h4]; exact h.once b cb' h1 hk'
  · intro p w o hp hw
    have e : w ≠ v := by intro e; subst e; simp_all
    rw [hR w e] at hw
    rcases hold p w hp with h1 | ⟨h1, _⟩
    · exact h.own_ne p w o h1 hw
    · exact e h1
  · intro p p' w hp hp'
    rcases hold p w hp with h1 | ⟨h1, h2, c, h3, h4, h5⟩ <;>
      rcases hold p' w hp' with h1' | ⟨h1', h2', c', h3', h4', h5'⟩
    · exact h.own_u p p' w h1 h1'
    · subst h1'; exact absurd hv (h.own_ne _ _ _ h1)
    · subst h1; exact absurd hv (h.own_ne _ _ _ h1')
    · exact Prod.ext (h.fut_u _ _ c c' f h3 h3' h4 h4' h5 h5') (h2.trans h2'.symm)
  · intro p w hp
    rcases hold p w hp with h1 | ⟨h1, _⟩
    · exact nn w (h.own_in p w h1)
    · subst h1; exact nn w (by simp [hv1])
  · intro b cb g r' w h1 h2 h3 h4 h5
    obtain ⟨cb', k1, k2, k3, _⟩ := cell b cb h1
    obtain ⟨r'', l1, l2, l3, _, l4⟩ := cell g r' h4
    have : w = v ∨ (R w = none ∧ ∃ cv, H w = some cv ∧ cv.live = true ∧ cv.obj = .dat) := by
      rcases l4 with l4 | ⟨_, l4⟩
      · exact .inr (h.fres b cb' g r'' w k1 (k3.trans h2) (k2.trans h3) l1 (l4.trans h5))
      · rw [l4] at h5; simp at h5; exact .inl h5.symm
    rcases this with e | ⟨h6, cw, h7, h8, h9⟩
    · subst e; obtain ⟨cv', m1, m2, m3⟩ := cell' w cv hv1
      exact ⟨h', cv', m1, m3.trans hv3, m2.trans hv2⟩
    · obtain ⟨cv', m1, m2, m3⟩ := cell' w cw h7
      refine ⟨?_, cv', m1, m3.trans h8, m2.trans h9⟩
      by_cases e : w = v
      · subst e; exact h'
      · rw [hR w e]; exact h6
  · intro b b' cb cb' g h1 h1' h2 h2' h3 h3'
    obtain ⟨d, k1, k2, k3, _⟩ := cell b cb h1
    obtain ⟨d', l1, l2, l3, _⟩ := cell b' cb' h1'
    exact h.fut_u b b' d d' g k1 l1 (k3.trans h2) (l3.trans h2') (k2.trans h3) (l2.trans h3')
  · intro b cb g h1 h3; obtain ⟨d, k1, k2, _⟩ := cell b cb h1
    exact nn g (h.fut_in b d g k1 (k2.trans h3))

/-! ### A running program is well typed for a resource and a promise about its result -/

def Held {I : Type} (E : I → Bind) (R : Res) : Prop :=
  (∀ i a, E i = .own a → ∃ o, R a = some (.own, o)) ∧ ∀ i j a, E i = .own a → E j = .own a → i = j

/-- things queued to be dropped, and what they reach -/
inductive DL (Δ : List FnDef) (R : Res) : List Addr → (Addr → Prop) → Prop
  | nil : DL Δ R [] (fun _ => False)
  | cons {ty a F as G} : VOK Δ R ty .own .own (.own a) F → DL Δ R as G →
      (∀ b, F b → G b → ∃ o, R b = some (.shr, o)) → DL Δ R (a :: as) (fun b => F b ∨ G b)

def withDrops (E : Env) (as : List Addr) : Var ⊕ Nat → Bind
  | .inl x => E x
  | .inr i => match as[i]? with | some a => .own a | none => .gone

inductive WT (Δ : List FnDef) : Res → Tree → (Bind → Env → Res → Prop) → Prop
  | ev {R E e Γ t Γ' ρ P} : SOK Δ ρ Γ E R → chk strict Δ e Γ = some (t, Γ') →
      (∀ v E' R', Pers R R' → Post Δ ρ Γ' t v E' R' → P v E' R') → WT Δ R (.ev E e) P
  | ret {R v E P} : Held (ext E v) R → P v E R → WT Δ R (.ret v E) P
  | bnd {R T x e Q P} : WT Δ R T Q →
      (∀ v E' R', Pers R R' → Q v E' R' → WT Δ R' (.ev (up E' x v) e) P) → WT Δ R (.bnd T x e) P
  | fin {R Rin S T x b l d Q P} : Low R Rin S → WT Δ Rin T Q →
      S l → R l = some (.own, .tok) →
      (∀ a, b = .own a → S a ∧ ∃ o, R a = some (.own, o)) →
      (∀ v E' R', Pers Rin R' → Q v E' R' →
        v = .gone ∨ ∃ ty p q F, VOK Δ R' ty p q v F ∧ ¬ F l) →
      (∀ v E' R', Pers Rin R' → Q v E' R' →
        WT Δ (up (rest S R R') l none) (.aft v (.ev (up E' x b) d)) P) →
      WT Δ R (.fin T x b l d) P
  | aft {R R1 R2 v T Q P} : R = jn R1 R2 → Compat R1 R2 →
      (∀ a, v = .own a → ∃ o, R2 a = some (.own, o)) → WT Δ R1 T Q →
      (∀ u E' R1', Pers R1 R1' → Compat R1' R2 → Q u E' R1' → WT Δ (jn R1' R2) (.ret v E') P) →
      WT Δ R (.aft v T) P
  | drp {R R1 R2 as D v E P} : R = jn R1 R2 → Compat R1 R2 → DL Δ R1 as D → Held (ext E v) R2 →
      (∀ R1', Pers R1 R1' → Compat R1' R2 → P v E (jn R1' R2)) → WT Δ R (.drp as v E) P
  | frm {R Rl S R1 R2 o T E as Q P} : Low R Rl S → Rl = jn R1 R2 → Compat R1 R2 → WT Δ R1 T Q →
      Held (withDrops E as) R →
      (∀ i a, withDrops E as i = .own a → S a ∨ ∃ ob, R2 a = some (.own, ob)) →
      (∀ c, o = some c → ∃ q ob, R2 c = some (q, ob) ∧ (q ≠ .shr ∨ ¬ ob.kindIs .mut)) →
      (∀ v E' R1', Pers R1 R1' → Compat R1' R2 → Q v E' R1' →
        WT Δ (rest S R (jn R1' R2)) (.drp as v E) P) →
      WT Δ R (.frm o T E as) P
  | par {R R1 R2 c T U Q P} : R = jn R1 R2 → Compat R1 R2 →
      WT Δ R1 T (fun v _ R' => ∃ a, v = .own a ∧ R' a = some (.own, .dat)) → WT Δ R2 U Q →
      (∀ v E' R1' R2', Pers R1 R1' → Pers R2 R2' → Compat R1' R2' → Q v E' R2' →
        WT Δ (jn R1' R2') (.ret v E') P) →
      WT Δ R (.par c T U) P
  | over {R P} : WT Δ R .over P

theorem EOKF.held {I : Type} {ρ Γ E R F} (h : EOKF (I := I) Δ ρ Γ E R F) : Held E R :=
  ⟨h.own1, h.own2⟩
theorem Post.held {ρ Γ t v E R} (h : Post Δ ρ Γ t v E R) : Held (ext E v) R := by
  obtain ⟨⟨F, h⟩, _⟩ := h; exact h.held

theorem DL.mem {R as D} (h : DL Δ R as D) : ∀ a, a ∈ as → D a ∧ ∃ o, R a = some (.own, o) := by
  induction h with
  | nil => simp
  | cons h1 h2 h3 ih =>
    intro b hb; rcases List.mem_cons.1 hb with rfl | hb
    · obtain ⟨a', o, h4⟩ := h1.base
      have := h4.addr; simp [Bind.addr] at this; subst this
      exact ⟨.inl h4.mem, o, h4.res⟩
    · exact ⟨.inr (ih b hb).1, (ih b hb).2⟩

theorem DL.inj {R as D} (h : DL Δ R as D) : ∀ (i j : Nat) a, as[i]? = some a → as[j]? = some a → i = j := by
  induction h with
  | nil => simp
  | @cons ty a F as G h1 h2 h3 ih =>
    have hd : a ∉ as := by
      intro hb
      obtain ⟨h5, o, h6⟩ := h2.mem a hb
      obtain ⟨a', o', h4⟩ := h1.base
      have := h4.addr; simp [Bind.addr] at this; subst this
      obtain ⟨o2, h7⟩ := h3 a h4.mem h5; simp_all
    intro i j b hi hj
    cases i <;> cases j <;> simp at hi hj
    · rfl
    · subst hi; exact absurd (List.mem_of_getElem? hj) hd
    · subst hj; exact absurd (List.mem_of_getElem? hi) hd
    · rw [ih _ _ b hi hj]

theorem DL.congr {R R' as D} (h : DL Δ R as D) (hR : ∀ a, D a → R' a = R a) : DL Δ R' as D := by
  induction h with
  | nil => exact .nil
  | cons h1 h2 h3 ih =>
    refine .cons (h1.congr fun a ha => hR a (.inl ha)) (ih fun a ha => hR a (.inr ha)) ?_
    intro b hb hc; rw [hR b (.inl hb)]; exact h3 b hb hc

theorem DL.append {R as bs D G} (h : DL Δ R as D) (hb : DL Δ R bs G)
    (hd : ∀ a, D a → G a → ∃ o, R a = some (.shr, o)) :
    ∃ D', DL Δ R (as ++ bs) D' ∧ ∀ a, D' a → D a ∨ G a := by
  induction h with
  | nil => exact ⟨G, hb, fun a h => .inr h⟩
  | cons h1 h2 h3 ih =>
    obtain ⟨D', h4, h5⟩ := ih fun a ha hg => hd a (.inr ha) hg
    refine ⟨_, .cons h1 h4 ?_, ?_⟩
    · intro b hf hD; rcases h5 b hD with h | h
      · exact h3 b hf h
      · exact hd b (.inl hf) h
    · intro a ha; rcases ha with ha | ha
      · exact .inl (.inl ha)
      · rcases h5 a ha with h | h
        · exact .inl (.inr h)
        · exact .inr h

/-! ### Changing one value -/

/-- the same value, with only its own place marked differently -/
theorem VOK.retop {R R' : Res} {ty p q q' b F} (h : VOK Δ R ty p q b F)
    (hq : ∀ pp, sub q' pp = sub q pp)
    (h1 : ∀ a o, b.addr = some a → R a = some (q, o) → R' a = some (q', o))
    (h2 : ∀ a, F a → b.addr ≠ some a → R' a = R a) (hs : q ≠ .shr) (hs' : q' ≠ .shr) :
    VOK Δ R' ty p q' b F := by
  have base : ∀ {a o}, Base R p q b F a o → Base R' p q' b F a o := by
    intro a o h
    refine ⟨h.addr, h.isOwn, fun t ht => ⟨(h.toks t ht).1, ?_⟩, h.mem, h1 a o h.addr h.res⟩
    rw [h2 t (h.toks t ht).1, (h.toks t ht).2]
    intro e; rw [h.addr] at e; simp at e; subst e
    have := (h.toks _ ht).2; rw [h.res] at this; simp at this; exact hs this.1
  cases h with
  | dat h h3 => exact .dat (base h) h3
  | fut h h3 => exact .fut (base h) h3
  | clo ec G h k2 k3 k4 k5 k6 k7 k8 k9 k10 =>
    have ne : ∀ y, y ∈ _ → ∀ a', G y a' → R' a' = R a' := fun y hy a' hg =>
      h2 a' (k4 y hy a' hg).1 (by rw [h.addr]; intro e; simp at e; exact (k4 y hy a' hg).2 e.symm)
    refine .clo ec G (base h) k2 (fun y hy => ?_) k4 (fun y z hy hz hne a ha hb => ?_) k6 k7 k8 k9 k10
    · rw [hq]; exact (k3 y hy).congr (ne y hy)
    · rw [ne y hy a ha]; exact k5 y z hy hz hne a ha hb

/-- the same value, behind a pointer that came through the loans `ls` -/
theorem VOK.rebind {R : Res} {ty p q b F} (h : VOK Δ R ty p q b F) {p' a ls} (hp : p' ≠ .own)
    (ha : b.addr = some a) (hl : ∀ t, t ∈ b.toks → t ∈ ls)
    (ht : ∀ t, t ∈ ls → R t = some (.shr, .tok)) :
    VOK Δ R ty p' q (.bor a ls) (fun c => F c ∨ c ∈ ls) := by
  have base : ∀ {a' o}, Base R p q b F a' o → a' = a ∧ Base R p' q (.bor a ls) (fun c => F c ∨ c ∈ ls) a' o := by
    intro a' o h
    have e : a' = a := by have := h.addr; rw [ha] at this; simp at this; exact this.symm
    exact ⟨e, by simp [Bind.addr, e], by simp [hp], fun t h => ⟨.inr h, ht t h⟩, .inl h.mem, h.res⟩
  cases h with
  | dat h h3 =>
    refine .dat (base h).2 fun a' h4 => ?_
    rcases h4 with h4 | h4
    · exact (h3 a' h4).imp id (hl _)
    · exact .inr h4
  | fut h h3 =>
    refine .fut (base h).2 fun a' h4 => ?_
    rcases h4 with h4 | h4
    · exact (h3 a' h4).imp id (hl _)
    · exact .inr h4
  | clo ec G h k2 k3 k4 k5 k6 k7 k8 k9 k10 =>
    refine .clo ec G (base h).2 ?_ k3 (fun y hy a' hg => ⟨.inl (k4 y hy a' hg).1, (k4 y hy a' hg).2⟩)
      k5 k6 k7 k8 k9 k10
    intro a' h4; rcases h4 with h4 | h4
    · rcases k2 a' h4 with h | h | h
      · exact .inl h
      · exact .inr (.inl (hl _ h))
      · exact .inr (.inr h)
    · exact .inr (.inl h4)

/-- what is only lent is never owned -/
theorem VOK.lent {R ty p q b F} (h : VOK Δ R ty p q b F) (hq : q = .mut ∨ q = .shr) :
    ∀ a, F a → ∃ q o, R a = some (q, o) ∧ (q = .mut ∨ q = .shr) := by
  induction h with
  | dat h h2 =>
    intro a ha; rcases h2 a ha with rfl | h3
    · exact ⟨_, _, h.res, hq⟩
    · exact ⟨_, _, (h.toks _ h3).2, .inr rfl⟩
  | fut h h2 =>
    intro a ha; rcases h2 a ha with rfl | h3
    · exact ⟨_, _, h.res, hq⟩
    · exact ⟨_, _, (h.toks _ h3).2, .inr rfl⟩
  | clo ec G h h2 _ _ _ _ _ _ _ _ ih =>
    intro a ha; rcases h2 a ha with rfl | h3 | ⟨y, hy, hg⟩
    · exact ⟨_, _, h.res, hq⟩
    · exact ⟨_, _, (h.toks _ h3).2, .inr rfl⟩
    · refine ih y hy ?_ a hg
      rcases hq with rfl | rfl <;> cases (ec y).perm <;> simp [sub]

/-- through the heap, a value reaches only what its footprint says -/
theorem VOK.noVia {N H R Rf ty p q b F l} (hH : HOK N H (jn R Rf)) (h : VOK Δ R ty p q b F)
    (hl : ¬ F l) : ¬ Via H l b := by
  induction h with
  | dat h h2 =>
    intro hv; cases hv with
    | tok ht => exact hl (h.toks _ ht).1
    | cap h3 h4 h5 =>
      rw [h.addr] at h3; simp at h3; subst h3
      obtain ⟨c, k1, k2, _⟩ := hH.res _ _ _ (jn_l h.res); simp_all
  | fut h h2 =>
    intro hv; cases hv with
    | tok ht => exact hl (h.toks _ ht).1
    | cap h3 h4 h5 =>
      rw [h.addr] at h3; simp at h3; subst h3
      obtain ⟨c, k1, k2, _⟩ := hH.res _ _ _ (jn_l h.res); simp_all
  | clo ec G h k2 k3 k4 k5 k6 k7 k8 k9 k10 ih =>
    intro hv; cases hv with
    | tok ht => exact hl (h.toks _ ht).1
    | cap h3 h4 h5 h6 h7 =>
      rw [h.addr] at h3; simp at h3; subst h3
      obtain ⟨c, l1, l2, _⟩ := hH.res _ _ _ (jn_l h.res)
      rw [l1] at h4; simp at h4; subst h4; rw [l2] at h5; simp at h5
      obtain ⟨_, rfl, rfl, _⟩ := h5
      exact ih _ h6 (fun hg => hl (k4 _ h6 _ hg).1) h7

/-! ### Safety: a well-typed state is a good state -/

theorem Perm.q_own {p : Perm} : p.q = .own ↔ p = .own := by cases p <;> simp [Perm.q]
theorem Perm.q_shr {p : Perm} : p.q = .shr ↔ p = .shr := by cases p <;> simp [Perm.q]

theorem WT.holds_own {R T P} (h : WT Δ R T P) :
    (∀ p a, T.holds p a → ∃ o, R a = some (.own, o)) ∧
    ∀ p p' a, T.holds p a → T.holds p' a → p = p' := by
  induction h with
  | ev h _ _ =>
    obtain ⟨⟨F, h⟩, _⟩ := h
    refine ⟨?_, ?_⟩
    · rintro p a ⟨x, _, hx⟩; exact h.own1 (some x) a hx
    · rintro p p' a ⟨x, e, hx⟩ ⟨x', e', hx'⟩
      have := h.own2 (some x) (some x') a hx hx'; simp at this; rw [e, e', this]
  | ret h _ =>
    refine ⟨?_, ?_⟩
    · rintro p a (⟨_, hx⟩ | ⟨x, _, hx⟩)
      · exact h.1 none a hx
      · exact h.1 (some x) a hx
    · rintro p p' a (⟨e, hx⟩ | ⟨x, e, hx⟩) (⟨e', hx'⟩ | ⟨x', e', hx'⟩)
      · rw [e, e']
      · have := h.2 none (some x') a hx hx'; simp at this
      · have := h.2 (some x) none a hx hx'; simp at this
      · have := h.2 (some x) (some x') a hx hx'; simp at this; rw [e, e', this]
  | bnd _ _ ih => exact ih
  | @fin R Rin S T x b l d Q P hL _ hl hl' hb _ _ ih =>
    have key : ∀ a, (∃ q, T.holds q a) → ¬ S a := by
      rintro a ⟨q, hq⟩ hs
      obtain ⟨o, ho⟩ := ih.1 q a hq
      obtain ⟨_, q', _, _, _, h3, h4⟩ := hL.2 a hs
      rw [ho] at h4; simp at h4; rcases h3 with rfl | rfl <;> simp at h4
    refine ⟨?_, ?_⟩
    · rintro p a (⟨_, hx⟩ | ⟨q, _, hq⟩)
      · exact (hb a hx).2
      · rw [← hL.1 a (key a ⟨q, hq⟩)]; exact ih.1 q a hq
    · rintro p p' a (⟨e, hx⟩ | ⟨q, e, hq⟩) (⟨e', hx'⟩ | ⟨q', e', hq'⟩)
      · rw [e, e']
      · exact absurd (hb a hx).1 (key a ⟨_, hq'⟩)
      · exact absurd (hb a hx').1 (key a ⟨_, hq⟩)
      · rw [e, e', ih.2 q q' a hq hq']
  | @aft R R1 R2 v T Q P hR hc hv _ _ ih =>
    subst hR
    have key : ∀ a q, T.holds q a → v = Bind.own a → False := fun a q hq hx => by
      obtain ⟨o, ho⟩ := ih.1 q a hq
      obtain ⟨o', ho'⟩ := hv a hx
      rcases hc a with h | h | ⟨_, h, _⟩ <;> simp_all
    refine ⟨?_, ?_⟩
    · rintro p a (⟨_, hx⟩ | ⟨q, _, hq⟩)
      · obtain ⟨o, ho⟩ := hv a hx; exact ⟨o, jn_r hc ho⟩
      · obtain ⟨o, ho⟩ := ih.1 q a hq; exact ⟨o, jn_l ho⟩
    · rintro p p' a (⟨e, hx⟩ | ⟨q, e, hq⟩) (⟨e', hx'⟩ | ⟨q', e', hq'⟩)
      · rw [e, e']
      · exact (key a _ hq' hx).elim
      · exact (key a _ hq hx').elim
      · rw [e, e', ih.2 q q' a hq hq']
  | @drp R R1 R2 as D v E P hR hc hd hE _ =>
    subst hR
    have key : ∀ (i : Nat) a j, as[i]? = some a → ext E v j = Bind.own a → False := fun i a j hi hj => by
      obtain ⟨o, ho⟩ := (hd.mem a (List.mem_of_getElem? (i := i) hi)).2
      obtain ⟨o', ho'⟩ := hE.1 j a hj
      rcases hc a with h | h | ⟨_, h, _⟩ <;> simp_all
    refine ⟨?_, ?_⟩
    · rintro p a (⟨_, hx⟩ | ⟨x, _, hx⟩ | ⟨i, _, hi⟩)
      · obtain ⟨o, ho⟩ := hE.1 none a hx; exact ⟨o, jn_r hc ho⟩
      · obtain ⟨o, ho⟩ := hE.1 (some x) a hx; exact ⟨o, jn_r hc ho⟩
      · obtain ⟨o, ho⟩ := (hd.mem a (List.mem_of_getElem? hi)).2; exact ⟨o, jn_l ho⟩
    · rintro p p' a (⟨e, hx⟩ | ⟨x, e, hx⟩ | ⟨i, e, hi⟩) (⟨e', hx'⟩ | ⟨x', e', hx'⟩ | ⟨i', e', hi'⟩)
      · rw [e, e']
      · have := hE.2 none (some x') a hx hx'; simp at this
      · exact (key i' a none hi' hx).elim
      · have := hE.2 (some x) none a hx hx'; simp at this
      · have := hE.2 (some x) (some x') a hx hx'; simp at this; rw [e, e', this]
      · exact (key i' a (some x) hi' hx).elim
      · exact (key i a none hi hx').elim
      · exact (key i a (some x') hi hx').elim
      · rw [e, e', hd.inj i i' a hi hi']
  | @frm R Rl S R1 R2 o T E as Q P hL hR hc _ hE hE2 _ _ ih _ =>
    subst hR
    have key : ∀ a q i, T.holds q a → withDrops E as i = .own a → False := fun a q i hq hx => by
      obtain ⟨ob, ho⟩ := ih.1 q a hq
      rcases hE2 i a hx with h | ⟨ob', h⟩
      · obtain ⟨_, q', _, _, _, h3, h4⟩ := hL.2 a h
        rw [jn_l ho] at h4; simp at h4; rcases h3 with rfl | rfl <;> simp at h4
      · rcases hc a with h | h | ⟨_, h, _⟩ <;> simp_all
    have toI : ∀ (i : Nat) a, as[i]? = some a → withDrops E as (.inr i) = .own a := by
      intro i a hi; simp [withDrops, hi]
    refine ⟨?_, ?_⟩
    · rintro p a (⟨q, _, hq⟩ | ⟨x, _, hx⟩ | ⟨i, _, hi⟩)
      · obtain ⟨ob, ho⟩ := ih.1 q a hq
        have : ¬ S a := by
          intro hs; obtain ⟨_, q', _, _, _, h3, h4⟩ := hL.2 a hs
          rw [jn_l ho] at h4; simp at h4; rcases h3 with rfl | rfl <;> simp at h4
        exact ⟨ob, by rw [← hL.1 a this]; exact jn_l ho⟩
      · exact hE.1 (.inl x) a hx
      · exact hE.1 (.inr i) a (toI i a hi)
    · rintro p p' a (⟨q, e, hq⟩ | ⟨x, e, hx⟩ | ⟨i, e, hi⟩) (⟨q', e', hq'⟩ | ⟨x', e', hx'⟩ | ⟨i', e', hi'⟩)
      · rw [e, e', ih.2 q q' a hq hq']
      · exact (key a q (.inl x') hq hx').elim
      · exact (key a q (.inr i') hq (toI _ _ hi')).elim
      · exact (key a q' (.inl x) hq' hx).elim
      · have := hE.2 (.inl x) (.inl x') a hx hx'; simp at this; rw [e, e', this]
      · have := hE.2 (.inl x) (.inr i') a hx (toI _ _ hi'); simp at this
      · exact (key a q' (.inr i) hq' (toI _ _ hi)).elim
      · have := hE.2 (.inr i) (.inl x') a (toI _ _ hi) hx'; simp at this
      · have := hE.2 (.inr i) (.inr i') a (toI _ _ hi) (toI _ _ hi'); simp at this; rw [e, e', this]
  | @par R R1 R2 c T U Q P hR hc _ _ _ ih1 ih2 _ =>
    subst hR
    have key : ∀ a q q', T.holds q a → U.holds q' a → False := fun a q q' hq hq' => by
      obtain ⟨o, ho⟩ := ih1.1 q a hq
      obtain ⟨o', ho'⟩ := ih2.1 q' a hq'
      rcases hc a with h | h | ⟨_, h, _⟩ <;> simp_all
    refine ⟨?_, ?_⟩
    · rintro p a (⟨q, _, hq⟩ | ⟨q, _, hq⟩)
      · obtain ⟨o, ho⟩ := ih1.1 q a hq; exact ⟨o, jn_l ho⟩
      · obtain ⟨o, ho⟩ := ih2.1 q a hq; exact ⟨o, jn_r hc ho⟩
    · rintro p p' a (⟨q, e, hq⟩ | ⟨q, e, hq⟩) (⟨q', e', hq'⟩ | ⟨q', e', hq'⟩)
      · rw [e, e', ih1.2 q q' a hq hq']
      · exact (key a _ _ hq hq').elim
      · exact (key a _ _ hq' hq).elim
      · rw [e, e', ih2.2 q q' a hq hq']
  | over => exact ⟨fun p a h => h.elim, fun p p' a h => h.elim⟩

theorem Low.some {R Rin S} (h : Low R Rin S) {a q o} (ha : Rin a = some (q, o)) :
    ∃ q', R a = some (q', o) ∧ (q ≠ .shr → q' ≠ .shr) := by
  by_cases hs : S a
  · obtain ⟨q1, q2, o', h1, h2, _, h4⟩ := h.2 a hs
    rw [ha] at h4; simp at h4; exact ⟨q1, h4.2 ▸ h1, fun _ => h2⟩
  · rw [h.1 a hs] at ha; exact ⟨q, ha, id⟩

theorem WT.in_mut {R T P} (h : WT Δ R T P) :
    (∀ p c, T.inside p c → ∃ q o, R c = some (q, o) ∧ (q ≠ .shr ∨ ¬ o.kindIs .mut)) ∧
    ∀ p p' c, T.inside p c → T.inside p' c → p = p' ∨ ∃ q o, R c = some (q, o) ∧ ¬ o.kindIs .mut := by
  induction h with
  | ev | ret | drp | over => exact ⟨fun p a h => h.elim, fun p p' a h => h.elim⟩
  | bnd _ _ ih => exact ih
  | fin hL _ _ _ _ _ _ ih =>
    constructor
    · intro p c hp; obtain ⟨q, o, h1, h2⟩ := ih.1 p c hp
      obtain ⟨q', h3, h4⟩ := hL.some h1; exact ⟨q', o, h3, h2.imp h4 id⟩
    · intro p p' c hp hp'; refine (ih.2 p p' c hp hp').imp id ?_
      rintro ⟨q, o, h1, h2⟩; obtain ⟨q', h3, _⟩ := hL.some h1; exact ⟨q', o, h3, h2⟩
  | aft hR hc _ _ _ ih =>
    subst hR; constructor
    · intro p c hp; obtain ⟨q, o, h1, h2⟩ := ih.1 p c hp; exact ⟨q, o, jn_l h1, h2⟩
    · intro p p' c hp hp'; refine (ih.2 p p' c hp hp').imp id ?_
      rintro ⟨q, o, h1, h2⟩; exact ⟨q, o, jn_l h1, h2⟩
  | @frm R Rl S R1 R2 o T E as Q P hL hR hc _ _ _ ho _ ih _ =>
    subst hR
    have key : ∀ c q, T.inside q c → o = some c → ∃ q o, R c = some (q, o) ∧ ¬ o.kindIs .mut := by
      intro c q hq hx
      obtain ⟨q1, ob, h1, h2⟩ := ih.1 q c hq
      obtain ⟨q2, ob', h3, h4⟩ := ho c hx
      rcases hc c with h | h | ⟨o', h, h'⟩
      · simp_all
      · simp_all
      · rw [h] at h1; simp at h1; rw [← h1.1, ← h1.2] at h2; simp at h2
        obtain ⟨q', h5, _⟩ := hL.some (jn_l h); exact ⟨q', o', h5, h2⟩
    constructor
    · rintro p c (⟨_, hx⟩ | ⟨q, _, hq⟩)
      · obtain ⟨q, ob, h1, h2⟩ := ho c hx
        obtain ⟨q', h3, h4⟩ := hL.some (jn_r hc h1); exact ⟨q', ob, h3, h2.imp h4 id⟩
      · obtain ⟨q, ob, h1, h2⟩ := ih.1 q c hq
        obtain ⟨q', h3, h4⟩ := hL.some (jn_l h1); exact ⟨q', ob, h3, h2.imp h4 id⟩
    · rintro p p' c (⟨e, hx⟩ | ⟨q, e, hq⟩) (⟨e', hx'⟩ | ⟨q', e', hq'⟩)
      · exact .inl (e.trans e'.symm)
      · exact .inr (key c q' hq' hx)
      · exact .inr (key c q hq hx')
      · rcases ih.2 q q' c hq hq' with h | ⟨q, ob, h1, h2⟩
        · exact .inl (by rw [e, e', h])
        · obtain ⟨q', h3, _⟩ := hL.some (jn_l h1); exact .inr ⟨q', ob, h3, h2⟩
  | @par R R1 R2 c T U Q P hR hc _ _ _ ih1 ih2 _ =>
    subst hR
    have key : ∀ c q q', T.inside q c → U.inside q' c →
        ∃ q o, jn R1 R2 c = some (q, o) ∧ ¬ o.kindIs .mut := by
      intro c q q' hq hq'
      obtain ⟨q1, ob, h1, h2⟩ := ih1.1 q c hq
      obtain ⟨q2, ob', h3, h4⟩ := ih2.1 q' c hq'
      rcases hc c with h | h | ⟨o', h, h'⟩
      · simp_all
      · simp_all
      · rw [h] at h1; simp at h1; rw [← h1.1, ← h1.2] at h2; simp at h2
        exact ⟨_, o', jn_l h, h2⟩
    constructor
    · rintro p c (⟨q, _, hq⟩ | ⟨q, _, hq⟩)
      · obtain ⟨q, ob, h1, h2⟩ := ih1.1 q c hq; exact ⟨q, ob, jn_l h1, h2⟩
      · obtain ⟨q, ob, h1, h2⟩ := ih2.1 q c hq; exact ⟨q, ob, jn_r hc h1, h2⟩
    · rintro p p' c (⟨q, e, hq⟩ | ⟨q, e, hq⟩) (⟨q', e', hq'⟩ | ⟨q', e', hq'⟩)
      · rcases ih1.2 q q' c hq hq' with h | ⟨q, ob, h1, h2⟩
        · exact .inl (by rw [e, e', h])
        · exact .inr ⟨q, ob, jn_l h1, h2⟩
      · exact .inr (key c _ _ hq hq')
      · exact .inr (key c _ _ hq' hq)
      · rcases ih2.2 q q' c hq hq' with h | ⟨q, ob, h1, h2⟩
        · exact .inl (by rw [e, e', h])
        · exact .inr ⟨q, ob, jn_r hc h1, h2⟩

/-- every live name points at something good -/
theorem SOK.val {ρ Γ E R x u} (h : SOK Δ ρ Γ E R) (hx : Γ x = some u) :
    ∃ F, VOK Δ R u.ty u.perm u.perm.q (E x) F := by
  obtain ⟨⟨F, h⟩, _⟩ := h; exact ⟨_, h.val (some x) u hx⟩

theorem VOK.use {N H R Rf ty p q b F} (hH : HOK N H (jn R Rf)) (h : VOK Δ R ty p q b F) :
    usable H b := by
  obtain ⟨a, o, h⟩ := h.base
  refine ⟨a, h.addr, ?_, fun t ht => ?_⟩
  · obtain ⟨c, h1, _, h2⟩ := hH.res _ _ _ (jn_l h.res); exact ⟨c, h1, h2⟩
  · obtain ⟨c, h1, _, h2⟩ := hH.res _ _ _ (jn_l (h.toks t ht).2); exact ⟨c, h1, h2⟩

theorem ownOf_some {b : Bind} {a} : ownOf b = some a ↔ b = .own a := by
  cases b <;> simp [ownOf]

theorem VOK.reach {N H R Rf ty p q b F} (hH : HOK N H (jn R Rf)) (h : VOK Δ R ty p q b F) :
    ∀ a d, b.addr = some a → OwnReach H a d → liveA H d := by
  have top : ∀ {p q b F a o}, Base R p q b F a o → ∃ c, H a = some c ∧ c.obj = o ∧ c.live = true :=
    fun h => hH.res _ _ _ (jn_l h.res)
  induction h with
  | dat h _ =>
    intro a d ha hr; rw [h.addr] at ha; simp at ha; subst ha
    obtain ⟨c, h1, h2, h3⟩ := top h
    cases hr with
    | refl => exact ⟨c, h1, h3⟩
    | step h4 h5 _ => rw [h1] at h4; simp at h4; subst h4; rw [h2] at h5; simp [Obj.owned] at h5
  | fut h _ =>
    intro a d ha hr; rw [h.addr] at ha; simp at ha; subst ha
    obtain ⟨c, h1, h2, h3⟩ := top h
    cases hr with
    | refl => exact ⟨c, h1, h3⟩
    | step h4 h5 _ => rw [h1] at h4; simp at h4; subst h4; rw [h2] at h5; simp [Obj.owned] at h5
  | clo ec G h _ _ _ _ _ _ _ _ _ ih =>
    intro a d ha hr; rw [h.addr] at ha; simp at ha; subst ha
    obtain ⟨c, h1, h2, h3⟩ := top h
    cases hr with
    | refl => exact ⟨c, h1, h3⟩
    | step h4 h5 h6 =>
      rw [h1] at h4; simp at h4; subst h4; rw [h2] at h5; simp [Obj.owned] at h5
      obtain ⟨y, hy, h7⟩ := h5
      refine ih y hy _ d ?_ h6
      rw [ownOf_some.1 h7]; rfl

theorem argsOk_some {ru : Rules} {Γ : Ctx} : ∀ {xs ps}, argsOk ru Γ xs ps = true →
    xs.length = ps.length ∧ ∀ (i : Nat) x, xs[i]? = some x → ∃ e p, Γ x = some e ∧ ps[i]? = some p ∧
      e.perm = p.2 ∧ fits ru e.ty p.1 = true := by
  intro xs; induction xs with
  | nil => intro ps h; cases ps <;> simp [argsOk] at h ⊢
  | cons x xs ih =>
    intro ps h; rcases ps with _ | ⟨⟨t, p⟩, ps⟩
    · simp [argsOk] at h
    · simp only [argsOk, Bool.and_eq_true] at h
      obtain ⟨h1, h2⟩ := ih h.2
      refine ⟨by simp [h1], ?_⟩
      intro i y hi; cases i with
      | succ i => simp at hi; obtain ⟨e, p', h3⟩ := h2 i y hi; exact ⟨e, p', by simpa using h3⟩
      | zero =>
        simp at hi; subst hi; have h3 := h.1
        cases hx : Γ x with
        | none => simp [hx] at h3
        | some e => simp [hx] at h3; exact ⟨e, (t, p), rfl, by simp, h3⟩

/-- the checker lets an expression use only names that are live -/
theorem chk_uses {ru Δ e Γ r} (h : chk ru Δ e Γ = some r) : ∀ x, x ∈ e.uses → ∃ u, Γ x = some u := by
  intro x hx
  cases e <;> simp only [Exp.uses, List.mem_singleton, List.not_mem_nil] at hx
  case clo k caps body =>
    simp only [chk] at h; split at h
    · rename_i h1; have := (List.all_eq_true.1 h1.2) x hx; exact Option.isSome_iff_exists.1 this
    · simp at h
  case spawn caps a f b =>
    simp only [chk] at h; split at h
    · rename_i h1; have := (List.all_eq_true.1 h1.2) x hx; exact Option.isSome_iff_exists.1 this
    · simp at h
  case app g xs =>
    simp only [chk] at h; split at h
    · split at h
      · rename_i h1
        obtain ⟨i, hi⟩ := List.mem_iff_getElem?.1 hx
        obtain ⟨e, p, h2, _⟩ := (argsOk_some h1.2).2 i x hi; exact ⟨e, h2⟩
      · simp at h
    · simp at h
  all_goals
    subst hx; simp only [chk] at h; split at h
    · rename_i u hu; exact ⟨u, hu⟩
    · simp at h

theorem WT.noDead {N H R T P Rf} (h : WT Δ R T P) (hc : Compat R Rf) (hH : HOK N H (jn R Rf)) :
    ¬ DeadUse H T := by
  induction h generalizing Rf with
  | ev h hk _ =>
    rintro (⟨x, hx, hn⟩ | ⟨x, a, d, he, ha, hr, hd⟩)
    · obtain ⟨u, hu⟩ := chk_uses hk x hx
      obtain ⟨F, hv⟩ := h.val hu; exact hn (hv.use hH)
    · obtain ⟨u, hu⟩ := chk_uses hk x (by subst he; simp [Exp.uses])
      obtain ⟨F, hv⟩ := h.val hu; exact hd (hv.reach hH a d ha hr)
  | ret | over => exact id
  | bnd _ _ ih => exact ih hc hH
  | fin hL _ _ _ _ _ _ ih => exact ih (hL.compat hc) (hL.hok hc hH)
  | aft hR hc' _ _ _ ih =>
    subst hR; rw [jn_assoc] at hH; exact ih (hc'.assoc hc).1 hH
  | drp hR hc' hd _ _ =>
    subst hR; rintro ⟨a, ha, hn⟩
    obtain ⟨o, ho⟩ := (hd.mem a ha).2
    obtain ⟨c, h1, _, h2⟩ := hH.res a _ _ (jn_l (jn_l ho)); exact hn ⟨c, h1, h2⟩
  | frm hL hR hc' _ _ _ _ _ ih _ =>
    subst hR; have := hL.hok hc hH; rw [jn_assoc] at this
    exact ih (hc'.assoc (hL.compat hc)).1 this
  | par hR hc' _ _ _ ih1 ih2 =>
    subst hR; rintro (h | h)
    · rw [jn_assoc] at hH; exact ih1 (hc'.assoc hc).1 hH h
    · rw [jn_comm hc'] at hH hc; rw [jn_assoc] at hH; exact ih2 (hc'.symm.assoc hc).1 hH h

theorem WT.noEarly {N H R T P Rf} (h : WT Δ R T P) (hc : Compat R Rf) (hH : HOK N H (jn R Rf)) :
    ¬ EarlyCleanup H T := by
  induction h generalizing Rf with
  | ev | ret | over | drp => exact id
  | bnd _ _ ih => exact ih hc hH
  | fin hL hT _ _ _ hv _ ih =>
    have ih := ih (hL.compat hc) (hL.hok hc hH)
    cases hT with
    | ret h1 h2 =>
      rcases hv _ _ _ (Pers.refl _) h2 with rfl | ⟨ty, p, q, F, h3, h4⟩
      · intro h; cases h with
        | tok h => simp [Bind.toks] at h
        | cap h => simp [Bind.addr] at h
      · exact h3.noVia (hL.hok hc hH) h4
    | _ => exact ih
  | aft hR hc' _ _ _ ih =>
    subst hR; rw [jn_assoc] at hH; exact ih (hc'.assoc hc).1 hH
  | frm hL hR hc' _ _ _ _ _ ih _ =>
    subst hR; have := hL.hok hc hH; rw [jn_assoc] at this
    exact ih (hc'.assoc (hL.compat hc)).1 this
  | par hR hc' _ _ _ ih1 ih2 =>
    subst hR; rintro (h | h)
    · rw [jn_assoc] at hH; exact ih1 (hc'.assoc hc).1 hH h
    · rw [jn_comm hc'] at hH hc; rw [jn_assoc] at hH; exact ih2 (hc'.symm.assoc hc).1 hH h

theorem chk_touch {ru Δ e Γ r m x} (h : chk ru Δ e Γ = some r) (ht : e.touch = some (m, x)) :
    ∃ u, Γ x = some u ∧ (ru = strict → m = .mut → u.perm ≠ .shr) := by
  have hx : x ∈ e.uses := by
    revert ht; cases e <;> simp [Exp.touch, Exp.uses]
    case acc => exact fun _ h => h.symm
    case drop | copy | await => exact fun _ h => h.symm
    case call k y => cases k <;> simp <;> exact fun _ h => h.symm
  obtain ⟨u, hu⟩ := chk_uses h x hx
  refine ⟨u, hu, ?_⟩
  rintro rfl rfl hs
  revert ht; cases e <;> simp [Exp.touch]
  case acc m y => rintro rfl rfl; simp [chk, hu, loanOk, hs] at h
  case drop y => rintro rfl; simp [chk, hu, strict, hs] at h
  case await y => rintro rfl; simp [chk, hu, strict, hs] at h
  case call k y =>
    cases k <;> simp <;> rintro rfl <;> simp [chk, hu, hs] at h <;> split at h <;> simp_all

theorem WT.does {R T P} (h : WT Δ R T P) :
    ∀ m a, T.does m a → ∃ q o, R a = some (q, o) ∧ (m = .mut → q ≠ .shr) := by
  induction h with
  | ev h hk _ =>
    rintro m a ⟨x, h1, h2⟩
    obtain ⟨u, hu, h3⟩ := chk_touch hk h1
    obtain ⟨F, hv⟩ := h.val hu
    obtain ⟨a', o, hb⟩ := hv.base
    have := hb.addr; rw [h2] at this; simp at this; subst this
    exact ⟨_, o, hb.res, fun hm hq => h3 rfl hm (Perm.q_shr.1 hq)⟩
  | ret | over => exact fun _ _ h => h.elim
  | bnd _ _ ih => exact ih
  | fin hL _ _ _ _ _ _ ih =>
    intro m a h; obtain ⟨q, o, h1, h2⟩ := ih m a h
    obtain ⟨q', h3, h4⟩ := hL.some h1; exact ⟨q', o, h3, fun hm => h4 (h2 hm)⟩
  | aft hR _ _ _ _ ih =>
    subst hR; intro m a h; obtain ⟨q, o, h1, h2⟩ := ih m a h; exact ⟨q, o, jn_l h1, h2⟩
  | drp hR _ hd _ _ =>
    subst hR; rintro m a ⟨rfl, ha⟩; obtain ⟨o, ho⟩ := (hd.mem a ha).2
    exact ⟨_, o, jn_l ho, by simp⟩
  | frm hL hR _ _ _ _ _ _ ih _ =>
    subst hR; intro m a h; obtain ⟨q, o, h1, h2⟩ := ih m a h
    obtain ⟨q', h3, h4⟩ := hL.some (jn_l h1); exact ⟨q', o, h3, fun hm => h4 (h2 hm)⟩
  | par hR hc _ _ _ ih1 ih2 =>
    subst hR; rintro m a (h | h)
    · obtain ⟨q, o, h1, h2⟩ := ih1 m a h; exact ⟨q, o, jn_l h1, h2⟩
    · obtain ⟨q, o, h1, h2⟩ := ih2 m a h; exact ⟨q, o, jn_r hc h1, h2⟩

theorem WT.noRace {R T P} (h : WT Δ R T P) : ¬ T.race := by
  induction h with
  | ev | ret | over | drp => exact id
  | bnd _ _ ih | fin _ _ _ _ _ _ _ ih | aft _ _ _ _ _ ih | frm _ _ _ _ _ _ _ _ ih _ => exact ih
  | par hR hc h1 h2 _ ih1 ih2 =>
    rintro (⟨a, m, n, k1, k2, k3⟩ | h | h)
    · obtain ⟨q, o, l1, l2⟩ := h1.does m a k1
      obtain ⟨q', o', l3, l4⟩ := h2.does n a k2
      rcases hc a with h | h | ⟨ob, h, h'⟩
      · simp_all
      · simp_all
      · rw [h] at l1; rw [h'] at l3; simp at l1 l3
        rcases k3 with k | k
        · exact l2 k l1.1.symm
        · exact l4 k l3.1.symm
    · exact ih1 h
    · exact ih2 h

/-! ### Preservation, one construct at a time -/

/-- what a step has to show: new resources that fit, with nothing lent taken away -/
def Sol (Δ : List FnDef) (R Rf : Res) (H : Heap) (N' : Nat) (H' : Heap) (T' : Tree)
    (P : Bind → Env → Res → Prop) : Prop :=
  ∃ R', WT Δ R' T' P ∧ Compat R' Rf ∧ HOK N' H' (jn R' Rf) ∧ Pers R R' ∧ Guar H H' R

theorem Sol.same {N H R Rf T P} (h : WT Δ R T P) (hc : Compat R Rf) (hH : HOK N H (jn R Rf)) :
    Sol Δ R Rf H N H T P := ⟨R, h, hc, hH, .refl _, .refl _ _⟩

theorem EOKF.sub {I : Type} {ρ Γ E R F} {Γ2 : I → Option Ent} {E2 : I → Bind}
    (h : EOKF Δ ρ Γ E R F) (h1 : ∀ i e, Γ2 i = some e → Γ i = some e ∧ E2 i = E i)
    (h2 : ∀ i a, E2 i = .own a → E i = .own a) : EOKF Δ ρ Γ2 E2 R F := by
  refine ⟨?_, ?_, ?_, ?_, ?_⟩
  · intro i a hi; exact h.own1 i a (h2 i a hi)
  · intro i j a hi hj; exact h.own2 i j a (h2 i a hi) (h2 j a hj)
  · intro i e hi; rw [(h1 i e hi).2]; exact h.val i e (h1 i e hi).1
  · intro i j e e' hne hi hj; exact h.sep i j e e' hne (h1 i e hi).1 (h1 j e' hj).1
  · intro i e z a hi; exact h.reg i e z a (h1 i e hi).1

/-- a new unnamed value next to the names -/
theorem Post.put {ρ Γ E R F e v Fv} (h : EOKF Δ ρ (ext Γ none) (ext E .gone) R F)
    (hv : VOK Δ R e.ty e.perm e.perm.q v Fv)
    (hs : ∀ x u a, Γ x = some u → Fv a → F (some x) a → ∃ o, R a = some (.shr, o))
    (hr : ∀ z a, z ∉ e.srcs → Fv a → ρ z a → ∃ q o, R a = some (q, o) ∧ (q = .own ∨ q = .kept))
    (hE : ∀ a x, v = .own a → E x ≠ .own a) : Post Δ ρ Γ (some e) v E R := by
  refine ⟨⟨fun i => match i with | none => Fv | some x => F (some x), ?_, ?_, ?_, ?_, ?_⟩, by simp⟩
  · intro i a hi; cases i with
    | none =>
      obtain ⟨a', o, hb⟩ := hv.base
      change v = .own a at hi
      have h1 := hb.addr; rw [hi] at h1; simp [Bind.addr] at h1; subst h1
      have h2 : e.perm = .own := hb.isOwn.2 hi
      exact ⟨o, by rw [hb.res, h2]; rfl⟩
    | some x => exact h.own1 (some x) a hi
  · intro i j a hi hj; cases i <;> cases j
    · rfl
    · exact absurd hj (hE a _ hi)
    · exact absurd hi (hE a _ hj)
    · exact h.own2 _ _ a hi hj
  · intro i u hi; cases i with
    | none => simp only [ext, Option.some.injEq] at hi; subst hi; exact hv
    | some x => exact h.val (some x) u hi
  · intro i j u u' hne hi hj a ha hb; cases i <;> cases j
    · exact absurd rfl hne
    · exact hs _ _ a hj ha hb
    · exact hs _ _ a hi hb ha
    · exact h.sep _ _ u u' hne hi hj a ha hb
  · intro i u z a hi hz ha hr'; cases i with
    | none => simp only [ext, Option.some.injEq] at hi; subst hi; exact hr z a hz ha hr'
    | some x => exact h.reg (some x) u z a hi hz ha hr'

/-- giving the unnamed value a name -/
theorem Post.name {ρ Γ t v E R} (h : Post Δ ρ Γ t v E R) (x : Var) :
    SOK Δ ρ (up Γ x t) (up E x v) R := by
  obtain ⟨⟨F, h⟩, _⟩ := h
  refine ⟨h.reindex (fun j => match j with
    | none => none | some y => if y = x then some none else some (some y)) ?_ ?_ (fun _ _ h => h) ?_, fun _ => rfl⟩
  · intro j a hj; cases j with
    | none => simp [ext] at hj
    | some y => by_cases e : y = x
                · subst e; simp [ext, up] at hj ⊢; exact hj
                · simp [ext, up, e] at hj ⊢; exact hj
  · intro j e' hj; cases j with
    | none => simp [ext] at hj
    | some y => by_cases e : y = x
                · subst e; simp only [ext, up, if_true] at hj ⊢
                  exact ⟨none, e', rfl, hj, rfl, fits_refl _, rfl, fun _ h => .inl h⟩
                · simp only [ext, up, e, if_false] at hj ⊢
                  exact ⟨some y, e', rfl, hj, rfl, fits_refl _, rfl, fun _ h => .inl h⟩
  · intro j j' i hj hj'; left
    cases j with
    | none => simp at hj
    | some y => cases j' with
      | none => simp at hj'
      | some y' =>
        by_cases e : y = x <;> by_cases e' : y' = x <;> simp [e, e'] at hj hj' ⊢
        · rw [← hj] at hj'; simp at hj'
        · rw [← hj] at hj'; simp at hj'
        · rw [← hj] at hj'; simpa using hj'.symm

/-- forgetting names -/
theorem Post.forget {ρ Γ Γ2 t v E E2 R} (h : Post Δ ρ Γ t v E R)
    (h1 : ∀ x e, Γ2 x = some e → Γ x = some e ∧ E2 x = E x)
    (h2 : ∀ x a, E2 x = .own a → E x = .own a) : Post Δ ρ Γ2 t v E2 R := by
  obtain ⟨⟨F, h⟩, hg⟩ := h
  refine ⟨⟨F, h.sub ?_ ?_⟩, hg⟩
  · intro i e hi; cases i with
    | none => exact ⟨hi, rfl⟩
    | some x => exact h1 x e hi
  · intro i a hi; cases i with
    | none => exact hi
    | some x => exact h2 x a hi

/-- making a new thing -/
theorem allocR {N H R R' Rf o} (hc : Compat R Rf) (hH : HOK N H (jn R Rf))
    (ho : ∀ f, o = .fut f → (∃ r, H f = some r ∧ r.res = none) ∧
      ∀ a c, H a = some c → c.live = true → c.obj ≠ .fut f)
    (hN : R' N = some (.own, o))
    (hR : ∀ a, a ≠ N → R' a = R a ∨ ∃ ob, R a = some (.own, ob) ∧ R' a = some (.kept, ob))
    (hcap : ∀ y v, CapOwn o y v → (∃ ob, R v = some (.own, ob)) ∧ ∀ ob, R' v ≠ some (.own, ob))
    (hu : ∀ y y' v, CapOwn o y v → CapOwn o y' v → y = y') :
    Compat R' Rf ∧ HOK (N+1) (up H N (some (.mk0 o))) (jn R' Rf) ∧ Pers R R' ∧
      Guar H (up H N (some (.mk0 o))) R := by
  have hn : jn R Rf N = none := by
    cases h : jn R Rf N with
    | none => rfl
    | some p => obtain ⟨c, h1, _⟩ := hH.res N p.1 p.2 h; rw [hH.dom N (Nat.le_refl _)] at h1; simp at h1
  have hn' := jn_none.1 hn
  have cc : Compat R' Rf := by
    intro a; by_cases e : a = N
    · subst e; exact .inr (.inl hn'.2)
    · rcases hR a e with h | ⟨ob, h1, h2⟩
      · rw [h]; exact hc a
      · have := hc a; rw [h1] at this; simp at this; exact .inr (.inl this)
  have fr : ∀ v ob, R v = some (.own, ob) → Rf v = none := by
    intro v ob h; have := hc v; rw [h] at this; simpa using this
  have g1 : ∀ a, a ≠ N → jn R' Rf a = jn R Rf a ∨
      ∃ ob, jn R Rf a = some (.own, ob) ∧ jn R' Rf a = some (.kept, ob) := by
    intro a e; rcases hR a e with h | ⟨ob, h1, h2⟩
    · left; simp only [jn, h]
    · right; exact ⟨ob, jn_l h1, jn_l h2⟩
  have g2 : ∀ y v, CapOwn o y v → (∃ ob, jn R Rf v = some (.own, ob)) ∧
      ∀ ob, jn R' Rf v ≠ some (.own, ob) := by
    intro y v hv; obtain ⟨⟨ob, h1⟩, h2⟩ := hcap y v hv
    refine ⟨⟨ob, jn_l h1⟩, fun ob' h3 => ?_⟩
    rcases jn_or h3 with h3 | h3
    · exact h2 ob' h3
    · rw [fr v ob h1] at h3; simp at h3
  obtain ⟨h1, h2⟩ := HOK.alloc (R' := jn R' Rf) hH ho (jn_l hN) g1 g2 hu
  · refine ⟨cc, h1, ?_, ?_⟩
    · intro a q ob ha hq
      have e : a ≠ N := by intro e; subst e; simp_all
      rcases hR a e with h | ⟨ob', h3, h4⟩
      · rw [h]; exact ha
      · rw [h3] at ha; simp at ha; rcases hq with rfl | rfl <;> simp at ha
    · intro p v hp; rcases h2 p v hp with h | ⟨_, h⟩
      · exact .inl h
      · exact .inr (.inl (hcap _ v h).1)

theorem fresh_none {N H R Rf} (hH : HOK N H (jn R Rf)) : R N = none ∧ Rf N = none := by
  apply jn_none.1
  cases h : jn R Rf N with
  | none => rfl
  | some p => obtain ⟨c, h1, _⟩ := hH.res N p.1 p.2 h; rw [hH.dom N (Nat.le_refl _)] at h1; simp at h1

/-- a new closure takes its captures along -/
theorem mkClo {N H R Rf k caps} {C : Env} {body} {ec : Var → Ent} {G : Var → Addr → Prop} {k' cp bor}
    (hc : Compat R Rf) (hH : HOK N H (jn R Rf)) (hn : caps.Nodup)
    (hv : ∀ y, y ∈ caps → VOK Δ R (ec y).ty (ec y).perm (ec y).perm.q (C y) (G y))
    (hs : ∀ y z, y ∈ caps → z ∈ caps → y ≠ z → ∀ a, G y a → G z a → ∃ o, R a = some (.shr, o))
    (hb : ∃ Γ', chk strict Δ body (viewCtx k caps ec) = some (none, Γ')) (hk : k.le k' = true)
    (hcp : cp = true → ∀ y, y ∈ caps →
      ((ec y).perm = .own ∧ cpTy strict (ec y).ty = true) ∨ (ec y).perm = .shr)
    (hbor : bor = false → ∀ y, y ∈ caps → (ec y).perm = .own ∧ (ec y).ty.bor = false) :
    ∃ R', VOK Δ R' (.fn k' cp bor) .own .own (.own N) (fun a => a = N ∨ ∃ y, y ∈ caps ∧ G y a) ∧
      Compat R' Rf ∧ HOK (N+1) (up H N (some (.mk0 (.clo k caps C body)))) (jn R' Rf) ∧ Pers R R' ∧
      Guar H (up H N (some (.mk0 (.clo k caps C body)))) R ∧
      (∀ a, a ≠ N → (∀ y, y ∈ caps → C y ≠ .own a) → R' a = R a) ∧
      (∀ a q o, a ≠ N → R a = some (q, o) → (q = .own ∨ q = .kept) →
        ∃ q', R' a = some (q', o) ∧ (q' = .own ∨ q' = .kept)) := by
  classical
  have hNn := (fresh_none hH).1
  have ow : ∀ y a, y ∈ caps → C y = .own a → G y a ∧ (ec y).perm = .own ∧ ∃ o, R a = some (.own, o) := by
    intro y a hy ha
    obtain ⟨a', o, h⟩ := (hv y hy).base
    have h1 := h.addr; rw [ha] at h1; simp [Bind.addr] at h1; subst h1
    have h2 := h.isOwn.2 ha
    exact ⟨h.mem, h2, o, by rw [h.res, h2]; rfl⟩
  have uq : ∀ y z a, y ∈ caps → z ∈ caps → C y = .own a → G z a → y = z := by
    intro y z a hy hz h1 h2
    by_cases e : y = z
    · exact e
    · obtain ⟨h3, _, o, h4⟩ := ow y a hy h1
      obtain ⟨o', h5⟩ := hs y z hy hz e a h3 h2; simp_all
  let R' : Res := fun a => if a = N then some (.own, .clo k caps C body) else
    if ∃ y, y ∈ caps ∧ C y = .own a then (R a).map fun p => (.kept, p.2) else R a
  have r1 : R' N = some (.own, .clo k caps C body) := by simp [R']
  have r2 : ∀ a, a ≠ N → (∀ y, y ∈ caps → C y ≠ .own a) → R' a = R a := by
    intro a h1 h2; simp only [R', if_neg h1]; rw [if_neg]; rintro ⟨y, h3, h4⟩; exact h2 y h3 h4
  have r3 : ∀ y a o, y ∈ caps → C y = .own a → R a = some (.own, o) → R' a = some (.kept, o) := by
    intro y a o hy h1 h2
    have e : a ≠ N := by intro e; subst e; simp_all
    simp only [R', if_neg e]; rw [if_pos ⟨y, hy, h1⟩, h2]; rfl
  have gN : ∀ y, y ∈ caps → ∀ a, G y a → a ≠ N := by
    intro y hy a ha e; subst e; obtain ⟨q, o, h⟩ := (hv y hy).inR _ ha; simp_all
  have hal := allocR (o := .clo k caps C body) (R' := R') hc hH (by simp) r1 (fun a e => ?_)
    (fun y v hy => ?_) (fun y z v hy hz => ?_)
  · refine ⟨R', ?_, hal.1, hal.2.1, hal.2.2.1, hal.2.2.2, r2, ?_⟩
    · refine .clo ec G ⟨rfl, by simp, by simp [Bind.toks], .inl rfl, r1⟩ (fun a ha => ha.imp id .inr)
        (fun y hy => ?_) (fun y hy a ha => ⟨.inr ⟨y, hy, ha⟩, gN y hy a ha⟩) ?_ hn hb hk hcp hbor
      · by_cases hp : (ec y).perm = .own
        · have h := hv y hy; rw [hp] at h ⊢
          refine h.retop (fun pp => by cases pp <;> rfl) (fun a o h1 h2 => ?_) (fun a h1 h2 => ?_)
            (by simp [Perm.q]) (by simp [sub])
          · obtain ⟨a', o', h3⟩ := h.base
            have h4 := h3.isOwn.1 rfl
            rw [h4] at h1; simp [Bind.addr] at h1; subst h1; exact r3 y _ o hy h4 h2
          · refine r2 a (gN y hy a h1) (fun z hz h3 => ?_)
            have := uq z y a hz hy h3 h1; subst this; rw [h3] at h2; simp [Bind.addr] at h2
        · have e : sub .own (ec y).perm = (ec y).perm.q := by
            cases h : (ec y).perm <;> simp [h] at hp <;> rfl
          rw [e]; refine (hv y hy).congr (fun a ha => r2 a (gN y hy a ha) (fun z hz h3 => ?_))
          have := uq z y a hz hy h3 ha; subst this; exact hp (ow z a hz h3).2.1
      · intro y z hy hz hne a ha hb'
        obtain ⟨o, h⟩ := hs y z hy hz hne a ha hb'
        refine ⟨o, ?_⟩; rw [r2 a (gN y hy a ha) (fun w hw h3 => ?_), h]
        obtain ⟨_, _, o', h4⟩ := ow w a hw h3; simp_all
    · intro a q o e h1 h2
      by_cases h3 : ∃ y, y ∈ caps ∧ C y = .own a
      · exact ⟨.kept, by simp only [R', if_neg e, if_pos h3, h1]; rfl, .inr rfl⟩
      · exact ⟨q, by simp only [R', if_neg e, if_neg h3, h1], h2⟩
  · by_cases h3 : ∃ y, y ∈ caps ∧ C y = .own a
    · obtain ⟨y, hy, h3⟩ := h3; obtain ⟨_, _, o, h4⟩ := ow y a hy h3
      exact .inr ⟨o, h4, r3 y a o hy h3 h4⟩
    · exact .inl (r2 a e (fun y hy h4 => h3 ⟨y, hy, h4⟩))
  · obtain ⟨_, _, _, _, h1, h2, h3⟩ := hy; simp at h1; obtain ⟨_, rfl, rfl, _⟩ := h1
    obtain ⟨_, _, o, h4⟩ := ow y v h2 h3
    exact ⟨⟨o, h4⟩, fun ob h5 => by rw [r3 y v o h2 h3 h4] at h5; simp at h5⟩
  · obtain ⟨_, _, _, _, h1, h2, h3⟩ := hy; simp at h1; obtain ⟨_, rfl, rfl, _⟩ := h1
    obtain ⟨_, _, _, _, h1', h2', h3'⟩ := hz; simp at h1'; obtain ⟨_, rfl, rfl, _⟩ := h1'
    exact uq y z v h2 h2' h3 (ow z v h2' h3').1

/-- ending something you own: what it owned becomes yours -/
theorem openIt {N H R Rf a c n ty F} (hc : Compat R Rf) (hH : HOK N H (jn R Rf))
    (h : VOK Δ R ty .own .own (.own a) F) (ha : H a = some c) (hn : c.obj.kindIs .once → n ≤ 1) :
    ∃ R', Compat R' Rf ∧ HOK N (up H a (some { c with live := false, runs := n })) (jn R' Rf) ∧
      Pers R R' ∧ Guar H (up H a (some { c with live := false, runs := n })) R ∧
      (∀ b, b ≠ a → ¬ (∃ o, R b = some (.kept, o) ∧ F b) → R' b = R b) ∧ R' a = none ∧
      (∀ b, R b = none → R' b = none) ∧
      ∀ k caps C body, c.obj = .clo k caps C body → ∃ (ec : Var → Ent) (G : Var → Addr → Prop),
        (∀ y, y ∈ caps → VOK Δ R' (ec y).ty (ec y).perm (ec y).perm.q (C y) (G y)) ∧
        (∀ y, y ∈ caps → ∀ b, G y b → F b ∧ b ≠ a) ∧
        (∀ y z, y ∈ caps → z ∈ caps → y ≠ z → ∀ b, G y b → G z b → ∃ o, R' b = some (.shr, o)) ∧
        caps.Nodup ∧ ∃ Γ', chk strict Δ body (viewCtx k caps ec) = some (none, Γ') := by
  classical
  obtain ⟨a', o, hb⟩ := h.base
  have e := hb.addr; simp [Bind.addr] at e; subst e
  have hco : c.obj = o := by
    obtain ⟨c', h1, h2, _⟩ := hH.res _ _ _ (jn_l hb.res); rw [ha] at h1; simp at h1; rw [h1, h2]
  have hfa : Rf a = none := by have := hc a; rw [hb.res] at this; simpa using this
  -- the general shape, given which places change hands
  have gen : ∀ (Ch : Addr → Prop), (∀ b, Ch b → b ≠ a ∧ F b ∧ (∃ o, R b = some (.kept, o)) ∧ ∃ y, HOwn H (a, y) b) →
      let R' : Res := fun b => if b = a then none else if Ch b then (R b).map fun p => (.own, p.2) else R b
      Compat R' Rf ∧ HOK N (up H a (some { c with live := false, runs := n })) (jn R' Rf) ∧
      Pers R R' ∧ Guar H (up H a (some { c with live := false, runs := n })) R ∧
      (∀ b, b ≠ a → ¬ (∃ o, R b = some (.kept, o) ∧ F b) → R' b = R b) ∧ R' a = none ∧
      (∀ b, R b = none → R' b = none) := by
    intro Ch hCh R'
    have r1 : ∀ b, b ≠ a → ¬ Ch b → R' b = R b := by intro b h1 h2; simp [R', h1, h2]
    have r2 : ∀ b o, b ≠ a → Ch b → R b = some (.kept, o) → R' b = some (.own, o) := by
      intro b o h1 h2 h3; simp [R', h1, h2, h3]
    have r0 : R' a = none := by simp [R']
    refine ⟨?_, ?_, ?_, ?_, ?_, r0, ?_⟩
    · intro b; by_cases h1 : b = a
      · subst h1; exact .inl r0
      · by_cases h2 : Ch b
        · obtain ⟨_, _, ⟨o, h3⟩, _⟩ := hCh b h2
          have := hc b; rw [h3] at this; simp at this; exact .inr (.inl this)
        · rw [r1 b h1 h2]; exact hc b
    · refine hH.dead ha (by rw [jn_l hb.res]; simp) hn (jn_none.2 ⟨r0, hfa⟩) (fun b h1 => ?_)
      by_cases h2 : Ch b
      · obtain ⟨_, _, ⟨o, h3⟩, h4⟩ := hCh b h2
        obtain ⟨cb, h5, h6, h7⟩ := hH.res _ _ _ (jn_l h3)
        exact .inr ⟨h4, _, o, cb, jn_l (r2 b o h1 h2 h3), h5, h6, h7⟩
      · left; simp only [jn, r1 b h1 h2]
    · intro b q o h1 hq
      have e1 : b ≠ a := by
        intro e; subst e; rw [hb.res] at h1; simp at h1; rcases hq with rfl | rfl <;> simp at h1
      rw [r1 b e1, h1]; intro h2; obtain ⟨_, _, ⟨o', h3⟩, _⟩ := hCh b h2
      rw [h3] at h1; simp at h1; rcases hq with rfl | rfl <;> simp at h1
    · intro p v hp; exact .inl (HOwn.dead ha hp).1
    · intro b h1 h2; refine r1 b h1 (fun h3 => h2 ?_)
      obtain ⟨_, h4, ⟨o', h5⟩, _⟩ := hCh b h3; exact ⟨o', h5, h4⟩
    · intro b h1; by_cases e1 : b = a
      · subst e1; exact r0
      · rw [r1 b e1, h1]; intro h2; obtain ⟨_, _, ⟨o', h5⟩, _⟩ := hCh b h2; simp_all
  cases h with
  | dat h1 _ =>
    have := gen (fun _ => False) (fun _ h => h.elim)
    refine ⟨_, this.1, this.2.1, this.2.2.1, this.2.2.2.1, this.2.2.2.2.1, this.2.2.2.2.2.1, this.2.2.2.2.2.2, ?_⟩
    intro k caps C body h2
    have h3 := h1.res; have h4 := h1.addr; simp [Bind.addr] at h4; subst h4
    rw [hb.res] at h3; simp at h3; rw [hco, h3] at h2; simp at h2
  | fut h1 _ =>
    have := gen (fun _ => False) (fun _ h => h.elim)
    refine ⟨_, this.1, this.2.1, this.2.2.1, this.2.2.2.1, this.2.2.2.2.1, this.2.2.2.2.2.1, this.2.2.2.2.2.2, ?_⟩
    intro k caps C body h2
    have h3 := h1.res; have h4 := h1.addr; simp [Bind.addr] at h4; subst h4
    rw [hb.res] at h3; simp at h3; rw [hco, h3] at h2; simp at h2
  | @clo _ _ _ _ a2 k k' cp bor caps C body ec G h1 h2 h3 h4 h5 h6 h7 h8 h9 h10 =>
    have e2 := h1.addr; simp [Bind.addr] at e2; subst e2
    have e3 := h1.res; rw [hb.res] at e3; simp at e3; subst e3
    have ow : ∀ y b, y ∈ caps → C y = .own b → G y b ∧ (ec y).perm = .own ∧ ∃ o, R b = some (.kept, o) := by
      intro y b hy hh
      obtain ⟨a', o, k1⟩ := (h3 y hy).base
      have k2 := k1.addr; rw [hh] at k2; simp [Bind.addr] at k2; subst k2
      have k3 := k1.isOwn.2 hh
      exact ⟨k1.mem, k3, o, by rw [k1.res, k3]; rfl⟩
    have uq : ∀ y z b, y ∈ caps → z ∈ caps → C y = .own b → G z b → y = z := by
      intro y z b hy hz k1 k2
      by_cases e : y = z
      · exact e
      · obtain ⟨k3, _, o, k4⟩ := ow y b hy k1
        obtain ⟨o', k5⟩ := h5 y z hy hz e b k3 k2; simp_all
    obtain ⟨c', l1, l2, l3⟩ := hH.res _ _ _ (jn_l hb.res)
    rw [ha] at l1; simp at l1; subst l1
    have := gen (fun b => ∃ y, y ∈ caps ∧ C y = .own b) (by
      rintro b ⟨y, hy, hh⟩
      obtain ⟨k1, _, k3⟩ := ow y b hy hh
      exact ⟨(h4 y hy b k1).2, (h4 y hy b k1).1, k3, y, c, ha, l3, .inl ⟨_, _, _, _, l2, hy, hh⟩⟩)
    refine ⟨_, this.1, this.2.1, this.2.2.1, this.2.2.2.1, this.2.2.2.2.1, this.2.2.2.2.2.1, this.2.2.2.2.2.2, ?_⟩
    intro k2 caps2 C2 body2 m1
    rw [l2] at m1; simp at m1; obtain ⟨rfl, rfl, rfl, rfl⟩ := m1
    refine ⟨ec, G, fun y hy => ?_, h4, fun y z hy hz hne b k1 k2 => ?_, h6, h7⟩
    · by_cases hp : (ec y).perm = .own
      · have h := h3 y hy; rw [hp] at h ⊢
        refine h.retop (fun pp => by cases pp <;> rfl) (fun b o k1 k2 => ?_) (fun b k1 k2 => ?_)
          (by simp [sub]) (by simp [Perm.q])
        · obtain ⟨b', o', k3⟩ := h.base
          have k4 := k3.isOwn.1 rfl
          rw [k4] at k1; simp [Bind.addr] at k1; subst k1
          simp only [if_neg (h4 y hy _ k3.mem).2]; rw [if_pos ⟨y, hy, k4⟩, k2]; rfl
        · simp only [if_neg (h4 y hy _ k1).2]; rw [if_neg]; rintro ⟨z, hz, k3⟩
          have := uq z y b hz hy k3 k1; subst this; rw [k3] at k2; simp [Bind.addr] at k2
      · have e : sub .own (ec y).perm = (ec y).perm.q := by
          cases h : (ec y).perm <;> simp [h] at hp <;> rfl
        rw [← e]; refine (h3 y hy).congr (fun b k1 => ?_)
        simp only [if_neg (h4 y hy _ k1).2]; rw [if_neg]; rintro ⟨z, hz, k3⟩
        have := uq z y b hz hy k3 k1; subst this; exact hp (ow z b hz k3).2.1
    · obtain ⟨o, k3⟩ := h5 y z hy hz hne b k1 k2
      refine ⟨o, ?_⟩
      simp only [if_neg (h4 y hy _ k1).2]; rw [if_neg, k3]; rintro ⟨w, hw, k4⟩
      obtain ⟨_, _, o', k5⟩ := ow w b hw k4; simp_all

/-- the captures of a dropped closure, as things to drop -/
theorem DL.caps {R} {C : Env} {ec : Var → Ent} {G : Var → Addr → Prop} : ∀ {l : List Var}, l.Nodup →
    (∀ y, y ∈ l → VOK Δ R (ec y).ty (ec y).perm (ec y).perm.q (C y) (G y)) →
    (∀ y z, y ∈ l → z ∈ l → y ≠ z → ∀ b, G y b → G z b → ∃ o, R b = some (.shr, o)) →
    ∃ D, DL Δ R (l.filterMap fun y => ownOf (C y)) D ∧ ∀ b, D b → ∃ y, y ∈ l ∧ G y b := by
  intro l; induction l with
  | nil => intro _ _ _; exact ⟨_, .nil, fun _ h => h.elim⟩
  | cons y l ih =>
    intro hn hv hs
    obtain ⟨hn1, hn2⟩ := List.nodup_cons.1 hn
    obtain ⟨D, h1, h2⟩ := ih hn2 (fun z hz => hv z (.tail _ hz))
      (fun z w hz hw => hs z w (.tail _ hz) (.tail _ hw))
    cases ho : ownOf (C y) with
    | none =>
      refine ⟨D, by simpa [List.filterMap_cons, ho] using h1, fun b hb => ?_⟩
      obtain ⟨z, hz, h3⟩ := h2 b hb; exact ⟨z, .tail _ hz, h3⟩
    | some a =>
      have h3 := hv y (.head _)
      have h4 := ownOf_some.1 ho
      obtain ⟨a', o, h5⟩ := h3.base
      have h6 := h5.isOwn.2 (by have := h5.addr; rw [h4] at this ⊢; simpa [Bind.addr] using this)
      rw [h6, h4] at h3
      have h8 := DL.cons h3 h1 (fun b hb hd => by
        obtain ⟨z, hz, h7⟩ := h2 b hd
        exact hs y z (.head _) (.tail _ hz) (fun e => hn1 (e ▸ hz)) b hb h7)
      refine ⟨_, by simp only [List.filterMap_cons, ho]; exact h8, ?_⟩
      · rintro b (hb | hb)
        · exact ⟨y, .head _, hb⟩
        · obtain ⟨z, hz, h7⟩ := h2 b hb; exact ⟨z, .tail _ hz, h7⟩

/-- dropping a name -/
theorem wtDrop {ρ Γ E R x u a P} (h : SOK Δ ρ Γ E R) (hx : Γ x = some u) (hp : u.perm = .own)
    (ha : (E x).addr = some a)
    (hP : ∀ R', Pers R R' → Post Δ ρ (up Γ x none) none .gone (up E x .gone) R' →
      P .gone (up E x .gone) R') : WT Δ R (.drp [a] .gone (up E x .gone)) P := by
  obtain ⟨⟨F, h⟩, _⟩ := h
  have hE : E x = .own a := by
    obtain ⟨a', o, h1⟩ := (h.val (some x) u hx).base
    have h2 := h1.isOwn.1 hp; simp only [ext] at h2; rw [h2] at ha ⊢; simpa [Bind.addr] using ha
  obtain ⟨R1, R2, hR, hc, s1, s2⟩ := h.split (fun i => i = some x)
    (fun i hi => ⟨u, by subst hi; exact hx⟩)
  have h1 := s1 (fun i => if i = some x then some u else none) (fun i => if i = some x then E x else .gone)
    (by intro i e hi; by_cases e1 : i = some x
        · subst e1; simp at hi; exact ⟨rfl, hi ▸ hx⟩
        · simp [e1] at hi)
    (by intro i a hi; by_cases e1 : i = some x
        · subst e1; simp at hi; exact ⟨rfl, hi⟩
        · simp [e1] at hi)
    (by rintro i rfl; simp; rfl)
  have h2 : SOK Δ ρ (up Γ x none) (up E x .gone) R2 := ⟨⟨F, s2 _ _
    (by intro i e hi; cases i with
        | none => simp [ext] at hi
        | some y => by_cases e1 : y = x
                    · subst e1; simp [ext, up] at hi
                    · simp only [ext, up, if_neg e1] at hi ⊢; exact ⟨hi, trivial, by simp [e1]⟩)
    (by intro i a hi; cases i with
        | none => simp [ext] at hi
        | some y => by_cases e1 : y = x
                    · subst e1; simp [ext, up] at hi
                    · simp only [ext, up, if_neg e1] at hi ⊢; exact ⟨by simp [e1], hi⟩)⟩, fun _ => rfl⟩
  have h3 := h1.val (some x) u (by simp)
  simp only [if_true, hE, hp] at h3
  refine .drp hR.symm hc (.cons h3 .nil (fun _ _ h => h.elim)) h2.held (fun R1' h4 h5 => ?_)
  exact hP _ (hR ▸ h4.jn h5) (h2.inr h5)

theorem rest_empty (R R' : Res) : rest (fun _ => False) R R' = R' := by funext a; simp [rest]

/-- calling a closure without using it up -/
theorem lendCall {R ty p q b F c k caps C body} (h : VOK Δ R ty p q b F) (hb : b.addr = some c)
    (ho : ∃ q', R c = some (q', .clo k caps C body))
    (h1 : k ≠ .once) (h2 : k = .mut → q ≠ .shr) :
    ∃ (ec : Var → Ent) (Rl R1 R2 : Res) (S : Addr → Prop), Low R Rl S ∧ Rl = jn R1 R2 ∧ Compat R1 R2 ∧
      SOK Δ (fun _ _ => False) (viewCtx k caps ec) (lendEnv caps C) R1 ∧
      (∃ Γ', chk strict Δ body (viewCtx k caps ec) = some (none, Γ')) ∧
      R2 c = some (q, .clo k caps C body) ∧
      (∀ a o, R a = some (.own, o) → S a ∨ R2 a = some (.own, o)) ∧
      ∀ R1', Pers R1 R1' → Compat R1' R2 → ∀ a, R a ≠ none → rest S R (jn R1' R2) a = R a := by
  classical
  have base : ∀ {a o}, Base R p q b F a o → a = c ∧ o = .clo k caps C body := by
    intro a o h; have h3 := h.addr; rw [hb] at h3; simp at h3; subst h3
    obtain ⟨q', h4⟩ := ho; rw [h.res] at h4; simp at h4; exact ⟨rfl, h4.2⟩
  cases h with
  | dat h _ => have := (base h).2; simp at this
  | fut h _ => have := (base h).2; simp at this
  | clo ec G h k2 k3 k4 k5 k6 k7 k8 k9 k10 =>
    obtain ⟨rfl, e⟩ := base h; simp at e; obtain ⟨rfl, rfl, rfl, rfl⟩ := e
    rename_i a0 k k' cp bor caps C body
    -- the captures whose places are lent on for a look only
    let L : Var → Prop := fun y => k = .look ∨ (ec y).perm = .own
    let S : Addr → Prop := fun a => ∃ y, y ∈ caps ∧ L y ∧ G y a ∧ ¬ ∃ o, R a = some (.shr, o)
    let U : Addr → Prop := fun a => ∃ y, y ∈ caps ∧ G y a
    let Rl : Res := fun a => if S a then (R a).map fun p => (.shr, p.2) else R a
    have some' : ∀ y, y ∈ caps → ∀ a, G y a → ∃ q o, R a = some (q, o) := fun y hy => (k3 y hy).inR
    have hL : Low R Rl S := by
      refine ⟨fun a hs => by simp only [Rl, if_neg hs], fun a hs => ?_⟩
      have hs' := hs
      obtain ⟨y, hy, _, hg, hn⟩ := hs
      obtain ⟨q', o, h3⟩ := some' y hy a hg
      exact ⟨q', .shr, o, h3, fun e => hn ⟨o, by rw [h3, e]⟩, .inr rfl, by simp only [Rl, if_pos hs', h3]; rfl⟩
    have shrSame : ∀ a o, R a = some (.shr, o) → Rl a = some (.shr, o) := by
      intro a o h3; rw [hL.1 a, h3]; rintro ⟨_, _, _, _, hn⟩; exact hn ⟨o, h3⟩
    have cU : ¬ U a0 := by rintro ⟨y, hy, hg⟩; exact (k4 y hy _ hg).2 rfl
    have cS : ¬ S a0 := by rintro ⟨y, hy, _, hg, _⟩; exact cU ⟨y, hy, hg⟩
    -- each capture, as the body sees it
    have view : ∀ y, y ∈ caps → ∃ Fy, (∀ a, Fy a → G y a ∨ ∃ o, Rl a = some (.shr, o)) ∧
        (∀ a, Fy a → U a) ∧
        VOK Δ Rl (viewEnt k (ec y)).ty (viewEnt k (ec y)).perm (viewEnt k (ec y)).perm.q
          (lendEnv caps C y) Fy := by
      intro y hy
      obtain ⟨a1, o1, hb1⟩ := (k3 y hy).base
      have tk : ∀ t, t ∈ (C y).toks → Rl t = some (.shr, .tok) := fun t ht =>
        shrSame _ _ (hb1.toks t ht).2
      have env : lendEnv caps C y = .bor a1 (C y).toks := by
        have h3 := hb1.addr
        simp only [lendEnv, if_pos hy]; cases hc : C y <;> rw [hc] at h3 <;> simp_all [Bind.addr, Bind.toks]
      rw [env]
      have fin : ∀ {q' p'}, p' ≠ .own → VOK Δ Rl (ec y).ty (ec y).perm q' (C y) (G y) →
          VOK Δ Rl (ec y).ty p' q' (.bor a1 (C y).toks) (fun c => G y c ∨ c ∈ (C y).toks) :=
        fun hp hv => hv.rebind hp hb1.addr (fun _ h => h) tk
      refine ⟨fun c => G y c ∨ c ∈ (C y).toks, fun a ha => ha.imp id (fun h => ⟨_, tk a h⟩),
        fun a ha => ⟨y, hy, ha.elim id (fun h => (hb1.toks a h).1)⟩, ?_⟩
      by_cases hl : L y
      · have h3 : VOK Δ Rl (ec y).ty (ec y).perm .shr (C y) (G y) := by
          refine (k3 y hy).lower (some .shr) (fun a q' o ha hr => ?_)
          by_cases h4 : ∃ o, R a = some (.shr, o)
          · obtain ⟨o', h4⟩ := h4; rw [shrSame a o' h4]; rw [h4] at hr; simp at hr; simp [hr.2]; rfl
          · have : S a := ⟨y, hy, hl, ha, h4⟩
            simp only [Rl, if_pos this, hr]; rfl
        have h4 : (viewEnt k (ec y)).perm = .shr := by
          cases k with
          | once => exact absurd rfl h1
          | look => rfl
          | «mut» =>
            rcases hl with h | h
            · simp at h
            · simp [viewEnt, h]
        have h5 : (viewEnt k (ec y)).ty = (ec y).ty := by cases k <;> rfl
        rw [h4, h5]; exact fin (by simp) h3
      · have hk : k = .mut := by
          cases k with
          | once => exact absurd rfl h1
          | look => exact absurd (Or.inl rfl) hl
          | «mut» => rfl
        subst hk
        have hp : (ec y).perm ≠ .own := fun h => hl (.inr h)
        have h4 : (viewEnt .mut (ec y)).perm = (ec y).perm := by simp [viewEnt, hp]
        have hq := h2 rfl
        have h6 : sub q (ec y).perm = (ec y).perm.q := by
          cases hh : (ec y).perm <;> simp [hh] at hp <;> cases q <;> simp [sub, Perm.q] at hq ⊢
        rw [h4]; refine fin hp ?_
        have h7 := k3 y hy; rw [h6] at h7
        refine h7.congr (fun a ha => hL.1 a ?_)
        rintro ⟨z, hz, hlz, hgz, hn⟩
        by_cases e : y = z
        · subst e; exact hl hlz
        · exact hn (k5 y z hy hz e a ha hgz)
    have sepl : ∀ y z, y ∈ caps → z ∈ caps → y ≠ z → ∀ a, G y a → G z a → ∃ o, Rl a = some (.shr, o) := by
      intro y z hy hz hne a ha hb'; obtain ⟨o, h3⟩ := k5 y z hy hz hne a ha hb'; exact ⟨o, shrSame a o h3⟩
    have view' : ∀ y, ∃ Fy : Addr → Prop, y ∈ caps → (∀ a, Fy a → G y a ∨ ∃ o, Rl a = some (.shr, o)) ∧
        (∀ a, Fy a → U a) ∧
        VOK Δ Rl (viewEnt k (ec y)).ty (viewEnt k (ec y)).perm (viewEnt k (ec y)).perm.q
          (lendEnv caps C y) Fy := by
      intro y; by_cases hy : y ∈ caps
      · obtain ⟨Fy, h3⟩ := view y hy; exact ⟨Fy, fun _ => h3⟩
      · exact ⟨fun _ => False, fun h => absurd h hy⟩
    obtain ⟨FF, hFF⟩ := Classical.axiomOfChoice view'
    have p1 : ∀ a, U a → part1 Rl U a = Rl a := by intro a ha; simp only [part1, if_pos ha]
    have p2 : ∀ a, (U a → ∃ o, Rl a = some (.shr, o)) → part2 Rl U a = Rl a := by
      intro a ha; simp only [part2]; rw [if_neg]; rintro ⟨h3, h4⟩; exact h4 (ha h3)
    refine ⟨ec, Rl, part1 Rl U, part2 Rl U, S, hL, (part_jn _ _).symm, part_compat _ _, ?_, k7, ?_, ?_, ?_⟩
    · have noown : ∀ y a, lendEnv caps C y ≠ .own a := by
        intro y a; simp only [lendEnv]; split
        · cases C y <;> simp
        · simp
      refine ⟨⟨fun i => match i with | none => fun _ => False | some y => FF y, ?_, ?_, ?_, ?_, ?_⟩, fun _ => rfl⟩
      · intro i a hi; cases i with
        | none => simp [ext] at hi
        | some y => exact absurd hi (noown y a)
      · intro i j a hi; cases i with
        | none => simp [ext] at hi
        | some y => exact absurd hi (noown y a)
      · intro i e hi; cases i with
        | none => simp [ext] at hi
        | some y =>
          simp only [ext, viewCtx] at hi; split at hi
          · rename_i hy; simp at hi; subst hi
            obtain ⟨h3, h4, h5⟩ := hFF y hy
            exact h5.congr (fun a ha => p1 a (h4 a ha))
          · simp at hi
      · intro i j e e' hne hi hj a ha hb'; cases i with
        | none => simp [ext] at hi
        | some y => cases j with
          | none => simp [ext] at hj
          | some z =>
            simp only [ext, viewCtx] at hi hj; split at hi <;> split at hj <;> simp at hi hj
            rename_i hy hz
            obtain ⟨h3, h4, h5⟩ := hFF y hy
            obtain ⟨h3', h4', h5'⟩ := hFF z hz
            rw [p1 a (h4 a ha)]
            rcases h3 a ha with h6 | h6
            · rcases h3' a hb' with h7 | h7
              · exact sepl y z hy hz (fun e => hne (by rw [e])) a h6 h7
              · exact h7
            · exact h6
      · intro i e z a _ _ _ h; exact h.elim
    · rw [p2 a0 (fun h => absurd h cU), hL.1 a0 cS, h.res]
    · intro a o h3
      by_cases hs : S a
      · exact .inl hs
      · right; rw [p2 a, hL.1 a hs, h3]
        rintro ⟨y, hy, hg⟩; exact absurd ((k3 y hy).top a o hg h3).1 sub_own
    · intro R1' hp hc' a hn
      by_cases hs : S a
      · rw [rest_in hs]
      · rw [rest_out hs]
        by_cases hu : U a ∧ ¬ ∃ o, Rl a = some (.shr, o)
        · obtain ⟨y, hy, hg⟩ := hu.1
          have hh := hL.1 a hs
          have hnl : ¬ L y := fun hl => hs ⟨y, hy, hl, hg, by rw [← hh]; exact hu.2⟩
          have hk : k = .mut := by
            cases k with
            | once => exact absurd rfl h1
            | look => exact absurd (Or.inl rfl) hnl
            | «mut» => rfl
          have hp' : (ec y).perm ≠ .own := fun h => hnl (.inr h)
          have hq := h2 hk
          obtain ⟨q', o, h6, h7⟩ := (k3 y hy).lent (by
            cases hh : (ec y).perm <;> simp [hh] at hp' <;> cases q <;> simp [sub] at hq ⊢) a hg
          rw [h6]; exact jn_l (hp a q' o (by rw [p1 a hu.1, hh, h6]) h7)
        · have h3 : part2 Rl U a = R a := by
            rw [← hL.1 a hs]; simp only [part2, if_neg hu]
          cases hr : R a with
          | none => exact absurd hr hn
          | some p => exact jn_r hc' (by rw [h3, hr])

/-! ### Copying -/

def OK' (q : Q) : Prop := q = .own ∨ q = .kept

/-- what copying promises about one job -/
def CpOK (Δ : List FnDef) (N : Nat) (H : Heap) (N' : Nat) (H' : Heap) : Job → Prop
  | .one b b' => ∀ (R Rf : Res) ty p q F, VOK Δ R ty p q b F → cpTy strict ty = true →
      Compat R Rf → HOK N H (jn R Rf) →
      ∃ R' F', Compat R' Rf ∧ HOK N' H' (jn R' Rf) ∧ Guar H H' R ∧ (∀ a, R a ≠ none → R' a = R a) ∧
        (∀ a, R' a ≠ none → R a = none → H a = none) ∧ VOK Δ R' ty .own .own b' F' ∧
        ∀ a, F' a → (H a = none ∧ ∃ q o, R' a = some (q, o) ∧ OK' q) ∨ (F a ∧ ∃ o, R a = some (.shr, o))
  | .many xs C C' => ∀ (R Rf : Res) (ec : Var → Ent) (G : Var → Addr → Prop) q, xs.Nodup →
      (∀ y, y ∈ xs → VOK Δ R (ec y).ty (ec y).perm (sub q (ec y).perm) (C y) (G y)) →
      (∀ y, y ∈ xs → ((ec y).perm = .own ∧ cpTy strict (ec y).ty = true) ∨ (ec y).perm = .shr) →
      Compat R Rf → HOK N H (jn R Rf) →
      ∃ (R' : Res) (G' : Var → Addr → Prop), Compat R' Rf ∧ HOK N' H' (jn R' Rf) ∧ Guar H H' R ∧
        (∀ a, R a ≠ none → R' a = R a) ∧
        (∀ a, R' a ≠ none → R a = none → H a = none) ∧
        (∀ y, y ∈ xs → VOK Δ R' (ec y).ty (ec y).perm (ec y).perm.q (C' y) (G' y) ∧
          ∀ a, G' y a → (H a = none ∧ ∃ q o, R' a = some (q, o) ∧ OK' q) ∨
            (G y a ∧ ∃ o, R a = some (.shr, o))) ∧
        ∀ y z, y ∈ xs → z ∈ xs → y ≠ z → ∀ a, G' y a → G' z a → ∃ o, R' a = some (.shr, o)

theorem Cp.grows {N H j N' H'} (h : Cp N H j N' H') : N ≤ N' ∧ ((∀ a, N ≤ a → H a = none) →
    (∀ a, N' ≤ a → H' a = none) ∧ ∀ a, H a ≠ none → H' a ≠ none) := by
  have leaf : ∀ {N : Nat} {H : Heap} {o}, N ≤ N + 1 ∧ ((∀ a, N ≤ a → H a = none) →
    (∀ a, N + 1 ≤ a → up H N (some (.mk0 o)) a = none) ∧ ∀ a, H a ≠ none → up H N (some (.mk0 o)) a ≠ none) := by
    intro N H o; refine ⟨Nat.le_succ _, fun hd => ⟨fun a ha => ?_, fun a ha => ?_⟩⟩
    · rw [up_ne _ _ (Nat.ne_of_gt ha)]; exact hd a (Nat.le_of_lt ha)
    · rw [up_ne]; exact ha; intro e; subst e; exact ha (hd _ (Nat.le_refl _))
  induction h with
  | dat => exact leaf
  | fut => exact leaf
  | clo _ _ _ _ ih =>
    refine ⟨Nat.le_succ_of_le ih.1, fun hd => ?_⟩
    obtain ⟨h1, h2⟩ := ih.2 hd
    exact ⟨(leaf.2 h1).1, fun a ha => (leaf.2 h1).2 a (h2 a ha)⟩
  | nil => exact ⟨Nat.le_refl _, fun h => ⟨h, fun _ h => h⟩⟩
  | own _ _ _ ih1 ih2 =>
    refine ⟨Nat.le_trans ih1.1 ih2.1, fun hd => ?_⟩
    obtain ⟨h1, h2⟩ := ih1.2 hd
    obtain ⟨h3, h4⟩ := ih2.2 h1
    exact ⟨h3, fun a ha => h4 a (h2 a ha)⟩
  | bor _ _ ih => exact ih

theorem Pers.of_grow {R R' : Res} (h : ∀ a, R a ≠ none → R' a = R a) : Pers R R' :=
  fun a q o ha _ => by rw [h a (by simp [ha]), ha]

theorem guar_trans {N H H1 H2 R R1 Rf} (hH : HOK N H (jn R Rf)) (h1 : Guar H H1 R)
    (h2 : Guar H1 H2 R1) (hg : ∀ a, R a ≠ none → R1 a = R a)
    (hf : ∀ a, R1 a ≠ none → R a = none → H a = none) (hm : ∀ a, H a ≠ none → H1 a ≠ none) :
    Guar H H2 R := by
  intro p v hp
  rcases h2 p v hp with h | ⟨o, h⟩ | h
  · exact h1 p v h
  · by_cases e : R v = none
    · exact .inr (.inr (hf v (by simp [h]) e))
    · rw [hg v e] at h; exact .inr (.inl ⟨o, h⟩)
  · right; right; by_cases e : H v = none
    · exact e
    · exact absurd h (hm v e)

theorem Cp.ok {N H j N' H'} (h : Cp N H j N' H') : CpOK Δ N H N' H' j := by
  have leaf : ∀ {N : Nat} {H : Heap} {R Rf : Res} {o}, Compat R Rf → HOK N H (jn R Rf) →
      (∀ k caps C body, o ≠ .clo k caps C body) → (∀ f, o ≠ .fut f) →
      let R' := up R N (some (.own, o))
      Compat R' Rf ∧ HOK (N+1) (up H N (some (.mk0 o))) (jn R' Rf) ∧ Guar H (up H N (some (.mk0 o))) R ∧
        (∀ a, R a ≠ none → R' a = R a) ∧ (∀ a, R' a ≠ none → R a = none → H a = none) := by
    intro N H R Rf o hc hH h1 h2 R'
    have hn := (fresh_none hH).1
    obtain ⟨a1, a2, a3, a4⟩ := allocR (R' := R') (o := o) hc hH (fun f hf => absurd hf (h2 f))
      (up_same _ _ _) (fun a e => .inl (up_ne _ _ e))
      (fun y v hv => by obtain ⟨_, _, _, _, h3, _⟩ := hv; exact absurd h3 (h1 _ _ _ _))
      (fun y y' v hv => by obtain ⟨_, _, _, _, h3, _⟩ := hv; exact absurd h3 (h1 _ _ _ _))
    refine ⟨a1, a2, a4, fun a ha => up_ne _ _ (by intro e; subst e; exact ha hn), fun a ha hb => ?_⟩
    by_cases e : a = N
    · subst e; exact hH.dom _ (Nat.le_refl _)
    · simp only [R', up_ne _ _ e] at ha; exact absurd hb ha
  induction h with
  | @dat N H b a c hb ha ho =>
    intro R Rf ty p q F hv hcp hc hH
    have hn := (fresh_none hH).1
    obtain ⟨a1, a2, a3, a4, a5⟩ := leaf (o := .dat) hc hH (by simp) (by simp)
    refine ⟨_, fun a => a = N, a1, a2, a3, a4, a5, ?_, ?_⟩
    · cases hv with
      | dat _ _ => exact .dat ⟨rfl, by simp, by simp [Bind.toks], rfl, up_same _ _ _⟩ (fun a h => .inl h)
      | fut _ _ => simp [cpTy, strict] at hcp
      | clo ec G h1 =>
        obtain ⟨c', h3, h4, _⟩ := hH.res _ _ _ (jn_l h1.res)
        rw [h1.addr] at hb; simp at hb; subst hb; rw [ha] at h3; simp at h3; subst h3; simp_all
    · rintro a rfl; exact .inl ⟨hH.dom _ (Nat.le_refl _), _, _, up_same _ _ _, .inl rfl⟩
  | @fut N H b a c f hb ha ho =>
    intro R Rf ty p q F hv hcp hc hH
    cases hv with
    | dat h1 _ =>
      obtain ⟨c', h3, h4, _⟩ := hH.res _ _ _ (jn_l h1.res)
      rw [h1.addr] at hb; simp at hb; subst hb; rw [ha] at h3; simp at h3; subst h3; simp_all
    | fut _ _ => simp [cpTy, strict] at hcp
    | clo ec G h1 =>
      obtain ⟨c', h3, h4, _⟩ := hH.res _ _ _ (jn_l h1.res)
      rw [h1.addr] at hb; simp at hb; subst hb; rw [ha] at h3; simp at h3; subst h3; simp_all
  | @clo N H b a c k caps C body C' N' H' hb ha ho hcp ih =>
    intro R Rf ty p q F hv hcy hc hH
    cases hv with
    | dat h1 _ =>
      obtain ⟨c', h3, h4, _⟩ := hH.res _ _ _ (jn_l h1.res)
      rw [h1.addr] at hb; simp at hb; subst hb; rw [ha] at h3; simp at h3; subst h3; simp_all
    | fut h1 _ =>
      obtain ⟨c', h3, h4, _⟩ := hH.res _ _ _ (jn_l h1.res)
      rw [h1.addr] at hb; simp at hb; subst hb; rw [ha] at h3; simp at h3; subst h3; simp_all
    | clo ec G h1 k2 k3 k4 k5 k6 k7 k8 k9 k10 =>
      obtain ⟨c', h3, h4, _⟩ := hH.res _ _ _ (jn_l h1.res)
      rw [h1.addr] at hb; simp at hb; subst hb; rw [ha] at h3; simp at h3; subst h3
      rw [ho] at h4; simp at h4; obtain ⟨rfl, rfl, rfl, rfl⟩ := h4
      simp only [cpTy, strict, Bool.not_true, Bool.false_and, Bool.or_false] at hcy
      obtain ⟨R1, G', b1, b2, b3, b4, b5, b6, b7⟩ := ih R Rf ec G q k6 k3 (k9 hcy) hc hH
      obtain ⟨R2, c1, c2, c3, c4, c5, c6, c7⟩ := mkClo b1 b2 k6 (fun y hy => (b6 y hy).1) b7 k7 k8 k9 k10
      have hgr := hcp.grows
      have hN' : H N' = none := by
        by_cases e : H N' = none
        · exact e
        · exact absurd ((hgr.2 hH.dom).1 _ (Nat.le_refl _)) ((hgr.2 hH.dom).2 _ e)
      have hsame : ∀ a, R a ≠ none → R2 a = R a := by
        intro a ha
        have hne : a ≠ N' := by
          intro e; subst e
          cases hr : R a with
          | none => exact ha hr
          | some p' => obtain ⟨_, h5, _⟩ := hH.res a p'.1 p'.2 (jn_l hr); simp [hN'] at h5
        rw [← b4 a ha]; refine c6 a hne (fun y hy h5 => ?_)
        obtain ⟨a', o', h6⟩ := (b6 y hy).1.base
        have h7 := h6.addr; rw [h5] at h7; simp [Bind.addr] at h7; subst h7
        have h8 := h6.isOwn.2 h5
        rcases (b6 y hy).2 a h6.mem with ⟨h9, _⟩ | ⟨_, o, h9⟩
        · cases hr : R a with
          | none => exact ha hr
          | some p' => obtain ⟨_, h5, _⟩ := hH.res a p'.1 p'.2 (jn_l hr); simp [h9] at h5
        · have h10 := h6.res; rw [b4 a ha, h9, h8] at h10; simp [Perm.q] at h10
      refine ⟨R2, _, c2, c3, guar_trans hH b3 c5 b4 b5 (hgr.2 hH.dom).2, hsame, ?_, c1, ?_⟩
      · intro a h5 h6
        by_cases e : a = N'
        · subst e; exact hN'
        · refine b5 a (fun h7 => h5 ?_) h6
          rw [c6 a e, h7]; intro y hy h8
          obtain ⟨a', o', h9⟩ := (b6 y hy).1.base
          have h10 := h9.addr; rw [h8] at h10; simp [Bind.addr] at h10; subst h10
          rw [h9.res] at h7; simp at h7
      · rintro a (rfl | ⟨y, hy, hg⟩)
        · obtain ⟨a', o', h9⟩ := c1.base
          have h10 := h9.addr; simp [Bind.addr] at h10; subst h10
          exact .inl ⟨hN', _, _, h9.res, .inl rfl⟩
        · rcases (b6 y hy).2 a hg with ⟨h5, q', o, h6, h7⟩ | ⟨h5, h6⟩
          · have e : a ≠ N' := by
              intro e; subst e; have := (fresh_none b2).1; simp [this] at h6
            obtain ⟨q2, h8, h9⟩ := c7 a q' o e h6 h7; exact .inl ⟨h5, q2, o, h8, h9⟩
          · exact .inr ⟨(k4 y hy a h5).1, h6⟩
  | nil =>
    intro R Rf ec G q _ _ _ hc hH
    exact ⟨R, G, hc, hH, .refl _ _, fun _ _ => rfl, fun a h h' => absurd h' h, by simp, by simp⟩
  | @own N H y ys C a b N1 H1 C' N2 H2 hy h1 h2 ih1 ih2 =>
    intro R Rf ec G q hn hv hcy hc hH
    obtain ⟨hn1, hn2⟩ := List.nodup_cons.1 hn
    have hvy := hv y (.head _)
    have hp : (ec y).perm = .own := by
      obtain ⟨a', o, h3⟩ := hvy.base; have := h3.addr; rw [hy] at this; simp [Bind.addr] at this
      subst this; exact h3.isOwn.2 hy
    have hcp : cpTy strict (ec y).ty = true := by
      rcases hcy y (.head _) with h | h
      · exact h.2
      · rw [hp] at h; simp at h
    rw [hy] at hvy
    obtain ⟨R1, F1, b1, b2, b3, b4, b5, b6, b7⟩ := ih1 R Rf _ _ _ _ hvy hcp hc hH
    have ne' : ∀ z, z ∈ ys → z ≠ y := fun z hz e => hn1 (e ▸ hz)
    have res' : ∀ a, R a ≠ none → H a ≠ none := by
      intro a ha; cases hr : R a with
      | none => exact absurd hr ha
      | some p' => obtain ⟨_, h5, _⟩ := hH.res a p'.1 p'.2 (jn_l hr); simp [h5]
    have inR' : ∀ {R : Res} {ty p q b F}, VOK Δ R ty p q b F → ∀ a, F a → R a ≠ none := by
      intro R ty p q b F h a ha; obtain ⟨_, _, h3⟩ := h.inR a ha; simp [h3]
    obtain ⟨R2, G2, c1, c2, c3, c4, c5, c6, c7⟩ := ih2 R1 Rf ec G q hn2
      (fun z hz => (hv z (.tail _ hz)).congr (fun a ha => b4 a (inR' (hv z (.tail _ hz)) a ha)))
      (fun z hz => hcy z (.tail _ hz)) b1 b2
    have hgr := h1.grows.2 hH.dom
    have shr' : ∀ a o, R a = some (.shr, o) → R2 a = some (.shr, o) := by
      intro a o h
      have e1 := b4 a (by simp [h]); rw [c4 a (by rw [e1]; simp [h]), e1, h]
    have cross : ∀ z, z ∈ ys → ∀ a, F1 a → G2 z a → ∃ o, R2 a = some (.shr, o) := by
      intro z hz a hf hg
      rcases b7 a hf with ⟨h3, _⟩ | ⟨_, o, h3⟩
      · rcases (c6 z hz).2 a hg with ⟨h4, _⟩ | ⟨h4, _⟩
        · obtain ⟨_, _, h5⟩ := b6.inR a hf
          obtain ⟨_, h6, _⟩ := b2.res _ _ _ (jn_l h5); simp [h4] at h6
        · exact absurd h3 (res' a (inR' (hv z (.tail _ hz)) a h4))
      · exact ⟨o, shr' a o h3⟩
    refine ⟨R2, up G2 y F1, c1, c2, guar_trans hH b3 c3 b4 b5 hgr.2, ?_, ?_, ?_, ?_⟩
    · intro a ha; rw [c4 a (by rw [b4 a ha]; exact ha), b4 a ha]
    · intro a h3 h4
      by_cases e : R1 a = none
      · have := c5 a h3 e; by_cases e2 : H a = none
        · exact e2
        · exact absurd this (hgr.2 a e2)
      · exact b5 a e h4
    · intro z hz
      by_cases e : z = y
      · subst e; rw [up_same, up_same, hp]
        refine ⟨b6.congr (fun a ha => c4 a (inR' b6 a ha)), fun a ha => ?_⟩
        rcases b7 a ha with ⟨h3, q', o, h4, h5⟩ | h3
        · exact .inl ⟨h3, q', o, by rw [c4 a (by simp [h4]), h4], h5⟩
        · exact .inr h3
      · have hz' : z ∈ ys := (List.mem_cons.1 hz).resolve_left e
        rw [up_ne _ _ e, up_ne _ _ e]
        refine ⟨(c6 z hz').1, fun a ha => ?_⟩
        rcases (c6 z hz').2 a ha with ⟨h3, h4⟩ | ⟨h3, o, h4⟩
        · left; refine ⟨?_, h4⟩
          by_cases e2 : H a = none
          · exact e2
          · exact absurd h3 (hgr.2 a e2)
        · rw [b4 a (inR' (hv z hz) a h3)] at h4; exact .inr ⟨h3, o, h4⟩
    · intro z w hz hw hne a ha hb
      by_cases e : z = y <;> by_cases e' : w = y
      · exact absurd (e.trans e'.symm) hne
      · subst e; rw [up_same] at ha; rw [up_ne _ _ e'] at hb
        exact cross w ((List.mem_cons.1 hw).resolve_left e') a ha hb
      · subst e'; rw [up_same] at hb; rw [up_ne _ _ e] at ha
        exact cross z ((List.mem_cons.1 hz).resolve_left e) a hb ha
      · rw [up_ne _ _ e] at ha; rw [up_ne _ _ e'] at hb
        exact c7 z w ((List.mem_cons.1 hz).resolve_left e) ((List.mem_cons.1 hw).resolve_left e') hne a ha hb
  | @bor N H y ys C a ls C' N2 H2 hy h2 ih2 =>
    intro R Rf ec G q hn hv hcy hc hH
    obtain ⟨hn1, hn2⟩ := List.nodup_cons.1 hn
    have hvy := hv y (.head _)
    have hp : (ec y).perm = .shr := by
      rcases hcy y (.head _) with h | h
      · obtain ⟨a', o, h3⟩ := hvy.base; have := h3.isOwn.1 h.1; rw [hy] at this; simp at this
      · exact h
    have hs := hvy.shr (by rw [hp]; cases q <;> rfl)
    obtain ⟨R2, G2, c1, c2, c3, c4, c5, c6, c7⟩ := ih2 R Rf ec G q hn2
      (fun z hz => hv z (.tail _ hz)) (fun z hz => hcy z (.tail _ hz)) hc hH
    have shr' : ∀ a o, R a = some (.shr, o) → R2 a = some (.shr, o) := by
      intro a o h; rw [c4 a (by simp [h]), h]
    refine ⟨R2, up G2 y (G y), c1, c2, c3, c4, c5, ?_, ?_⟩
    · intro z hz
      by_cases e : z = y
      · subst e; rw [up_same, up_same]
        have h3 : sub q (ec z).perm = (ec z).perm.q := by rw [hp]; cases q <;> rfl
        rw [h3] at hvy
        exact ⟨hvy.congr (fun a ha => c4 a (by obtain ⟨o, h⟩ := hs a ha; simp [h])), fun a ha => .inr ⟨ha, hs a ha⟩⟩
      · rw [up_ne _ _ e, up_ne _ _ e]; exact c6 z ((List.mem_cons.1 hz).resolve_left e)
    · intro z w hz hw hne a ha hb
      by_cases e : z = y <;> by_cases e' : w = y
      · exact absurd (e.trans e'.symm) hne
      · subst e; rw [up_same] at ha; obtain ⟨o, h⟩ := hs a ha; exact ⟨o, shr' a o h⟩
      · subst e'; rw [up_same] at hb; obtain ⟨o, h⟩ := hs a hb; exact ⟨o, shr' a o h⟩
      · rw [up_ne _ _ e] at ha; rw [up_ne _ _ e'] at hb
        exact c7 z w ((List.mem_cons.1 hz).resolve_left e) ((List.mem_cons.1 hw).resolve_left e') hne a ha hb

/-! ### Giving names away -/

theorem restCtx_some {Γ : Ctx} {xs x e} (h : restCtx Γ xs x = some e) :
    Γ x = some e ∧ (x ∈ xs → e.perm = .shr) := by
  simp only [restCtx] at h; split at h
  · cases hx : Γ x with
    | none => simp [hx] at h
    | some e' => simp [hx] at h; exact ⟨by rw [h.2], fun _ => h.2 ▸ h.1⟩
  · rename_i h1; exact ⟨h, fun h2 => absurd h2 h1⟩

theorem restEnv_own {E : Env} {xs x a} (h : restEnv E xs x = .own a) : x ∉ xs ∧ E x = .own a := by
  simp only [restEnv] at h; split at h
  · split at h <;> simp_all
  · rename_i h1; exact ⟨h1, h⟩

theorem restEnv_eq {E : Env} {xs x} (h : ∀ a, E x ≠ .own a) : restEnv E xs x = E x := by
  by_cases hx : x ∈ xs
  · simp only [restEnv, if_pos hx, h]
  · simp only [restEnv, if_neg hx]

/-- one part takes the names `xs`, the other keeps the rest -/
theorem SOK.give {ρ Γ E R xs} (h : SOK Δ ρ Γ E R) (hx : ∀ x, x ∈ xs → ∃ e, Γ x = some e) :
    ∃ R1 R2, jn R1 R2 = R ∧ Compat R1 R2 ∧ SOK Δ ρ (restCtx Γ xs) (restEnv E xs) R2 ∧
      SOK Δ ρ (fun x => if x ∈ xs then Γ x else none) (capEnv xs E) R1 := by
  obtain ⟨⟨F, h⟩, _⟩ := h
  obtain ⟨R1, R2, hR, hc, s1, s2⟩ := h.split (fun i => ∃ x, i = some x ∧ x ∈ xs)
    (by rintro i ⟨x, rfl, hx'⟩; exact hx x hx')
  refine ⟨R1, R2, hR, hc, ⟨⟨F, s2 _ _ ?_ ?_⟩, fun _ => rfl⟩, ⟨⟨F, s1 _ _ ?_ ?_ ?_⟩, fun _ => rfl⟩⟩
  · intro i e hi; cases i with
    | none => simp [ext] at hi
    | some x =>
      obtain ⟨h1, h2⟩ := restCtx_some hi
      refine ⟨h1, ?_, fun ⟨y, e1, h3⟩ => h2 (by simp at e1; exact e1 ▸ h3)⟩
      by_cases h3 : x ∈ xs
      · refine restEnv_eq (fun a ha => ?_)
        obtain ⟨a', o, hb⟩ := (h.val (some x) e h1).base
        have h4 := hb.addr; simp only [ext] at h4; rw [ha] at h4; simp [Bind.addr] at h4; subst h4
        have := hb.isOwn.2 ha; rw [h2 h3] at this; simp at this
      · simp [ext, restEnv, h3]
  · intro i a hi; cases i with
    | none => simp [ext] at hi
    | some x => obtain ⟨h1, h2⟩ := restEnv_own hi
                exact ⟨by rintro ⟨y, e1, h3⟩; simp at e1; exact h1 (e1 ▸ h3), h2⟩
  · intro i e hi; cases i with
    | none => simp [ext] at hi
    | some x => simp only [ext] at hi ⊢; split at hi
                · rename_i h1; exact ⟨⟨x, rfl, h1⟩, hi⟩
                · simp at hi
  · intro i a hi; cases i with
    | none => simp [ext] at hi
    | some x => simp only [ext, capEnv] at hi ⊢; split at hi
                · rename_i h1; exact ⟨⟨x, rfl, h1⟩, hi⟩
                · simp at hi
  · rintro i ⟨x, rfl, h1⟩; simp [ext, capEnv, h1]

/-- a body starts with no loans of its own running -/
theorem SOK.fresh {ρ Γ E R Γ' E'} (h : SOK Δ ρ Γ E R) (g : Var → Option Var)
    (hE : ∀ j a, E' j = .own a → ∃ i, g j = some i ∧ E i = .own a)
    (hΓ : ∀ j e', Γ' j = some e' → ∃ i e, g j = some i ∧ Γ i = some e ∧ E' j = E i ∧
      Clo.fits strict e.ty e'.ty = true ∧ e.perm = e'.perm)
    (hg : ∀ j j' i, g j = some i → g j' = some i → j = j') :
    SOK Δ (fun _ _ => False) Γ' E' R := by
  obtain ⟨⟨F, h⟩, _⟩ := h
  refine ⟨h.reindex (fun j => match j with | none => none | some y => (g y).map some) ?_ ?_
    (fun _ _ h => h.elim) ?_, fun _ => rfl⟩
  · intro j a hj; cases j with
    | none => simp [ext] at hj
    | some y => obtain ⟨i, h1, h2⟩ := hE y a hj; exact ⟨some i, by simp [h1], h2⟩
  · intro j e' hj; cases j with
    | none => simp [ext] at hj
    | some y => obtain ⟨i, e, h1, h2, h3, h4, h5⟩ := hΓ y e' hj
                exact ⟨some i, e, by simp [h1], h2, h3, h4, h5, fun _ _ => .inr fun _ h => h⟩
  · intro j j' i hj hj'; left; cases j with
    | none => simp at hj
    | some y => cases j' with
      | none => simp at hj'
      | some y' =>
        simp at hj hj'; obtain ⟨a, h1, h2⟩ := hj; obtain ⟨b, h3, h4⟩ := hj'
        rw [← h2] at h4; simp at h4; subst h4; rw [hg y y' b h1 h3]

theorem wtRet {ρ Γ t v E R R' P} (h : Post Δ ρ Γ t v E R') (hp : Pers R R')
    (hP : ∀ v E' R', Pers R R' → Post Δ ρ Γ t v E' R' → P v E' R') : WT Δ R' (.ret v E) P :=
  .ret h.held (hP _ _ _ hp h)

theorem wtNil {ρ Γ t v E R R' P} (h : Post Δ ρ Γ t v E R') (hp : Pers R R')
    (hP : ∀ v E' R', Pers R R' → Post Δ ρ Γ t v E' R' → P v E' R') : WT Δ R' (.drp [] v E) P := by
  refine .drp (R1 := fun _ => none) (R2 := R') (by funext a; simp [jn]) (fun a => .inl rfl) .nil h.held ?_
  intro R1' _ hc
  refine hP _ _ _ (fun a q o ha hq => jn_r hc (hp a q o ha hq)) (h.inr hc)

/-! ### The loan of a name, and its cleanup -/

theorem low_perm {m : Mode} {p : Perm} (h : loanOk m p = true) : m.low p.q = m.perm.q := by
  cases m <;> cases p <;> simp [loanOk] at h <;> rfl

theorem wtLoan {N H R Rf ρ Γ E x u a m e d t Γ1 Γ2 P} (h : SOK Δ ρ Γ E R) (hc : Compat R Rf)
    (hH : HOK N H (jn R Rf)) (hx : Γ x = some u) (ha : (E x).addr = some a)
    (hm : loanOk m u.perm = true)
    (hk1 : chk strict Δ e (up Γ x (some ⟨u.ty, m.perm, x :: u.srcs, false⟩)) = some (t, Γ1))
    (ht : ∀ w, t = some w → x ∉ w.srcs)
    (hk2 : chk strict Δ d (up (purge x Γ1) x (some u)) = some (none, Γ2))
    (hP : ∀ v E' R', Pers R R' → Post Δ ρ Γ2 t v E' R' → P v E' R') :
    Sol Δ R Rf H (N+1) (up H N (some (.mk0 .tok)))
      (.fin (.ev (up E x (.bor a (N :: (E x).toks))) e) x (E x) N d) P := by
  classical
  obtain ⟨⟨F, h⟩, _⟩ := h
  have hNn := (fresh_none hH).1
  obtain ⟨g1, g2, g3, g4⟩ := allocR (R' := up R N (some (.own, .tok))) (o := .tok) hc hH (by simp)
      (up_same _ _ _) (fun a e => .inl (up_ne _ _ e))
      (fun y v hv => by obtain ⟨_, _, _, _, h3, _⟩ := hv; simp at h3)
      (fun y y' v hv => by obtain ⟨_, _, _, _, h3, _⟩ := hv; simp at h3)
  have hvx := h.val (some x) u hx
  have hb := hvx.base; obtain ⟨a0, o0, hb⟩ := hb
  have ea : a0 = a := by have := hb.addr; simp only [ext] at this; rw [ha] at this; simpa using this.symm
  subst ea
  have fN : ∀ i e', ext Γ none i = some e' → ∀ b, F i b → b ≠ N := by
    intro i e' hi b hb e; subst e; obtain ⟨_, _, h3⟩ := (h.val i e' hi).inR _ hb; simp [hNn] at h3
  let S : Addr → Prop := fun b => b = N ∨ (F (some x) b ∧ ¬ ∃ o, R b = some (.shr, o))
  let R1 : Res := up R N (some (.own, .tok))
  let Rin : Res := fun b => if b = N then some (.shr, .tok) else
    if F (some x) b then (R b).map fun p => (m.low p.1, p.2) else R b
  have rin1 : ∀ b, b ≠ N → ¬ F (some x) b → Rin b = R b := by intro b h1 h2; simp [Rin, h1, h2]
  have rin2 : ∀ b q o, F (some x) b → R b = some (q, o) → Rin b = some (m.low q, o) := by
    intro b q o h1 h2; simp [Rin, fN (some x) u hx b h1, h1, h2]
  have low_shr : m.low .shr = .shr := by cases m <;> rfl
  have rin3 : ∀ b o, R b = some (.shr, o) → Rin b = some (.shr, o) := by
    intro b o h1; by_cases h2 : F (some x) b
    · rw [rin2 b _ o h2 h1, low_shr]
    · rw [rin1 b _ h2, h1]; intro e; subst e; simp [hNn] at h1
  have hL : Low R1 Rin S := by
    refine ⟨fun b hs => ?_, fun b hs => ?_⟩
    · have e : b ≠ N := fun e => hs (.inl e)
      simp only [R1, up_ne _ _ e]
      by_cases h2 : F (some x) b
      · by_cases h3 : ∃ o, R b = some (.shr, o)
        · obtain ⟨o, h3⟩ := h3; rw [h3, rin3 b o h3]
        · exact absurd (.inr ⟨h2, h3⟩) hs
      · exact rin1 b e h2
    · rcases hs with rfl | ⟨h1, h2⟩
      · exact ⟨.own, .shr, .tok, up_same _ _ _, by simp, .inr rfl, by simp [Rin]⟩
      · obtain ⟨q, o, h3⟩ := hvx.inR b h1
        have hq : q ≠ .shr := fun e => h2 ⟨o, by rw [h3, e]⟩
        exact ⟨q, m.low q, o, by simp only [R1, up_ne _ _ (fN (some x) u hx b h1), h3], hq,
          by cases m <;> cases q <;> simp_all [Mode.low], rin2 b q o h1 h3⟩
  let ρ' : Var → Addr → Prop := fun z b => if z = x then ρ x b ∨ S b else ρ z b ∧ ¬ S b
  have xw : ∀ y e' b, y ≠ x → Γ y = some e' → F (some y) b → F (some x) b → ∃ o, R b = some (.shr, o) :=
    fun y e' b hne hy h1 h2 => h.sep (some y) (some x) e' u (by simpa using hne) hy hx b h1 h2
  have ySame : ∀ y e' b, y ≠ x → Γ y = some e' → F (some y) b → Rin b = R b := by
    intro y e' b hne hy h1
    by_cases h2 : F (some x) b
    · obtain ⟨o, h3⟩ := xw y e' b hne hy h1 h2; rw [h3, rin3 b o h3]
    · exact rin1 b (fN (some y) e' hy b h1) h2
  have ownE : ∀ y b, y ≠ x → E y = .own b → ¬ F (some x) b ∧ b ≠ N := by
    intro y b hne hy
    obtain ⟨o, h1⟩ := h.own1 (some y) b hy
    refine ⟨fun h2 => ?_, fun e => by subst e; simp [hNn] at h1⟩
    obtain ⟨h3, h4⟩ := hvx.top b o h2 h1
    have h5 := hb.isOwn.1 (Perm.q_own.1 h3)
    have h6 := hb.addr; rw [h4] at h6; simp at h6; subst h6
    have := h.own2 (some y) (some x) b hy h5; simp at this; exact hne this
  have inner : SOK Δ ρ' (up Γ x (some ⟨u.ty, m.perm, x :: u.srcs, false⟩))
      (up E x (.bor a0 (N :: (E x).toks))) Rin := by
    refine ⟨⟨fun i => match i with
      | none => fun _ => False
      | some y => if y = x then (fun b => F (some x) b ∨ b ∈ N :: (E x).toks) else F (some y),
      ?_, ?_, ?_, ?_, ?_⟩, fun _ => rfl⟩
    · intro i b hi; cases i with
      | none => simp [ext] at hi
      | some y =>
        by_cases e1 : y = x
        · subst e1; simp [ext, up_same] at hi
        · simp only [ext, up_ne _ _ e1] at hi
          obtain ⟨h1, h2⟩ := ownE y b e1 hi
          rw [rin1 b h2 h1]; exact h.own1 (some y) b hi
    · intro i j b hi hj; cases i with
      | none => simp [ext] at hi
      | some y => cases j with
        | none => simp [ext] at hj
        | some z =>
          by_cases e1 : y = x
          · subst e1; simp [ext, up_same] at hi
          · by_cases e2 : z = x
            · subst e2; simp [ext, up_same] at hj
            · simp only [ext, up_ne _ _ e1] at hi; simp only [ext, up_ne _ _ e2] at hj
              exact h.own2 (some y) (some z) b hi hj
    · intro i e' hi; cases i with
      | none => simp [ext] at hi
      | some y =>
        by_cases e1 : y = x
        · subst e1; simp only [ext, up_same, Option.some.injEq] at hi; subst hi
          simp only [ext, up_same, if_true]
          have h1 := hvx.lower (some m) (R' := Rin) (fun b q o h2 h3 => rin2 b q o h2 h3)
          have h2 : lw (some m) u.perm.q = m.perm.q := low_perm hm
          rw [h2] at h1
          refine h1.rebind (by cases m <;> simp [Mode.perm]) ha (fun t ht => .tail _ ht) (fun t ht => ?_)
          rcases List.mem_cons.1 ht with rfl | ht
          · simp [Rin]
          · exact rin3 t _ (hb.toks t ht).2
        · simp only [ext, up_ne _ _ e1, if_neg e1] at hi ⊢
          exact (h.val (some y) e' hi).congr (fun b h1 => ySame y e' b e1 hi h1)
    · have xs : ∀ z e' b, z ≠ x → Γ z = some e' → F (some z) b →
          (F (some x) b ∨ b ∈ N :: (E x).toks) → ∃ o, Rin b = some (.shr, o) := by
        intro z e' b hne hz h1 h2
        have h3 : F (some x) b := by
          rcases h2 with h2 | h2
          · exact h2
          · rcases List.mem_cons.1 h2 with rfl | h2
            · exact absurd rfl (fN (some z) e' hz _ h1)
            · exact (hb.toks b h2).1
        obtain ⟨o, h4⟩ := xw z e' b hne hz h1 h3; exact ⟨o, rin3 b o h4⟩
      intro i j e1 e2 hne hi hj b h1 h2; cases i with
      | none => simp [ext] at hi
      | some y => cases j with
        | none => simp [ext] at hj
        | some z =>
          by_cases ey : y = x <;> by_cases ez : z = x
          · exact absurd (by rw [ey, ez]) hne
          · subst ey; simp only [if_true] at h1; simp only [if_neg ez] at h2
            simp only [ext, up_ne _ _ ez] at hj; exact xs z e2 b ez hj h2 h1
          · subst ez; simp only [if_true] at h2; simp only [if_neg ey] at h1
            simp only [ext, up_ne _ _ ey] at hi; exact xs y e1 b ey hi h1 h2
          · simp only [if_neg ey] at h1; simp only [if_neg ez] at h2
            simp only [ext, up_ne _ _ ey] at hi; simp only [ext, up_ne _ _ ez] at hj
            obtain ⟨o, h3⟩ := h.sep _ _ e1 e2 hne hi hj b h1 h2; exact ⟨o, rin3 b o h3⟩
    · intro i e' z b hi hz h1 h2; cases i with
      | none => simp [ext] at hi
      | some y =>
        by_cases ey : y = x
        · subst ey; simp only [ext, up_same, Option.some.injEq] at hi; subst hi
          simp only [List.mem_cons, not_or] at hz
          simp only [ρ', if_neg hz.1] at h2
          simp only [if_true] at h1
          have h3 : F (some y) b := by
            rcases h1 with h1 | h1
            · exact h1
            · rcases List.mem_cons.1 h1 with rfl | h1
              · exact absurd (.inl rfl) h2.2
              · exact (hb.toks b h1).1
          obtain ⟨q, o, h4, h5⟩ := h.reg (some y) u z b hx hz.2 h3 h2.1
          refine absurd (.inr ⟨h3, ?_⟩) h2.2
          rintro ⟨o', h6⟩; rw [h4] at h6; simp at h6; rcases h5 with rfl | rfl <;> simp at h6
        · simp only [ext, up_ne _ _ ey] at hi; simp only [if_neg ey] at h1
          rw [ySame y e' b ey hi h1]
          have h3 : ρ z b := by
            by_cases ez : z = x
            · subst ez; simp only [ρ', if_true] at h2
              rcases h2 with h2 | h2 | ⟨h2, h4⟩
              · exact h2
              · exact absurd h2 (fN (some y) e' hi b h1)
              · exact absurd (xw y e' b ey hi h1 h2) h4
            · simp only [ρ', if_neg ez] at h2; exact h2.1
          exact h.reg (some y) e' z b hi hz h1 h3
  refine ⟨R1, ?_, g1, g2, g3, g4⟩
  refine .fin (S := S) (Q := Post Δ ρ' Γ1 t) hL (.ev inner hk1 (fun _ _ _ _ h => h)) (.inl rfl)
    (up_same _ _ _) ?_ ?_ ?_
  · intro b hb'
    have h1 := hb.addr; simp only [ext] at h1; rw [hb'] at h1; simp [Bind.addr] at h1; subst h1
    obtain ⟨o, h2⟩ := h.own1 (some x) b hb'
    exact ⟨.inr ⟨hb.mem, by simp [h2]⟩, o, by simp only [R1, up_ne _ _ (fN (some x) u hx b hb.mem), h2]⟩
  · rintro v E' R' hp ⟨⟨F1, h1⟩, h2⟩
    cases t with
    | none => exact .inl (h2 rfl)
    | some w =>
      right; refine ⟨_, _, _, _, h1.val none w rfl, fun h3 => ?_⟩
      obtain ⟨q, o, h4, h5⟩ := h1.reg none w x N rfl (ht w rfl) h3 (by simp only [ρ', if_true]; exact .inr (.inl rfl))
      rw [hp N .shr .tok (by simp [Rin]) (.inr rfl)] at h4; simp at h4
      rcases h5 with rfl | rfl <;> simp at h4
  · rintro v E' R' hp ⟨⟨F1, h1⟩, h2⟩
    let R3 : Res := up (rest S R1 R') N none
    have sIn : ∀ b, S b → ∃ q o, R' b = some (q, o) ∧ (q = .mut ∨ q = .shr) := by
      intro b hs; obtain ⟨_, q', o, _, _, h3, h4⟩ := hL.2 b hs; exact ⟨q', o, hp b q' o h4 h3, h3⟩
    have r3x : ∀ b, F (some x) b → R3 b = R b := by
      intro b hf
      have e := fN (some x) u hx b hf
      simp only [R3, up_ne _ _ e]
      by_cases hs : S b
      · rw [rest_in hs]; simp only [R1, up_ne _ _ e]
      · rw [rest_out hs]
        have : ∃ o, R b = some (.shr, o) := by
          by_cases h3 : ∃ o, R b = some (.shr, o)
          · exact h3
          · exact absurd (.inr ⟨hf, h3⟩) hs
        obtain ⟨o, h3⟩ := this; rw [h3]; exact hp b _ o (rin3 b o h3) (.inr rfl)
    have r3o : ∀ b, ¬ S b → R3 b = R' b := by
      intro b hs; have e : b ≠ N := fun e => hs (.inl e)
      simp only [R3, up_ne _ _ e]; exact rest_out hs
    have noS : ∀ i w b, ext Γ1 t i = some w → x ∉ w.srcs → F1 i b → ¬ S b := by
      intro i w b hi hz hf hs
      obtain ⟨q, o, h4, h5⟩ := h1.reg i w x b hi hz hf (by simp only [ρ', if_true]; exact .inr hs)
      obtain ⟨q', o', h6, h7⟩ := sIn b hs
      rw [h4] at h6; simp at h6; rcases h5 with rfl | rfl <;> rcases h7 with rfl | rfl <;> simp at h6
    have ownS : ∀ i b, ext E' v i = .own b → ¬ S b := by
      intro i b hi hs; obtain ⟨o, h3⟩ := h1.own1 i b hi
      obtain ⟨q', o', h6, h7⟩ := sIn b hs
      rw [h3] at h6; simp at h6; rcases h7 with rfl | rfl <;> simp at h6
    have bS : ∀ b, E x = .own b → F (some x) b ∧ S b := by
      intro b hb'
      have h1 := hb.addr; simp only [ext] at h1; rw [hb'] at h1; simp [Bind.addr] at h1; subst h1
      obtain ⟨o, h2⟩ := h.own1 (some x) b hb'
      exact ⟨hb.mem, .inr ⟨hb.mem, by simp [h2]⟩⟩
    -- every name but `x` that survived
    have keep : ∀ i w, ext (up (purge x Γ1) x (some u)) t i = some w → i ≠ some x →
        ext Γ1 t i = some w ∧ x ∉ w.srcs := by
      intro i w hi hne; cases i with
      | none => exact ⟨hi, ht w hi⟩
      | some y =>
        have e1 : y ≠ x := fun e => hne (by rw [e])
        simp only [ext, up_ne _ _ e1, purge] at hi ⊢
        cases hy : Γ1 y with
        | none => simp [hy] at hi
        | some w' => simp [hy] at hi; exact ⟨by rw [hi.2], hi.2 ▸ hi.1⟩
    have envE : ∀ i, i ≠ some x → ext (up E' x (E x)) v i = ext E' v i := by
      intro i hne; cases i with
      | none => rfl
      | some y => simp only [ext]; exact up_ne _ _ (fun e => hne (by rw [e]))
    have back : Post Δ ρ (up (purge x Γ1) x (some u)) t v (up E' x (E x)) R3 := by
      refine ⟨⟨fun i => if i = some x then F (some x) else F1 i, ?_, ?_, ?_, ?_, ?_⟩, h2⟩
      · intro i b hi; by_cases e : i = some x
        · subst e; simp only [ext, up_same] at hi
          rw [r3x b (bS b hi).1]; exact h.own1 (some x) b hi
        · rw [envE i e] at hi; rw [r3o b (ownS i b hi)]; exact h1.own1 i b hi
      · intro i j b hi hj
        by_cases e : i = some x <;> by_cases e' : j = some x
        · rw [e, e']
        · subst e; simp only [ext, up_same] at hi; rw [envE j e'] at hj
          exact absurd (bS b hi).2 (ownS j b hj)
        · subst e'; simp only [ext, up_same] at hj; rw [envE i e] at hi
          exact absurd (bS b hj).2 (ownS i b hi)
        · rw [envE i e] at hi; rw [envE j e'] at hj; exact h1.own2 i j b hi hj
      · intro i w hi; by_cases e : i = some x
        · subst e; simp only [ext, up_same, Option.some.injEq, if_true] at hi ⊢; subst hi
          exact hvx.congr r3x
        · obtain ⟨h3, h4⟩ := keep i w hi e
          simp only [if_neg e, envE i e]
          exact (h1.val i w h3).congr (fun b hf => r3o b (noS i w b h3 h4 hf))
      · have xs : ∀ j w b, j ≠ some x → ext (up (purge x Γ1) x (some u)) t j = some w → F1 j b →
            F (some x) b → ∃ o, R3 b = some (.shr, o) := by
          intro j w b e hj h3 h4; obtain ⟨h5, h6⟩ := keep j w hj e
          have := noS j w b h5 h6 h3
          rw [r3x b h4]
          by_cases h7 : ∃ o, R b = some (.shr, o)
          · exact h7
          · exact absurd (.inr ⟨h4, h7⟩) this
        intro i j w w' hne hi hj b h3 h4
        by_cases e : i = some x <;> by_cases e' : j = some x
        · exact absurd (e.trans e'.symm) hne
        · simp only [if_pos e] at h3; simp only [if_neg e'] at h4; exact xs j w' b e' hj h4 h3
        · simp only [if_pos e'] at h4; simp only [if_neg e] at h3; exact xs i w b e hi h3 h4
        · simp only [if_neg e] at h3; simp only [if_neg e'] at h4
          obtain ⟨h5, h6⟩ := keep i w hi e
          rw [r3o b (noS i w b h5 h6 h3)]
          exact h1.sep i j w w' hne h5 (keep j w' hj e').1 b h3 h4
      · intro i w z b hi hz h3 h4
        by_cases e : i = some x
        · subst e; simp only [ext, up_same, Option.some.injEq, if_true] at hi h3; subst hi
          rw [r3x b h3]; exact h.reg (some x) u z b hx hz h3 h4
        · obtain ⟨h5, h6⟩ := keep i w hi e
          simp only [if_neg e] at h3
          have h7 := noS i w b h5 h6 h3
          rw [r3o b h7]; refine h1.reg i w z b h5 hz h3 ?_
          by_cases ez : z = x
          · subst ez; simp only [ρ', if_true]; exact .inl h4
          · simp only [ρ', if_neg ez]; exact ⟨h4, h7⟩
    have p3 : Pers R R3 := by
      intro b q o h3 hq
      by_cases hf : F (some x) b
      · rw [r3x b hf, h3]
      · have hs : ¬ S b := by
          rintro (e | h4)
          · subst e; simp [hNn] at h3
          · exact hf h4.1
        rw [r3o b hs]
        exact hp b q o (by rw [rin1 b (fun e => hs (.inl e)) hf, h3]) hq
    obtain ⟨⟨F2, b1⟩, b2⟩ := back
    obtain ⟨Rv, Rn, hR, hc', s1, s2⟩ := b1.split (fun i => i = none ∧ t ≠ none)
      (by rintro i ⟨rfl, h3⟩; cases t with
          | none => exact absurd rfl h3
          | some w => exact ⟨w, rfl⟩)
    have hv : Post Δ ρ (fun _ => none) t v (fun _ => .gone) Rv := by
      refine ⟨⟨F2, s1 _ _ ?_ ?_ ?_⟩, b2⟩
      · intro i w hi; cases i with
        | none => exact ⟨⟨rfl, by simp only [ext] at hi; simp [hi]⟩, hi⟩
        | some y => simp [ext] at hi
      · intro i b hi; cases i with
        | none => exact ⟨⟨rfl, fun e => by rw [ext, b2 e] at hi; simp at hi⟩, hi⟩
        | some y => simp [ext] at hi
      · rintro i ⟨rfl, _⟩; rfl
    have hn : SOK Δ ρ (up (purge x Γ1) x (some u)) (up E' x (E x)) Rn := by
      refine ⟨⟨F2, s2 _ _ ?_ ?_⟩, fun _ => rfl⟩
      · intro i w hi; cases i with
        | none => simp [ext] at hi
        | some y => exact ⟨hi, rfl, fun h => by simp at h⟩
      · intro i b hi; cases i with
        | none => simp [ext] at hi
        | some y => exact ⟨by simp, hi⟩
    refine .aft (R1 := Rn) (R2 := Rv) (Q := Post Δ ρ Γ2 none) ?_ hc'.symm ?_ (.ev hn hk2 (fun _ _ _ _ h => h)) ?_
    · change R3 = _; rw [← hR, jn_comm hc']
    · intro b hb'; exact hv.held.1 none b hb'
    · intro w' E'' Rn' h3 h4 h5
      have h6 : Post Δ ρ Γ2 t v E'' (jn Rn' Rv) := by
        rw [jn_comm h4]
        have := h5.2 rfl; subst this
        exact Post.join h4.symm hv h5 (fun _ _ => .inr rfl)
      refine wtRet h6 (p3.trans ?_) hP
      rw [← hR, jn_comm hc']; exact h3.jn h4

/-! ### Every step keeps the invariant -/

theorem EOKF.toPart2 {I : Type} {ρ Γ E R F U} (h : EOKF (I := I) Δ ρ Γ E R F)
    (h1 : ∀ i e a, Γ i = some e → F i a → U a → ∃ o, R a = some (.shr, o))
    (h2 : ∀ i a, E i = .own a → ¬ U a) : EOKF Δ ρ Γ E (part2 R U) F := by
  refine h.mono (fun i e a hi ha => ?_) (fun i a hi => ?_)
  · simp only [part2]; rw [if_neg]; rintro ⟨h3, h4⟩; exact h4 (h1 i e a hi ha h3)
  · simp only [part2]; rw [if_neg]; rintro ⟨h3, h4⟩; exact h2 i a hi h3

theorem Held.drops {E : Env} {R} (h : Held (ext E .gone) R) : Held (withDrops E []) R := by
  refine ⟨?_, ?_⟩
  · intro i a hi; cases i with
    | inl x => exact h.1 (some x) a hi
    | inr i => simp [withDrops] at hi
  · intro i j a hi hj; cases i with
    | inr i => simp [withDrops] at hi
    | inl x => cases j with
      | inr j => simp [withDrops] at hj
      | inl y => have := h.2 (some x) (some y) a hi hj; simpa using this

theorem viewCtx_eq {Γ : Ctx} {k caps} (h : ∀ x, x ∈ caps → ∃ e, Γ x = some e) :
    capCtx k Γ caps = viewCtx k caps (fun y => (Γ y).getD ⟨.dat, .own, [], false⟩) := by
  funext y; simp only [capCtx, viewCtx]; split
  · rename_i hy; obtain ⟨e, he⟩ := h y hy; simp [he]
  · rfl

/-- calling something else's body: `R1` is its share -/
theorem wtBody {ρ ρ0} {Γ' : Ctx} {E : Env} {Γb Eb Γb' R R1 R2 e t t' P} (hR : R = jn R1 R2) (hc : Compat R1 R2)
    (hb : SOK Δ ρ0 Γb Eb R1) (hk : chk strict Δ e Γb = some (t', Γb'))
    (hr : SOK Δ ρ Γ' E R2) (hs : (t' = none ∧ t = none) ∨ (∃ w w', t' = some w ∧ t = some w' ∧
      w.perm = .own ∧ w'.perm = .own ∧ Clo.fits strict w.ty w'.ty = true ∧ w'.ty.bor = false ∧ w'.srcs = []))
    (hP : ∀ v E' R', Pers R R' → Post Δ ρ Γ' t v E' R' → P v E' R') :
    WT Δ R (.frm none (.ev Eb e) E []) P := by
  refine .frm (S := fun _ => False) (R1 := R1) (R2 := R2) (Low.refl R) hR hc (.ev hb hk (fun _ _ _ _ h => h))
    ?_ ?_ (by simp) ?_
  · subst hR; exact Held.drops (hr.inr hc).held
  · intro i a hi; right; cases i with
    | inl x => exact hr.held.1 (some x) a hi
    | inr i => simp [withDrops] at hi
  · intro v E' R1' hp hc' hq
    rw [rest_empty]
    have hp' : Pers R (jn R1' R2) := hR ▸ hp.jn hc'
    refine wtNil (ρ := ρ) (Γ := Γ') (t := t) ?_ hp' hP
    rcases hs with ⟨h1, h2⟩ | ⟨w, w', h1, h2, h3, h4, h5, h6, h7⟩
    · subst h1 h2; have := hq.2 rfl; subst this; exact hr.inr hc'
    · subst h1 h2
      obtain ⟨⟨F, hq⟩, _⟩ := hq
      refine Post.join (ρ0 := fun _ _ => False) (Γ0 := fun _ => none) (E0' := fun _ => .gone) hc' ?_ hr
        (fun e he => ?_)
      · refine ⟨hq.reindex (fun j => match j with | none => some none | some _ => none) ?_ ?_
          (fun _ _ h => h.elim) ?_, by simp⟩
        · intro j a hj; cases j with
          | none => exact ⟨none, rfl, hj⟩
          | some y => simp [ext] at hj
        · intro j e' hj; cases j with
          | none => simp only [ext, Option.some.injEq] at hj; subst hj
                    exact ⟨none, w, rfl, rfl, rfl, h5, h3.trans h4.symm, fun _ _ => .inr fun _ h => h⟩
          | some y => simp [ext] at hj
        · intro j j' i hj hj'; left; cases j <;> cases j' <;> simp at hj hj' ⊢
      · simp at he; subst he; exact .inl ⟨h4, h6⟩

/-- the declared functions are accepted -/
def FnsOK (Δ : List FnDef) : Prop := ∀ (g : Nat) fd, Δ[g]? = some fd → fnOk strict Δ fd = true

theorem mem_isSome {Γ : Ctx} {xs : List Var} (h : (xs.all fun y => (Γ y).isSome) = true) :
    ∀ x, x ∈ xs → ∃ e, Γ x = some e :=
  fun x hx => Option.isSome_iff_exists.1 (List.all_eq_true.1 h x hx)

theorem ev_clo {N H R Rf ρ Γ E k caps body t Γ' P} (h : SOK Δ ρ Γ E R) (hc : Compat R Rf)
    (hH : HOK N H (jn R Rf)) (hk : chk strict Δ (.clo k caps body) Γ = some (t, Γ'))
    (hP : ∀ v E' R', Pers R R' → Post Δ ρ Γ' t v E' R' → P v E' R') :
    Sol Δ R Rf H (N+1) (up H N (some (.mk0 (.clo k caps (capEnv caps E) body))))
      (.ret (.own N) (restEnv E caps)) P := by
  simp only [chk] at hk; split at hk
  next h1 =>
    split at hk
    next h2 =>
      simp at hk; obtain ⟨rfl, rfl⟩ := hk
      have hx := mem_isSome h1.2
      obtain ⟨⟨F, h⟩, _⟩ := h
      have hNn := (fresh_none hH).1
      let ec : Var → Ent := fun y => (Γ y).getD ⟨.dat, .own, [], false⟩
      have hec : ∀ y, y ∈ caps → Γ y = some (ec y) := by
        intro y hy; obtain ⟨e, he⟩ := hx y hy; simp [ec, he]
      rw [viewCtx_eq hx] at h2
      have cE : ∀ y, y ∈ caps → capEnv caps E y = E y := fun y hy => by simp [capEnv, hy]
      obtain ⟨R', a1, a2, a3, a4, a5, a6, a7⟩ := mkClo (N := N) (Rf := Rf) (H := H) (ec := ec) (G := fun y => F (some y))
        (C := capEnv caps E) (k' := k) (cp := capCp strict Γ caps) (bor := capBor Γ caps) hc hH h1.1
        (fun y hy => by rw [cE y hy]; exact h.val (some y) _ (hec y hy))
        (fun y z hy hz hne a ha hb => h.sep (some y) (some z) _ _ (by simpa using hne) (hec y hy) (hec z hz) a ha hb)
        ⟨_, h2⟩ (by cases k <;> rfl)
        (fun h3 y hy => by
          have := List.all_eq_true.1 h3 y hy; simp only [hec y hy] at this; simpa using this)
        (fun h3 y hy => by
          simp only [capBor, Bool.not_eq_false'] at h3
          have := List.all_eq_true.1 h3 y hy; simp only [hec y hy] at this; simpa using this)
      have fN : ∀ i e', ext Γ none i = some e' → ∀ b, F i b → b ≠ N := by
        intro i e' hi b hb e; subst e; obtain ⟨_, _, h3⟩ := (h.val i e' hi).inR _ hb; simp [hNn] at h3
      have capOwn : ∀ y b, y ∈ caps → E y = .own b → F (some y) b ∧ (ec y).perm = .own := by
        intro y b hy hb; obtain ⟨a', o, h3⟩ := (h.val (some y) _ (hec y hy)).base
        have h4 := h3.addr; simp only [ext] at h4; rw [hb] at h4; simp [Bind.addr] at h4; subst h4
        exact ⟨h3.mem, h3.isOwn.2 hb⟩
      have h0 : EOKF Δ ρ (ext (restCtx Γ caps) none) (ext (restEnv E caps) .gone) R F := by
        refine h.sub ?_ ?_
        · intro i e hi; cases i with
          | none => simp [ext] at hi
          | some y =>
            obtain ⟨h3, h4⟩ := restCtx_some hi; refine ⟨h3, ?_⟩
            by_cases hy : y ∈ caps
            · refine restEnv_eq (fun a ha => ?_)
              have h5 := (capOwn y a hy ha).2; have h6 := hec y hy; rw [h3] at h6; simp at h6
              rw [← h6, h4 hy] at h5; simp at h5
            · simp [ext, restEnv, hy]
        · intro i a hi; cases i with
          | none => simp [ext] at hi
          | some y => exact (restEnv_own hi).2
      have h3 : EOKF Δ ρ (ext (restCtx Γ caps) none) (ext (restEnv E caps) .gone) R' F := by
        refine h0.mono ?_ ?_
        · intro i e a hi ha
          cases i with
          | none => simp [ext] at hi
          | some y =>
            obtain ⟨h3, h4⟩ := restCtx_some hi
            refine a6 a (fN (some y) e h3 a ha) (fun z hz h5 => ?_)
            rw [cE z hz] at h5
            obtain ⟨h6, h7⟩ := capOwn z a hz h5
            obtain ⟨o, h8⟩ := h.own1 (some z) a h5
            by_cases e1 : z = y
            · subst e1; have h9 := hec z hz; rw [h3] at h9; simp at h9
              rw [← h9, h4 hz] at h7; simp at h7
            · obtain ⟨o', h9⟩ := h.sep (some z) (some y) _ _ (by simpa using e1) (hec z hz) h3 a h6 ha
              rw [h8] at h9; simp at h9
        · intro i a hi; cases i with
          | none => simp [ext] at hi
          | some y =>
            obtain ⟨h4, h5⟩ := restEnv_own hi
            obtain ⟨o, h8⟩ := h.own1 (some y) a h5
            refine a6 a (by intro e; subst e; simp [hNn] at h8) (fun z hz h6 => ?_)
            rw [cE z hz] at h6
            have := h.own2 (some z) (some y) a h6 h5; simp at this; exact h4 (this ▸ hz)
      have shr' : ∀ a o, R a = some (.shr, o) → R' a = some (.shr, o) := fun a o h => a4 a _ o h (.inr rfl)
      refine ⟨R', ?_, a2, a3, a4, a5⟩
      refine wtRet (Post.put h3 (e := ⟨_, .own, _, false⟩) a1 ?_ ?_ ?_) a4 hP
      · intro x' u a hu h4 h5
        obtain ⟨h6, h7⟩ := restCtx_some hu
        rcases h4 with rfl | ⟨y, hy, h4⟩
        · exact absurd rfl (fN (some x') u h6 _ h5)
        · by_cases e1 : y = x'
          · subst e1
            obtain ⟨o, h8⟩ := (h.val (some y) u h6).shr (by rw [h7 hy]; rfl) a h5; exact ⟨o, shr' a o h8⟩
          · obtain ⟨o, h8⟩ := h.sep (some y) (some x') _ _ (by simpa using e1) (hec y hy) h6 a h4 h5
            exact ⟨o, shr' a o h8⟩
      · intro z a hz h4 h5
        rcases h4 with rfl | ⟨y, hy, h4⟩
        · obtain ⟨a', o, h6⟩ := a1.base
          have h7 := h6.addr; simp [Bind.addr] at h7; subst h7; exact ⟨_, o, h6.res, .inl rfl⟩
        · have h6 : z ∉ (ec y).srcs := by
            intro h7; apply hz; simp only [srcsOf, List.mem_flatMap]; exact ⟨y, hy, by rw [hec y hy]; exact h7⟩
          obtain ⟨q, o, h7, h8⟩ := h.reg (some y) _ z a (hec y hy) h6 h4 h5
          obtain ⟨q', h9, h10⟩ := a7 a q o (fN (some y) _ (hec y hy) a h4) h7 h8
          exact ⟨q', o, h9, h10⟩
      · intro a y e1; simp at e1; subst e1; intro h4
        obtain ⟨_, h5⟩ := restEnv_own h4; obtain ⟨o, h8⟩ := h.own1 (some y) _ h5; simp [hNn] at h8
    next => simp at hk
  next => simp at hk

theorem chk_call {ru k x Γ t Γ'} (h : chk ru Δ (.call k x) Γ = some (t, Γ')) :
    ∃ u, Γ x = some u ∧ t = none ∧
      ((k = .look ∧ u.perm = .shr ∧ Γ' = Γ ∧ ∃ cp b, u.ty = .fn .look cp b) ∨
       (k = .mut ∧ u.perm = .mut ∧ Γ' = Γ ∧ ∃ k' cp b, u.ty = .fn k' cp b ∧ k'.le .mut = true) ∨
       (k = .once ∧ u.perm = .own ∧ Γ' = up Γ x none ∧ ∃ k' cp b, u.ty = .fn k' cp b)) := by
  simp only [chk] at h
  cases hu : Γ x with
  | none => simp [hu] at h
  | some u =>
    obtain ⟨ty, p, s, o⟩ := u
    refine ⟨_, rfl, ?_⟩
    simp only [hu] at h
    cases k <;> cases p <;> cases ty <;> try (simp at h; done)
    · rename_i k' cp b; cases k' <;> simp at h; simp [h.1.symm, h.2.symm]
    · rename_i k' cp b; simp at h; simp [h.1, h.2.1.symm, h.2.2.symm]
    · rename_i k' cp b; simp at h; simp [h.1.symm, h.2.symm]

theorem ev_callOnce {N H R Rf ρ Γ E x a c caps C body t Γ' P} (h : SOK Δ ρ Γ E R) (hc : Compat R Rf)
    (hH : HOK N H (jn R Rf)) (hk : chk strict Δ (.call .once x) Γ = some (t, Γ'))
    (ha : (E x).addr = some a) (hca : H a = some c) (hco : c.obj = .clo .once caps C body)
    (hP : ∀ v E' R', Pers R R' → Post Δ ρ Γ' t v E' R' → P v E' R') :
    Sol Δ R Rf H N (up H a (some { c with live := false, runs := c.runs + 1 }))
      (.frm none (.ev (capEnv caps C) body) (up E x .gone) []) P := by
  replace hk := chk_call hk
  obtain ⟨u, hu, rfl, hk⟩ := hk
  rcases hk with ⟨hk, _⟩ | ⟨hk, _⟩ | ⟨_, hp, rfl, _⟩
  · simp at hk
  · simp at hk
  · obtain ⟨⟨F, h⟩, _⟩ := h
    have hv := h.val (some x) u hu
    have hE : E x = .own a := by
      obtain ⟨a', o, h3⟩ := hv.base
      have h4 := h3.isOwn.1 hp; simp only [ext] at h4; rw [h4] at ha ⊢; simpa [Bind.addr] using ha
    simp only [ext, hE, hp] at hv
    obtain ⟨o0, hRa⟩ := h.own1 (some x) a hE
    have hon : c.obj.kindIs .once := by rw [hco]; rfl
    have hru : c.runs + 1 ≤ 1 := by
      obtain ⟨c', h3, _, h4⟩ := hH.res a _ _ (jn_l hRa)
      rw [hca] at h3; simp at h3; subst h3
      have := (hH.once a c hca hon).2 h4; omega
    obtain ⟨R', b1, b2, b3, b4, b5, b6, b7, b8⟩ := openIt (n := c.runs + 1) hc hH hv hca (fun _ => hru)
    obtain ⟨ec, G, c1, c2, c3, c4, ⟨Γb, c5⟩⟩ := b8 _ _ _ _ hco
    let U : Addr → Prop := fun b => ∃ y, y ∈ caps ∧ G y b
    have hrest : EOKF Δ ρ (ext (up Γ x none) none) (ext (up E x .gone) .gone) R' F := by
      refine (h.sub (Γ2 := ext (up Γ x none) none) (E2 := ext (up E x .gone) .gone) ?_ ?_).mono ?_ ?_
      · intro i e hi; cases i with
        | none => simp [ext] at hi
        | some y => by_cases e1 : y = x
                    · subst e1; simp [ext, up_same] at hi
                    · simp only [ext, up_ne _ _ e1] at hi ⊢; exact ⟨hi, trivial⟩
      · intro i b hi; cases i with
        | none => simp [ext] at hi
        | some y => by_cases e1 : y = x
                    · subst e1; simp [ext, up_same] at hi
                    · simp only [ext, up_ne _ _ e1] at hi ⊢; exact hi
      · intro i e b hi hb; cases i with
        | none => simp [ext] at hi
        | some y =>
          by_cases e1 : y = x
          · subst e1; simp [ext, up_same] at hi
          · simp only [ext, up_ne _ _ e1] at hi
            have sp : F (some x) b → ∃ o, R b = some (.shr, o) := fun h5 =>
              h.sep (some y) (some x) e u (by simpa using e1) hi hu b hb h5
            refine b5 b ?_ ?_
            · rintro rfl
              obtain ⟨a', o, h6⟩ := hv.base
              have h7 := h6.addr; simp [Bind.addr] at h7; subst h7
              obtain ⟨o', h8⟩ := sp h6.mem; simp [hRa] at h8
            · rintro ⟨o, h6, h7⟩; obtain ⟨o', h8⟩ := sp h7; simp [h6] at h8
      · intro i b hi; cases i with
        | none => simp [ext] at hi
        | some y => by_cases e1 : y = x
                    · subst e1; simp [ext, up_same] at hi
                    · simp only [ext, up_ne _ _ e1] at hi
                      obtain ⟨o, h6⟩ := h.own1 (some y) b hi
                      refine b5 b ?_ (by simp [h6])
                      rintro rfl; have := h.own2 (some y) (some x) b hi hE; simp at this; exact e1 this
    refine ⟨R', ?_, b1, b2, b3, b4⟩
    refine wtBody (ρ := ρ) (ρ0 := fun _ _ => False) (Γ' := up Γ x none) (R1 := part1 R' U) (R2 := part2 R' U) (t := none) (part_jn R' U).symm (part_compat _ _)
      ?_ c5 ⟨⟨F, hrest.toPart2 ?_ ?_⟩, fun _ => rfl⟩ (.inl ⟨rfl, rfl⟩) (fun v E' R'' hp' => hP v E' R'' (b3.trans hp'))
    · have ow : ∀ y b, y ∈ caps → C y = .own b → G y b ∧ ∃ o, R' b = some (.own, o) := by
        intro y b hy hb; obtain ⟨a', o, h3⟩ := (c1 y hy).base
        have h4 := h3.addr; rw [hb] at h4; simp [Bind.addr] at h4; subst h4
        have h5 := h3.isOwn.2 hb
        exact ⟨h3.mem, o, by rw [h3.res, h5]; rfl⟩
      have inP : ∀ y b, y ∈ caps → G y b → part1 R' U b = R' b := by
        intro y b hy hb; simp only [part1]; rw [if_pos]; exact ⟨y, hy, hb⟩
      refine ⟨⟨fun i => match i with | none => fun _ => False | some y => G y, ?_, ?_, ?_, ?_, ?_⟩, fun _ => rfl⟩
      · intro i b hi; cases i with
        | none => simp [ext] at hi
        | some y =>
          simp only [ext, capEnv] at hi; split at hi
          · rename_i hy; obtain ⟨h3, h4⟩ := ow y b hy hi; rw [inP y b hy h3]; exact h4
          · simp at hi
      · intro i j b hi hj; cases i with
        | none => simp [ext] at hi
        | some y => cases j with
          | none => simp [ext] at hj
          | some z =>
            simp only [ext, capEnv] at hi hj; split at hi <;> split at hj <;> try simp at hi hj
            rename_i hy hz
            obtain ⟨h3, o, h4⟩ := ow y b hy hi
            by_cases e1 : y = z
            · rw [e1]
            · obtain ⟨o', h5⟩ := c3 y z hy hz e1 b h3 (ow z b hz hj).1; simp [h4] at h5
      · intro i e hi; cases i with
        | none => simp [ext] at hi
        | some y =>
          simp only [ext, viewCtx] at hi; split at hi
          · rename_i hy; simp at hi; subst hi
            simp only [viewEnt, ext, capEnv, if_pos hy]
            exact (c1 y hy).congr (fun b hb => inP y b hy hb)
          · simp at hi
      · intro i j e e' hne hi hj b h3 h4; cases i with
        | none => simp [ext] at hi
        | some y => cases j with
          | none => simp [ext] at hj
          | some z =>
            simp only [ext, viewCtx] at hi hj; split at hi <;> split at hj <;> simp at hi hj
            rename_i hy hz
            rw [inP y b hy h3]; exact c3 y z hy hz (fun e => hne (by rw [e])) b h3 h4
      · intro i e z b _ _ _ h; exact h.elim
    · rintro i e b hi hb ⟨y, hy, hg⟩; cases i with
      | none => simp [ext] at hi
      | some z =>
        by_cases e1 : z = x
        · subst e1; simp [ext, up_same] at hi
        · simp only [ext, up_ne _ _ e1] at hi
          obtain ⟨o, h3⟩ := h.sep (some z) (some x) e u (by simpa using e1) hi hu b hb (c2 y hy b hg).1
          exact ⟨o, b3 b _ o h3 (.inr rfl)⟩
    · rintro i b hi ⟨y, hy, hg⟩; cases i with
      | none => simp [ext] at hi
      | some z =>
        by_cases e1 : z = x
        · subst e1; simp [ext, up_same] at hi
        · simp only [ext, up_ne _ _ e1] at hi
          obtain ⟨o, h3⟩ := h.own1 (some z) b hi
          obtain ⟨h4, h5⟩ := c2 y hy b hg
          have := (hv.top b o h4 h3).2; simp [Bind.addr] at this; exact h5 this.symm

theorem ev_call {N H R Rf ρ Γ E k' x a c k caps C body t Γ' P} (h : SOK Δ ρ Γ E R) (hc : Compat R Rf)
    (hH : HOK N H (jn R Rf)) (hk : chk strict Δ (.call k' x) Γ = some (t, Γ'))
    (ha : (E x).addr = some a) (hca : H a = some c) (hco : c.obj = .clo k caps C body)
    (hne : k' ≠ .once ∨ k ≠ .once)
    (hP : ∀ v E' R', Pers R R' → Post Δ ρ Γ' t v E' R' → P v E' R') :
    Sol Δ R Rf H N (up H a (some { c with runs := c.runs + 1 }))
      (.frm (some a) (.ev (lendEnv caps C) body) (if k' = .once then up E x .gone else E)
        (if k' = .once then [a] else [])) P := by
  replace hk := chk_call hk
  obtain ⟨u, hu, rfl, hk⟩ := hk
  · have h0 := h
    obtain ⟨⟨F, h⟩, _⟩ := h
    have hv := h.val (some x) u hu
    obtain ⟨a', o, hb⟩ := hv.base
    have ea : a' = a := by have := hb.addr; simp only [ext] at this; rw [ha] at this; simpa using this.symm
    subst ea
    have hob : o = .clo k caps C body := by
      obtain ⟨c', h3, h4, _⟩ := hH.res _ _ _ (jn_l hb.res); rw [hca] at h3; simp at h3; subst h3
      rw [← h4, hco]
    subst hob
    -- the kind the type promises bounds the kind the closure was made with
    have hkind : ∀ k2 cp bor, u.ty = .fn k2 cp bor → k.le k2 = true := by
      intro k2 cp bor h3; rw [h3] at hv
      cases hv with
      | clo ec G h4 _ _ _ _ _ _ h5 _ _ =>
        have h6 := h4.addr; rw [hb.addr] at h6; simp at h6; subst h6
        have h7 := h4.res; rw [hb.res] at h7; simp at h7; obtain ⟨rfl, _⟩ := h7; exact h5
    have hon : k ≠ .once := by
      rcases hne with h3 | h3
      · intro e; subst e
        rcases hk with ⟨_, _, _, _, _, h4⟩ | ⟨_, _, _, k2, _, _, h4, h5⟩ | ⟨h4, _⟩
        · have := hkind _ _ _ h4; simp [Kind.le] at this
        · have := hkind _ _ _ h4
          cases k2 <;> simp [Kind.le] at this h5
        · exact h3 h4
      · exact h3
    have hmut : k = .mut → u.perm.q ≠ .shr := by
      rintro rfl
      rcases hk with ⟨_, _, _, _, _, h4⟩ | ⟨_, h5, _⟩ | ⟨_, h5, _⟩
      · have := hkind _ _ _ h4; simp [Kind.le] at this
      · rw [h5]; simp [Perm.q]
      · rw [h5]; simp [Perm.q]
    obtain ⟨ec, Rl, R1, R2, S, d1, d2, d3, d4, ⟨Γb, d5⟩, d6, d7, d8⟩ :=
      lendCall hv ha ⟨_, hb.res⟩ hon hmut
    have hH' := hH.run (n := c.runs + 1) hca (by rw [hco]; exact fun e => hon e)
    refine ⟨R, ?_, hc, hH', .refl _, fun p v hp => .inl (HOwn.run hca hp)⟩
    have himm : ∀ R1', Pers R1 R1' → Compat R1' R2 →
        Pers R (rest S R (jn R1' R2)) ∧ SOK Δ ρ Γ E (rest S R (jn R1' R2)) := by
      intro R1' h3 h4
      have h5 := d8 R1' h3 h4
      exact ⟨Pers.of_grow h5, h0.1.grow h5, fun _ => rfl⟩
    refine .frm (S := S) (R1 := R1) (R2 := R2) d1 d2 d3 (.ev d4 d5 (fun _ _ _ _ h => h)) ?_ ?_ ?_ ?_
    · by_cases e : k' = .once
      · subst e; simp only [if_true]
        have hE : E x = .own a' := by
          refine hb.isOwn.1 ?_
          rcases hk with ⟨h4, _⟩ | ⟨h4, _⟩ | ⟨_, h4, _⟩
          · simp at h4
          · simp at h4
          · exact h4
        refine ⟨?_, ?_⟩
        · intro i b hi; cases i with
          | inl y => by_cases e1 : y = x
                     · subst e1; simp [withDrops, up_same] at hi
                     · simp only [withDrops, up_ne _ _ e1] at hi; exact h.own1 (some y) b hi
          | inr i => cases i with
            | zero => simp [withDrops] at hi; subst hi; exact h.own1 (some x) _ hE
            | succ i => simp [withDrops] at hi
        · have no : ∀ y b, withDrops (up E x .gone) [a'] (.inl y) = .own b → b ≠ a' := by
            intro y b hi e; subst e
            by_cases e1 : y = x
            · subst e1; simp [withDrops, up_same] at hi
            · simp only [withDrops, up_ne _ _ e1] at hi
              have := h.own2 (some y) (some x) b hi hE; simp at this; exact e1 this
          have at0 : ∀ i b, withDrops (up E x .gone) [a'] (.inr i) = .own b → i = 0 ∧ b = a' := by
            intro i b hi; cases i with
            | zero => simp [withDrops] at hi; exact ⟨rfl, hi.symm⟩
            | succ i => simp [withDrops] at hi
          intro i j b hi hj; cases i with
          | inl y => cases j with
            | inl z =>
              by_cases e1 : y = x
              · subst e1; simp [withDrops, up_same] at hi
              · by_cases e2 : z = x
                · subst e2; simp [withDrops, up_same] at hj
                · simp only [withDrops, up_ne _ _ e1] at hi; simp only [withDrops, up_ne _ _ e2] at hj
                  have := h.own2 (some y) (some z) b hi hj; simpa using this
            | inr j => exact absurd (at0 j b hj).2 (no y b hi)
          | inr i => cases j with
            | inl z => exact absurd (at0 i b hi).2 (no z b hj)
            | inr j => rw [(at0 i b hi).1, (at0 j b hj).1]
      · simp only [if_neg e]; exact Held.drops h0.held
    · intro i b hi
      have : ∃ ob, R b = some (.own, ob) := by
        by_cases e : k' = .once
        · subst e; simp only [if_true] at hi
          have hE : E x = .own a' := by
            refine hb.isOwn.1 ?_
            rcases hk with ⟨h4, _⟩ | ⟨h4, _⟩ | ⟨_, h4, _⟩
            · simp at h4
            · simp at h4
            · exact h4
          cases i with
          | inl y => by_cases e1 : y = x
                     · subst e1; simp [withDrops, up_same] at hi
                     · simp only [withDrops, up_ne _ _ e1] at hi; exact h.own1 (some y) b hi
          | inr i => cases i with
            | zero => simp [withDrops] at hi; subst hi; exact h.own1 (some x) _ hE
            | succ i => simp [withDrops] at hi
        · simp only [if_neg e] at hi; cases i with
          | inl y => exact h.own1 (some y) b hi
          | inr i => simp [withDrops] at hi
      obtain ⟨ob, h3⟩ := this
      exact (d7 b ob h3).imp id (fun h => ⟨ob, h⟩)
    · intro c' e; simp at e; subst e
      refine ⟨_, _, d6, ?_⟩
      by_cases e : k = .mut
      · exact .inl (hmut e)
      · exact .inr (fun h => e h)
    · intro v E' R1' h3 h4 h5
      have hvg := h5.2 rfl; subst hvg
      obtain ⟨h6, h7⟩ := himm R1' h3 h4
      by_cases e : k' = .once
      · subst e; simp only [if_true]
        rcases hk with ⟨h4, _⟩ | ⟨h4, _⟩ | ⟨_, hp, rfl, _⟩
        · simp at h4
        · simp at h4
        exact wtDrop h7 hu hp ha (fun R'' h8 h9 => hP _ _ _ (h6.trans h8) h9)
      · simp only [if_neg e]
        have : Γ' = Γ := by
          rcases hk with ⟨_, _, h4, _⟩ | ⟨_, _, h4, _⟩ | ⟨h4, _⟩
          · exact h4
          · exact h4
          · exact absurd h4 e
        subst this
        exact wtNil h7 h6 hP

theorem fnOk_spec {fd : FnDef} (h : fnOk strict Δ fd = true) :
    ∃ t Γ', chk strict Δ fd.body (paramCtx fd.params) = some (t, Γ') ∧
      ((t = none ∧ fd.ret = none) ∨ ∃ w ty, t = some w ∧ fd.ret = some ty ∧ w.perm = .own ∧
        Clo.fits strict w.ty ty = true ∧ ty.bor = false) := by
  simp only [fnOk] at h
  cases h1 : chk strict Δ fd.body (paramCtx fd.params) with
  | none => simp [h1] at h
  | some r =>
    obtain ⟨t, Γ'⟩ := r
    refine ⟨t, Γ', rfl, ?_⟩
    cases t <;> cases h2 : fd.ret <;> simp [h1, h2] at h ⊢
    exact ⟨h.1.1, h.1.2, h.2⟩

theorem ev_app {N H R Rf ρ Γ E g xs fd t Γ' P} (hF : FnsOK Δ) (h : SOK Δ ρ Γ E R) (hc : Compat R Rf)
    (hH : HOK N H (jn R Rf)) (hk : chk strict Δ (.app g xs) Γ = some (t, Γ'))
    (hg : Δ[g]? = some fd)
    (hP : ∀ v E' R', Pers R R' → Post Δ ρ Γ' t v E' R' → P v E' R') :
    Sol Δ R Rf H N H (.frm none (.ev (argEnv E xs) fd.body) (restEnv E xs) []) P := by
  simp only [chk, hg] at hk; split at hk
  next h1 =>
    simp at hk; obtain ⟨rfl, rfl⟩ := hk
    obtain ⟨h2, h3⟩ := argsOk_some h1.2
    obtain ⟨R1, R2, hR, hc', s2, s1⟩ := h.give (xs := xs) (fun x hx => by
      obtain ⟨i, hi⟩ := List.mem_iff_getElem?.1 hx
      obtain ⟨e, p, h4, _⟩ := h3 i x hi; exact ⟨e, h4⟩)
    obtain ⟨t', Γb, h4, h5⟩ := fnOk_spec (hF g fd hg)
    refine Sol.same ?_ hc hH
    refine wtBody (ρ0 := fun _ _ => False) (Γb := paramCtx fd.params) hR.symm hc' ?_ h4 s2 ?_ hP
    · refine s1.fresh (fun i => xs[i]?) ?_ ?_ ?_
      · intro j a hj; simp only [argEnv] at hj; split at hj
        · rename_i x hx; exact ⟨x, hx, by simp only [capEnv, if_pos (List.mem_of_getElem? hx)]; exact hj⟩
        · simp at hj
      · intro j e' hj
        simp only [paramCtx, Option.map_eq_some_iff] at hj
        obtain ⟨p, hj, rfl⟩ := hj
        have hl : j < xs.length := by
          rw [h2]; exact (List.getElem?_eq_some_iff.1 hj).1
        have hx : xs[j]? = some xs[j] := List.getElem?_eq_getElem hl
        obtain ⟨e, p', h6, h7, h8, h9⟩ := h3 j _ hx
        rw [hj] at h7; simp at h7; subst h7
        have hm := List.mem_of_getElem? hx
        exact ⟨xs[j], e, hx, by simp only [if_pos hm]; exact h6, by simp only [argEnv, hx, capEnv, if_pos hm], h9, h8⟩
      · intro j j' x hj hj'
        have hl := (List.getElem?_eq_some_iff.1 hj).1
        exact List.getElem?_inj hl h1.1 (hj.trans hj'.symm)
    · rcases h5 with ⟨rfl, h5⟩ | ⟨w, ty, rfl, h5, h6, h7, h8⟩
      · exact .inl ⟨rfl, by simp [h5]⟩
      · exact .inr ⟨w, _, rfl, by rw [h5]; rfl, h6, rfl, h7, h8, rfl⟩
  next => simp at hk

theorem ev_spawn {N H R Rf ρ Γ E caps e1 f e2 t Γ' P} (h : SOK Δ ρ Γ E R) (hc : Compat R Rf)
    (hH : HOK N H (jn R Rf)) (hk : chk strict Δ (.spawn caps e1 f e2) Γ = some (t, Γ'))
    (hP : ∀ v E' R', Pers R R' → Post Δ ρ Γ' t v E' R' → P v E' R') :
    Sol Δ R Rf H (N+2) (up (up H N (some (.mk0 .box))) (N+1) (some (.mk0 (.fut N))))
      (.par N (.ev (capEnv caps E) e1) (.ev (up (restEnv E caps) f (.own (N+1))) e2)) P := by
  simp only [chk] at hk; split at hk
  next h1 =>
    split at hk
    next w Γb hb =>
      split at hk
      next hw =>
        split at hk
        next t2 Γ2 hb2 =>
          simp at hk; obtain ⟨rfl, rfl⟩ := hk
          have hx := mem_isSome h1.2
          obtain ⟨g1, g2, g3, g4⟩ := allocR (R' := up R N (some (.own, .box))) (o := .box) hc hH (by simp)
            (up_same _ _ _) (fun a e => .inl (up_ne _ _ e))
            (fun y v hv => by obtain ⟨_, _, _, _, h3, _⟩ := hv; simp at h3)
            (fun y y' v hv => by obtain ⟨_, _, _, _, h3, _⟩ := hv; simp at h3)
          have hNn := fresh_none hH
          have hNn1 := fresh_none g2
          have hN1 : R (N+1) = none := by
            have := hNn1.1; rwa [up_ne _ _ (Nat.succ_ne_self N)] at this
          obtain ⟨k1, k2, k3, k4⟩ := allocR (R' := up (up R N (some (.own, .box))) (N+1) (some (.own, .fut N)))
            (o := .fut N) g1 g2 (by
              intro f' e; simp at e; subst e
              refine ⟨⟨_, up_same _ _ _, rfl⟩, fun a c ha hl ho => ?_⟩
              by_cases e : a = N
              · subst e; rw [up_same] at ha; simp at ha; subst ha; simp [Cell.mk0] at ho
              · rw [up_ne _ _ e] at ha; exact hH.fut_in a c N ha ho (hH.dom N (Nat.le_refl _)))
            (up_same _ _ _) (fun a e => .inl (up_ne _ _ e))
            (fun y v hv => by obtain ⟨_, _, _, _, h3, _⟩ := hv; simp at h3)
            (fun y y' v hv => by obtain ⟨_, _, _, _, h3, _⟩ := hv; simp at h3)
          obtain ⟨R1, R2, hR, hc', s2, s1⟩ := h.give hx
          let R2' : Res := up (up R2 N (some (.own, .box))) (N+1) (some (.own, .fut N))
          have hRn : jn R1 R2 N = none ∧ jn R1 R2 (N+1) = none := ⟨hR ▸ hNn.1, hR ▸ hN1⟩
          have n1 := jn_none.1 hRn.1
          have n2 := jn_none.1 hRn.2
          have cases3 : ∀ a, a = N ∨ a = N+1 ∨ (a ≠ N ∧ a ≠ N+1) := by intro a; omega
          have R2N : R2' N = some (.own, .box) := by
            simp only [R2']; rw [up_ne _ _ (Nat.succ_ne_self N).symm, up_same]
          have R2N1 : R2' (N+1) = some (.own, .fut N) := up_same _ _ _
          have R2o : ∀ a, a ≠ N → a ≠ N+1 → R2' a = R2 a := by
            intro a e e'; simp only [R2']; rw [up_ne _ _ e', up_ne _ _ e]
          have ce : Compat R1 R2' := by
            intro a; rcases cases3 a with rfl | rfl | ⟨e, e'⟩
            · exact .inl n1.1
            · exact .inl n2.1
            · rw [R2o a e e']; exact hc' a
          have je : up (up R N (some (.own, .box))) (N+1) (some (.own, .fut N)) = jn R1 R2' := by
            funext a; rcases cases3 a with rfl | rfl | ⟨e, e'⟩
            · rw [jn_r ce R2N, up_ne _ _ (Nat.succ_ne_self _).symm, up_same]
            · rw [jn_r ce R2N1, up_same]
            · rw [up_ne _ _ e', up_ne _ _ e, ← hR]; simp only [jn, R2o a e e']
          have s2' : SOK Δ ρ (restCtx Γ caps) (restEnv E caps) R2' := by
            refine ⟨s2.1.grow (fun a ha => R2o a ?_ ?_), fun _ => rfl⟩
            · intro e; subst e; exact ha n1.2
            · intro e; subst e; exact ha n2.2
          have s3 : SOK Δ ρ (up (restCtx Γ caps) f (some ⟨.fut, .own, [], false⟩))
              (up (restEnv E caps) f (.own (N+1))) R2' := by
            have r2n : ∀ a, R2 a ≠ none → a ≠ N+1 := by intro a ha e; subst e; exact ha n2.2
            obtain ⟨⟨F, hF⟩, _⟩ := s2
            have hF' : EOKF Δ ρ (ext (restCtx Γ caps) none) (ext (restEnv E caps) .gone) R2' F := by
              refine hF.mono (fun i e a hi ha => ?_) (fun i a hi => ?_)
              · obtain ⟨q, o, h5⟩ := (hF.val i e hi).inR a ha
                exact R2o a (by intro e; subst e; simp [n1.2] at h5) (by intro e; subst e; simp [n2.2] at h5)
              · obtain ⟨o, h5⟩ := hF.own1 i a hi
                exact R2o a (by intro e; subst e; simp [n1.2] at h5) (by intro e; subst e; simp [n2.2] at h5)
            refine (Post.put (e := ⟨.fut, .own, [], false⟩) (Fv := fun a => a = N+1) hF'
              (.fut ⟨rfl, by simp, by simp [Bind.toks], rfl, R2N1⟩ (fun a ha => .inl ha)) ?_ ?_ ?_).name f
            · rintro x u a hu rfl h5
              obtain ⟨q, o, h6⟩ := (hF.val (some x) u hu).inR _ h5; simp [n2.2] at h6
            · rintro z a _ rfl _; exact ⟨_, _, R2N1, .inl rfl⟩
            · intro a x e h5; simp at e; subst e
              obtain ⟨o, h6⟩ := hF.own1 (some x) _ h5; simp [n2.2] at h6
          have pr : Pers R (jn R1 R2') := je ▸ g3.trans k3
          refine ⟨jn R1 R2', .par (Q := Post Δ ρ Γ2 t2) rfl ce ?_ (.ev s3 hb2 (fun _ _ _ _ h => h)) ?_, je ▸ k1, je ▸ k2, pr, ?_⟩
          · refine .ev (ρ := fun _ _ => False) (Γ := capCtx .once Γ caps) ?_ hb ?_
            · refine s1.fresh some (fun j a hj => ⟨j, rfl, hj⟩) ?_ (by simp)
              intro j e' hj; simp only [capCtx] at hj; split at hj
              · rename_i hy
                cases h6 : Γ j with
                | none => simp [h6] at hj
                | some e => simp [h6, viewEnt] at hj; subst hj
                            exact ⟨j, e, rfl, by simp only [if_pos hy]; exact h6, rfl, fits_refl _, rfl⟩
              · simp at hj
            · rintro v E' R' _ ⟨⟨F, hF⟩, _⟩
              have h6 := hF.val none w rfl
              obtain ⟨a, o, h7⟩ := h6.base
              rw [hw.2] at h7
              refine ⟨a, h7.isOwn.1 rfl, ?_⟩
              rw [hw.1] at h6; cases h6 with
              | dat h8 _ =>
                have h9 := h8.addr; rw [h7.addr] at h9; simp at h9; subst h9
                rw [h8.res, hw.2]; rfl
          · intro v E' R1' R2'' h5 h6 h7 h8
            have h9 : Post Δ ρ (up Γ2 f none) t2 v E' (jn R1' R2'') := by
              have := h8.inr h7
              obtain ⟨⟨F, hF⟩, hg⟩ := this
              refine ⟨hF.reindex (fun i => some i) (fun j a hj => ⟨j, rfl, hj⟩) ?_ (fun _ _ h => h) (by simp), hg⟩
              intro j e' hj; refine ⟨j, e', rfl, ?_, rfl, fits_refl _, rfl, fun _ h => .inl h⟩
              cases j with
              | none => exact hj
              | some y => by_cases e : y = f
                          · subst e; simp [ext, up_same] at hj
                          · simp only [ext, up_ne _ _ e] at hj ⊢; exact hj
            refine wtRet h9 (pr.trans ?_) hP
            intro a q o h10 hq; rcases jn_or h10 with h11 | h11
            · exact jn_l (h5 a q o h11 hq)
            · exact jn_r h7 (h6 a q o h11 hq)
          · intro p v hp
            rcases k4 p v hp with h5 | ⟨o, h5⟩ | h5
            · rcases g4 p v h5 with h6 | h6 | h6
              · exact .inl h6
              · exact .inr (.inl h6)
              · exact .inr (.inr h6)
            · by_cases e : v = N
              · subst e; exact .inr (.inr (hH.dom _ (Nat.le_refl _)))
              · rw [up_ne _ _ e] at h5; exact .inr (.inl ⟨o, h5⟩)
            · by_cases e : v = N
              · subst e; exact .inr (.inr (hH.dom _ (Nat.le_refl _)))
              · rw [up_ne _ _ e] at h5; exact .inr (.inr h5)
        next => simp at hk
      next => simp at hk
    next => simp at hk
  next => simp at hk

theorem ev_await {N H R Rf ρ Γ E x a c f r v t Γ' P} (h : SOK Δ ρ Γ E R) (hc : Compat R Rf)
    (hH : HOK N H (jn R Rf)) (hk : chk strict Δ (.await x) Γ = some (t, Γ'))
    (ha : (E x).addr = some a) (hca : H a = some c) (hco : c.obj = .fut f)
    (hf : H f = some r) (hr : r.res = some v)
    (hP : ∀ v E' R', Pers R R' → Post Δ ρ Γ' t v E' R' → P v E' R') :
    Sol Δ R Rf H N (kill H a) (.ret (.own v) (up E x .gone)) P := by
  simp only [chk] at hk; split at hk
  next u hu =>
    split at hk
    next hp =>
      simp at hk; obtain ⟨rfl, rfl⟩ := hk
      obtain ⟨⟨F, h⟩, _⟩ := h
      have hv := h.val (some x) u hu
      obtain ⟨a', o, hb⟩ := hv.base
      have ea : a' = a := by have := hb.addr; simp only [ext] at this; rw [ha] at this; simpa using this.symm
      subst ea
      have hE : E x = .own a' := hb.isOwn.1 hp.2
      obtain ⟨o0, hRa⟩ := h.own1 (some x) a' hE
      obtain ⟨c', l1, l2, l3⟩ := hH.res _ _ _ (jn_l hRa)
      rw [hca] at l1; simp at l1; subst l1
      obtain ⟨m1, cv, m2, m3, m4⟩ := hH.fres a' c f r v hca l3 hco hf hr
      have m1' := jn_none.1 m1
      have nev : v ≠ a' := by intro e; subst e; simp [hRa] at m1'
      have hown : HOwn H (a', 0) v := ⟨c, hca, l3, .inr ⟨f, r, hco, hf, hr, rfl⟩⟩
      let R' : Res := up (up R a' none) v (some (.own, .dat))
      have rv : R' v = some (.own, .dat) := up_same _ _ _
      have ra : R' a' = none := by simp only [R']; rw [up_ne _ _ nev.symm, up_same]
      have ro : ∀ b, b ≠ v → b ≠ a' → R' b = R b := by
        intro b e1 e2; simp only [R']; rw [up_ne _ _ e1, up_ne _ _ e2]
      have hfa : Rf a' = none := by have := hc a'; rw [hRa] at this; simpa using this
      have cc : Compat R' Rf := by
        intro b; by_cases e1 : b = v
        · subst e1; exact .inr (.inl m1'.2)
        · by_cases e2 : b = a'
          · subst e2; exact .inl ra
          · rw [ro b e1 e2]; exact hc b
      have hd := HOK.dead (R' := jn R' Rf) (n := c.runs) hH hca (by rw [jn_l hRa]; simp)
        (fun h3 => by rw [hco] at h3; exact h3.elim) (jn_none.2 ⟨ra, hfa⟩) (fun b e => by
          by_cases e1 : b = v
          · subst e1; exact .inr ⟨⟨0, hown⟩, _, _, cv, jn_l rv, m2, m4, m3⟩
          · left; simp only [jn, ro b e1 e])
      have hkill : kill H a' = up H a' (some { c with live := false, runs := c.runs }) := by
        funext b; simp only [kill, up, hca, Option.map_some]
      have pr : Pers R R' := by
        intro b q o h3 hq
        rw [ro b (by intro e; subst e; simp [m1'.1] at h3) (by
          intro e; subst e; rw [hRa] at h3; simp at h3; rcases hq with rfl | rfl <;> simp at h3), h3]
      have hs : EOKF Δ ρ (ext (up Γ x none) none) (ext (up E x .gone) .gone) R' F := by
        refine (h.sub (Γ2 := ext (up Γ x none) none) (E2 := ext (up E x .gone) .gone) ?_ ?_).mono ?_ ?_
        · intro i e hi; cases i with
          | none => simp [ext] at hi
          | some y => by_cases e1 : y = x
                      · subst e1; simp [ext, up_same] at hi
                      · simp only [ext, up_ne _ _ e1] at hi ⊢; exact ⟨hi, trivial⟩
        · intro i b hi; cases i with
          | none => simp [ext] at hi
          | some y => by_cases e1 : y = x
                      · subst e1; simp [ext, up_same] at hi
                      · simp only [ext, up_ne _ _ e1] at hi ⊢; exact hi
        · intro i e b hi h3; cases i with
          | none => simp [ext] at hi
          | some y =>
            by_cases e1 : y = x
            · subst e1; simp [ext, up_same] at hi
            · simp only [ext, up_ne _ _ e1] at hi
              refine ro b ?_ ?_
              · rintro rfl; obtain ⟨_, _, h4⟩ := (h.val (some y) e hi).inR _ h3; simp [m1'.1] at h4
              · rintro rfl
                obtain ⟨o', h4⟩ := h.sep (some y) (some x) e u (by simpa using e1) hi hu b h3 hb.mem
                simp [hRa] at h4
        · intro i b hi; cases i with
          | none => simp [ext] at hi
          | some y => by_cases e1 : y = x
                      · subst e1; simp [ext, up_same] at hi
                      · simp only [ext, up_ne _ _ e1] at hi
                        obtain ⟨o', h4⟩ := h.own1 (some y) b hi
                        refine ro b (by rintro rfl; simp [m1'.1] at h4) ?_
                        rintro rfl; have := h.own2 (some y) (some x) b hi hE; simp at this; exact e1 this
      refine ⟨R', ?_, cc, hkill ▸ hd, pr, ?_⟩
      · refine wtRet (Post.put (e := ⟨.dat, .own, [], false⟩) (Fv := fun b => b = v) hs
          (.dat ⟨rfl, by simp, by simp [Bind.toks], rfl, rv⟩ (fun b h => .inl h)) ?_ ?_ ?_) pr hP
        · rintro y w b hw rfl h4
          by_cases e1 : y = x
          · subst e1; simp [up_same] at hw
          · rw [up_ne _ _ e1] at hw
            obtain ⟨_, _, h5⟩ := (h.val (some y) w hw).inR _ h4; simp [m1'.1] at h5
        · rintro z b _ rfl _; exact ⟨_, _, rv, .inl rfl⟩
        · intro b y e h4; simp at e; subst e
          by_cases e1 : y = x
          · subst e1; simp [up_same] at h4
          · rw [up_ne _ _ e1] at h4; obtain ⟨o', h5⟩ := h.own1 (some y) _ h4; simp [m1'.1] at h5
      · rw [hkill]; intro p w hp; exact .inl (HOwn.dead hca hp).1
    next => simp at hk
  next => simp at hk

theorem rest_rest {S R X Y} : rest S (rest S R X) Y = rest S R Y := by
  funext a; simp only [rest]; split <;> simp

theorem loanOut_strict {x t} (h : loanOut strict x t = false) : ∀ w, t = some w → x ∉ w.srcs := by
  rintro w rfl; simpa [loanOut, strict] using h

theorem preserve (hF : FnsOK Δ) {N H T N' H' T'} (hs : Step Δ N H T N' H' T') :
    ∀ {R Rf P}, WT Δ R T P → Compat R Rf → HOK N H (jn R Rf) → Sol Δ R Rf H N' H' T' P := by
  induction hs with
  | nil =>
    intro R Rf P hT hc hH; cases hT with
    | ev h hk hP => simp [chk] at hk; obtain ⟨rfl, rfl⟩ := hk; exact .same (wtRet h (.refl _) hP) hc hH
  | acc =>
    intro R Rf P hT hc hH; cases hT with
    | ev h hk hP =>
      simp only [chk] at hk; split at hk
      · split at hk
        · simp at hk; obtain ⟨rfl, rfl⟩ := hk; exact .same (wtRet h (.refl _) hP) hc hH
        · simp at hk
      · simp at hk
  | @new E =>
    intro R Rf P hT hc hH; cases hT with
    | ev h hk hP =>
      simp [chk] at hk; obtain ⟨rfl, rfl⟩ := hk
      have hNn := (fresh_none hH).1
      obtain ⟨g1, g2, g3, g4⟩ := allocR (R' := up R N (some (.own, .dat))) (o := .dat) hc hH (by simp)
        (up_same _ _ _) (fun a e => .inl (up_ne _ _ e))
        (fun y v hv => by obtain ⟨_, _, _, _, h3, _⟩ := hv; simp at h3)
        (fun y y' v hv => by obtain ⟨_, _, _, _, h3, _⟩ := hv; simp at h3)
      obtain ⟨⟨F, h⟩, _⟩ := h
      have h' := h.mono (R' := up R N (some (.own, .dat)))
        (fun i e a hi ha => up_ne _ _ (by rintro rfl; obtain ⟨_, _, h3⟩ := (h.val i e hi).inR _ ha; simp [hNn] at h3))
        (fun i a hi => up_ne _ _ (by rintro rfl; obtain ⟨_, h3⟩ := h.own1 i _ hi; simp [hNn] at h3))
      refine ⟨_, wtRet (Post.put (e := ⟨.dat, .own, [], false⟩) (Fv := fun a => a = N) h'
        (.dat ⟨rfl, by simp, by simp [Bind.toks], rfl, up_same _ _ _⟩ (fun a h => .inl h)) ?_ ?_ ?_) g3 hP, g1, g2, g3, g4⟩
      · rintro x u a hu rfl h3; obtain ⟨_, _, h4⟩ := (h.val (some x) u hu).inR _ h3; simp [hNn] at h4
      · rintro z a _ rfl _; exact ⟨_, _, up_same _ _ _, .inl rfl⟩
      · intro a x e h3; simp at e; subst e; obtain ⟨_, h4⟩ := h.own1 (some x) _ h3; simp [hNn] at h4
  | @mv E x =>
    intro R Rf P hT hc hH; cases hT with
    | @ev _ _ _ Γ _ _ ρ _ h hk hP =>
      simp only [chk] at hk; split at hk
      next u hu =>
        simp at hk; obtain ⟨rfl, rfl⟩ := hk
        refine .same (wtRet ?_ (.refl _) hP) hc hH
        obtain ⟨⟨F, h⟩, _⟩ := h
        obtain ⟨a', o, hb⟩ := (h.val (some x) u hu).base
        have nown : u.perm ≠ .own → ∀ a, E x ≠ .own a := by
          intro h3 a h4; have h5 := hb.addr; simp only [ext] at h5; rw [h4] at h5
          simp [Bind.addr] at h5; subst h5; exact h3 (hb.isOwn.2 h4)
        refine ⟨h.reindex (fun j => match j with
          | none => some (some x)
          | some y => if y = x ∧ u.perm ≠ .shr then none else some (some y)) ?_ ?_ (fun _ _ h => h) ?_, by simp⟩
        · intro j a hj; cases j with
          | none => exact ⟨some x, rfl, hj⟩
          | some y =>
            obtain ⟨h3, h4⟩ := restEnv_own hj
            have : y ≠ x := by simpa using h3
            exact ⟨some y, by simp [this], h4⟩
        · intro j e' hj; cases j with
          | none => simp only [ext, Option.some.injEq] at hj; subst hj
                    exact ⟨some x, u, rfl, hu, rfl, fits_refl _, rfl, fun _ h => .inl h⟩
          | some y =>
            obtain ⟨h3, h4⟩ := restCtx_some hj
            by_cases e : y = x
            · subst e; rw [hu] at h3; simp at h3; subst h3
              have h5 := h4 (.head _)
              exact ⟨some y, u, by simp [h5], hu, restEnv_eq (nown (by simp [h5])), fits_refl _, rfl, fun _ h => .inl h⟩
            · exact ⟨some y, e', by simp [e], h3, by simp [ext, restEnv, e], fits_refl _, rfl, fun _ h => .inl h⟩
        · have key : ∀ y i, (if y = x ∧ u.perm ≠ .shr then none else some (some y)) = some i → i = some x →
              y = x ∧ u.perm = .shr := by
            intro y i h3 h4; subst h4; split at h3
            · simp at h3
            · rename_i h5; simp at h3; subst h3
              refine ⟨rfl, ?_⟩
              by_cases h6 : u.perm = .shr
              · exact h6
              · exact absurd ⟨rfl, h6⟩ h5
          have good : u.perm = .shr → (∀ a, ext E .gone (some x) ≠ .own a) ∧
              ∀ e, ext Γ none (some x) = some e → e.perm = .shr := by
            intro h3; refine ⟨nown (by simp [h3]), fun e h4 => ?_⟩
            simp only [ext] at h4; rw [hu] at h4; simp at h4; subst h4; exact h3
          intro j j' i hj hj'; cases j with
          | none => cases j' with
            | none => exact .inl rfl
            | some y' => simp only [Option.some.injEq] at hj; subst hj
                         right; exact good (key y' _ hj' rfl).2
          | some y => cases j' with
            | none => simp only [Option.some.injEq] at hj'; subst hj'
                      right; exact good (key y _ hj rfl).2
            | some y' =>
              left; simp only at hj hj'; split at hj <;> split at hj' <;> simp at hj hj'
              rw [← hj] at hj'; simp at hj'; rw [hj']
      next => simp at hk
  | drop ha =>
    intro R Rf P hT hc hH; cases hT with
    | ev h hk hP =>
      simp only [chk] at hk; split at hk
      next u hu =>
        split at hk
        next h1 =>
          simp at hk; obtain ⟨rfl, rfl⟩ := hk
          have hp : u.perm = .own := by rcases h1 with h1 | h1; exact h1; simp [strict] at h1
          exact .same (wtDrop h hu hp ha (fun R' => hP _ _ R')) hc hH
        next => simp at hk
      next => simp at hk
  | @copy E x b N' H' hcp =>
    intro R Rf P hT hc hH; cases hT with
    | @ev _ _ _ Γ _ _ ρ _ h hk hP =>
      simp only [chk] at hk; split at hk
      next u hu =>
        split at hk
        next hy =>
          simp at hk; obtain ⟨rfl, rfl⟩ := hk
          obtain ⟨⟨F, h⟩, _⟩ := h
          have hv := h.val (some x) u hu
          obtain ⟨R', F', a1, a2, a3, a4, a5, a6, a7⟩ := Cp.ok hcp R Rf _ _ _ _ hv hy hc hH
          have inR' : ∀ i e a, ext Γ none i = some e → F i a → R a ≠ none := by
            intro i e a hi ha; obtain ⟨_, _, h3⟩ := (h.val i e hi).inR a ha; simp [h3]
          have h' := h.mono (R' := R') (fun i e a hi ha => a4 a (inR' i e a hi ha))
            (fun i a hi => a4 a (by obtain ⟨_, h3⟩ := h.own1 i a hi; simp [h3]))
          have live : ∀ a, R a ≠ none → H a ≠ none := by
            intro a ha; cases hr : R a with
            | none => exact absurd hr ha
            | some p => obtain ⟨_, h3, _⟩ := hH.res a p.1 p.2 (jn_l hr); simp [h3]
          have pr := Pers.of_grow a4
          refine ⟨R', wtRet (Post.put (e := ⟨u.ty, .own, _, false⟩) h' a6 ?_ ?_ ?_) pr hP, a1, a2, pr, a3⟩
          · intro y w a hw h3 h4
            rcases a7 a h3 with ⟨h5, _⟩ | ⟨_, o, h5⟩
            · exact absurd h5 (live a (inR' (some y) w a hw h4))
            · exact ⟨o, pr a _ o h5 (.inr rfl)⟩
          · intro z a hz h3 h4
            rcases a7 a h3 with ⟨_, h5⟩ | ⟨h5, o, h6⟩
            · exact h5
            · by_cases hbr : u.ty.bor = true
              · simp only [hbr, if_true] at hz
                obtain ⟨q', o', h7, h8⟩ := h.reg (some x) u z a hu hz h5 h4
                rw [h6] at h7; simp at h7; rcases h8 with rfl | rfl <;> simp at h7
              · have hbr' : u.ty.bor = false := by simpa using hbr
                obtain ⟨q', o', h7, h8⟩ := a6.nobor rfl hbr' (.inl rfl) a h3
                exact ⟨q', o', h7, h8⟩
          · intro a y e h3; subst e
            obtain ⟨a', o', h4⟩ := a6.base
            have h5 := h4.addr; simp [Bind.addr] at h5; subst h5
            obtain ⟨o, h6⟩ := h.own1 (some y) _ h3
            rcases a7 _ h4.mem with ⟨h7, _⟩ | ⟨_, o2, h7⟩
            · exact live _ (by simp [h6]) h7
            · simp [h6] at h7
        next => simp at hk
      next => simp at hk
  | clo =>
    intro R Rf P hT hc hH; cases hT with | ev h hk hP => exact ev_clo h hc hH hk hP
  | callOnce ha hca hco =>
    intro R Rf P hT hc hH; cases hT with | ev h hk hP => exact ev_callOnce h hc hH hk ha hca hco hP
  | call ha hca hco hne =>
    intro R Rf P hT hc hH; cases hT with | ev h hk hP => exact ev_call h hc hH hk ha hca hco hne hP
  | @lett E x a b =>
    intro R Rf P hT hc hH; cases hT with
    | ev h hk hP =>
      simp only [chk] at hk; split at hk
      next t1 Γ1 h1 =>
        split at hk
        · split at hk
          next t2 Γ2 h2 =>
            simp at hk; obtain ⟨rfl, rfl⟩ := hk
            refine .same (.bnd (.ev h h1 (fun _ _ _ _ h => h)) (fun v E' R' hp hq => ?_)) hc hH
            refine .ev (hq.name _) h2 (fun v2 E2 R2 hp2 hq2 => hP _ _ _ (hp.trans hp2) ?_)
            refine hq2.forget (fun y e hy => ?_) (fun _ _ h => h)
            by_cases e1 : y = x
            · subst e1; simp [up_same] at hy
            · rw [up_ne _ _ e1] at hy; exact ⟨hy, rfl⟩
          next => simp at hk
        · simp at hk
      next => simp at hk
  | loan ha =>
    intro R Rf P hT hc hH; cases hT with
    | ev h hk hP =>
      simp only [chk] at hk; split at hk
      next u hu =>
        split at hk
        next hm =>
          split at hk
          next t1 Γ1 h1 =>
            split at hk
            next h2 =>
              split at hk
              next Γ2 h3 =>
                simp at hk; obtain ⟨rfl, rfl⟩ := hk
                exact wtLoan h hc hH hu ha hm h1 (loanOut_strict h2) h3 hP
              next => simp at hk
            next => simp at hk
          next => simp at hk
        next => simp at hk
      next => simp at hk
  | spawn =>
    intro R Rf P hT hc hH; cases hT with | ev h hk hP => exact ev_spawn h hc hH hk hP
  | await ha hca hco hf hr =>
    intro R Rf P hT hc hH; cases hT with | ev h hk hP => exact ev_await h hc hH hk ha hca hco hf hr hP
  | app hg =>
    intro R Rf P hT hc hH; cases hT with | ev h hk hP => exact ev_app hF h hc hH hk hg hP
  | iteL =>
    intro R Rf P hT hc hH; cases hT with
    | ev h hk hP =>
      simp only [chk] at hk; split at hk
      next t1 Γ1 t2 Γ2 h1 h2 =>
        split at hk
        next t ht =>
          simp at hk; obtain ⟨rfl, rfl⟩ := hk
          refine .same (.ev h h1 (fun v E' R' hp hq => hP _ _ _ hp ?_)) hc hH
          obtain ⟨⟨F, hq⟩, hg⟩ := hq
          refine ⟨hq.reindex some (fun j a hj => ⟨j, rfl, hj⟩) ?_ (fun _ _ h => h) (by simp), ?_⟩
          · intro j e' hj; cases j with
            | none =>
              cases t1 <;> cases t2 <;> simp only [joinTy] at ht
              · simp at ht; subst ht; simp [ext] at hj
              · simp at ht
              · simp at ht
              · split at ht
                · simp at ht; subst ht; simp [ext] at hj; subst hj
                  exact ⟨none, _, rfl, rfl, rfl, fits_refl _, rfl, fun z hz => .inl (by simp at hz; exact hz.1)⟩
                · simp at ht
            | some y =>
              simp only [ext, joinCtx] at hj; split at hj
              · exact ⟨some y, e', rfl, hj, rfl, fits_refl _, rfl, fun _ h => .inl h⟩
              · simp at hj
          · rintro rfl; cases t1 with
            | none => exact hg rfl
            | some w => cases t2 <;> simp [joinTy] at ht
        next => simp at hk
      next => simp at hk
  | iteR =>
    intro R Rf P hT hc hH; cases hT with
    | ev h hk hP =>
      simp only [chk] at hk; split at hk
      next t1 Γ1 t2 Γ2 h1 h2 =>
        split at hk
        next t ht =>
          simp at hk; obtain ⟨rfl, rfl⟩ := hk
          refine .same (.ev h h2 (fun v E' R' hp hq => hP _ _ _ hp ?_)) hc hH
          obtain ⟨⟨F, hq⟩, hg⟩ := hq
          refine ⟨hq.reindex some (fun j a hj => ⟨j, rfl, hj⟩) ?_ (fun _ _ h => h) (by simp), ?_⟩
          · intro j e' hj; cases j with
            | none =>
              cases t1 <;> cases t2 <;> simp only [joinTy] at ht
              · simp at ht; subst ht; simp [ext] at hj
              · simp at ht
              · simp at ht
              · split at ht
                · rename_i h3
                  simp at ht; subst ht; simp [ext] at hj; subst hj
                  exact ⟨none, _, rfl, rfl, rfl, by simp only [h3.1]; exact fits_refl _, h3.2.symm,
                    fun z hz => .inl (by simp at hz; exact hz.2)⟩
                · simp at ht
            | some y =>
              simp only [ext, joinCtx] at hj; split at hj
              · rename_i h3; rw [h3] at hj
                exact ⟨some y, e', rfl, hj, rfl, fits_refl _, rfl, fun _ h => .inl h⟩
              · simp at hj
          · rintro rfl; cases t2 with
            | none => exact hg rfl
            | some w => cases t1 <;> simp [joinTy] at ht
        next => simp at hk
      next => simp at hk
  | bnd _ ih =>
    intro R Rf P hT hc hH; cases hT with
    | bnd h1 h2 =>
      obtain ⟨R', a1, a2, a3, a4, a5⟩ := ih h1 hc hH
      exact ⟨R', .bnd a1 (fun v E' R'' hp hq => h2 v E' R'' (a4.trans hp) hq), a2, a3, a4, a5⟩
  | bndRet =>
    intro R Rf P hT hc hH; cases hT with
    | bnd h1 h2 => cases h1 with
      | ret _ h1 => exact .same (h2 _ _ _ (.refl _) h1) hc hH
  | fin _ ih =>
    intro R Rf P hT hc hH; cases hT with
    | @fin _ Rin S _ _ _ _ _ _ _ hL h1 h2 h3 h4 h5 h6 =>
      obtain ⟨R', a1, a2, a3, a4, a5⟩ := ih h1 (hL.compat hc) (hL.hok hc hH)
      obtain ⟨b1, b2, b3, b4, b5⟩ := hL.step hc hH a4 a2 a3 a5
      refine ⟨rest S R R', .fin (S := S) b1 a1 h2 (by rw [rest_in h2]; exact h3) (fun a ha => ?_)
        (fun v E' R'' hp hq => h5 v E' R'' (a4.trans hp) hq) (fun v E' R'' hp hq => ?_), b2, b3, b4, b5⟩
      · obtain ⟨h7, h8⟩ := h4 a ha; exact ⟨h7, by rw [rest_in h7]; exact h8⟩
      · rw [rest_rest]; exact h6 v E' R'' (a4.trans hp) hq
  | @finRet v E x b l d =>
    intro R Rf P hT hc hH; cases hT with
    | @fin _ Rin S _ _ _ _ _ _ _ hL h1 h2 h3 h4 h5 h6 => cases h1 with
      | ret hh hq =>
        obtain ⟨b1, b2, b3, b4, b5⟩ := hL.step hc hH (.refl _) (hL.compat hc) (hL.hok hc hH) (.refl _ _)
        have h7 := h6 _ _ _ (.refl _) hq
        have hl : rest S R Rin l = some (.own, .tok) := by rw [rest_in h2]; exact h3
        obtain ⟨c, k1, k2, k3⟩ := b3.res l _ _ (jn_l hl)
        have hfl : Rf l = none := by have := b2 l; rw [hl] at this; simpa using this
        have hkill : kill H l = up H l (some { c with live := false, runs := c.runs }) := by
          funext b; simp only [kill, up, k1, Option.map_some]
        refine ⟨_, h7, ?_, ?_, ?_, ?_⟩
        · intro b; by_cases e : b = l
          · subst e; exact .inl (up_same _ _ _)
          · rw [up_ne _ _ e]; exact b2 b
        · rw [hkill]; refine b3.dead k1 (by rw [jn_l hl]; simp) (fun h8 => by rw [k2] at h8; exact h8.elim)
            (jn_none.2 ⟨up_same _ _ _, hfl⟩) (fun b e => .inl ?_)
          simp only [jn, up_ne _ _ e]
        · intro b q o h8 hq'
          have e : b ≠ l := by intro e; subst e; rw [h3] at h8; simp at h8; rcases hq' with rfl | rfl <;> simp at h8
          rw [up_ne _ _ e]; exact b4 b q o h8 hq'
        · rw [hkill]; intro p w hp; exact .inl (HOwn.dead k1 hp).1
  | aft _ ih =>
    intro R Rf P hT hc hH; cases hT with
    | @aft _ R1 R2 _ _ _ _ hR hc' h1 h2 h3 =>
      subst hR; rw [jn_assoc] at hH
      obtain ⟨c1, c2⟩ := hc'.assoc hc
      obtain ⟨R1', a1, a2, a3, a4, a5⟩ := ih h2 c1 hH
      obtain ⟨c3, c4⟩ := a2.assoc' c2
      refine ⟨jn R1' R2, .aft rfl c3 h1 a1 (fun u E' R'' hp hcc hq => h3 u E' R'' (a4.trans hp) hcc hq),
        c4, by rw [jn_assoc]; exact a3, a4.jn c3, a5.jn⟩
  | aftRet =>
    intro R Rf P hT hc hH; cases hT with
    | aft hR hc' h1 h2 h3 => cases h2 with
      | ret _ hq => subst hR; exact .same (h3 _ _ _ (.refl _) hc' hq) hc hH
  | @drp a c as v E hca =>
    intro R Rf P hT hc hH; cases hT with
    | @drp _ R1 R2 _ D _ _ _ hR hc' hd hh hP =>
      subst hR; rw [jn_assoc] at hH
      obtain ⟨c1, c2⟩ := hc'.assoc hc
      cases hd with
      | @cons ty _ F _ G h1 h2 h3 =>
        obtain ⟨a', o, hb⟩ := h1.base
        have ea := hb.addr; simp [Bind.addr] at ea; subst ea
        obtain ⟨c0, l1, l2, l3⟩ := hH.res _ _ _ (jn_l hb.res)
        rw [hca] at l1; simp at l1; subst l1
        obtain ⟨R1', b1, b2, b3, b4, b5, b6, b7, b8⟩ := openIt (n := c.runs) c1 hH h1 hca
          (fun h4 => (hH.once _ _ hca h4).1)
        have hkill : kill H a = up H a (some { c with live := false, runs := c.runs }) := by
          funext b; simp only [kill, up, hca, Option.map_some]
        obtain ⟨c3, c4⟩ := b1.assoc' c2
        have h2' : DL Δ R1' as G := h2.congr (fun b hg => b5 b
          (by rintro rfl; obtain ⟨o', h4⟩ := h3 b hb.mem hg; rw [hb.res] at h4; simp at h4)
          (by rintro ⟨o', h4, h5⟩; obtain ⟨o'', h6⟩ := h3 b h5 hg; simp [h4] at h6))
        have : ∃ D', DL Δ R1' (c.obj.owned ++ as) D' := by
          cases hobj : c.obj with
          | clo k caps C body =>
            obtain ⟨ec, G', d1, d2, d3, d4, _⟩ := b8 _ _ _ _ hobj
            obtain ⟨D1, e1, e2⟩ := DL.caps d4 d1 d3
            obtain ⟨D', e3, _⟩ := e1.append h2' (fun b hx hy => by
              obtain ⟨y, hy1, hy2⟩ := e2 b hx
              obtain ⟨o', h4⟩ := h3 b (d2 y hy1 b hy2).1 hy
              exact ⟨o', b3 b _ o' h4 (.inr rfl)⟩)
            exact ⟨D', e3⟩
          | _ => exact ⟨G, h2'⟩
        obtain ⟨D', hD'⟩ := this
        exact ⟨jn R1' R2, .drp rfl c3 hD' hh (fun R'' hp hcc => hP R'' (b3.trans hp) hcc),
          c4, by rw [jn_assoc, hkill]; exact b2, b3.jn c3, by rw [hkill]; exact b4.jn⟩
  | drpNil =>
    intro R Rf P hT hc hH; cases hT with
    | @drp _ R1 R2 _ D _ _ _ hR hc' hd hh hP =>
      subst hR
      refine .same (.ret ⟨fun i a hi => ?_, hh.2⟩ (hP _ (.refl _) hc')) hc hH
      obtain ⟨o, h⟩ := hh.1 i a hi; exact ⟨o, jn_r hc' h⟩
  | frm _ ih =>
    intro R Rf P hT hc hH; cases hT with
    | @frm _ Rl S R1 R2 _ _ _ _ _ _ hL hR hc' h1 h2 h3 h4 h5 =>
      subst hR
      have hH1 := hL.hok hc hH; rw [jn_assoc] at hH1
      obtain ⟨c1, c2⟩ := hc'.assoc (hL.compat hc)
      obtain ⟨R1', a1, a2, a3, a4, a5⟩ := ih h1 c1 hH1
      obtain ⟨c3, c4⟩ := a2.assoc' c2
      obtain ⟨b1, b2, b3, b4, b5⟩ := hL.step hc hH (a4.jn c3) c4 (by rw [jn_assoc]; exact a3) a5.jn
      refine ⟨_, .frm (S := S) b1 rfl c3 a1 ⟨fun i a hi => ?_, h2.2⟩ h3 h4 (fun v E' R'' hp hcc hq => ?_), b2, b3, b4, b5⟩
      · by_cases hs : S a
        · rw [rest_in hs]; exact h2.1 i a hi
        · rcases h3 i a hi with h6 | ⟨o, h6⟩
          · exact absurd h6 hs
          · rw [rest_out hs]; exact ⟨o, jn_r c3 h6⟩
      · rw [rest_rest]; exact h5 v E' R'' (a4.trans hp) hcc hq
  | frmRet =>
    intro R Rf P hT hc hH; cases hT with
    | @frm _ Rl S R1 R2 _ _ _ _ _ _ hL hR hc' h1 h2 h3 h4 h5 => cases h1 with
      | ret _ hq =>
        subst hR
        obtain ⟨b1, b2, b3, b4, b5⟩ := hL.step hc hH (.refl _) (hL.compat hc) (hL.hok hc hH) (.refl _ _)
        exact ⟨_, h5 _ _ _ (.refl _) hc' hq, b2, b3, b4, b5⟩
  | parL _ ih =>
    intro R Rf P hT hc hH; cases hT with
    | @par _ R1 R2 _ _ _ _ _ hR hc' h1 h2 h3 =>
      subst hR; rw [jn_assoc] at hH
      obtain ⟨c1, c2⟩ := hc'.assoc hc
      obtain ⟨R1', a1, a2, a3, a4, a5⟩ := ih h1 c1 hH
      obtain ⟨c3, c4⟩ := a2.assoc' c2
      exact ⟨jn R1' R2, .par rfl c3 a1 h2 (fun v E' R3 R4 hp hp' => h3 v E' R3 R4 (a4.trans hp) hp'),
        c4, by rw [jn_assoc]; exact a3, a4.jn c3, a5.jn⟩
  | parR _ ih =>
    intro R Rf P hT hc hH; cases hT with
    | @par _ R1 R2 _ _ _ _ _ hR hc' h1 h2 h3 =>
      subst hR; rw [jn_comm hc'] at hH hc ⊢; rw [jn_assoc] at hH
      obtain ⟨c1, c2⟩ := hc'.symm.assoc hc
      obtain ⟨R2', a1, a2, a3, a4, a5⟩ := ih h2 c1 hH
      obtain ⟨c3, c4⟩ := a2.assoc' c2
      exact ⟨jn R2' R1, .par (jn_comm c3) c3.symm h1 a1
        (fun v E' R3 R4 hp hp' => h3 v E' R3 R4 hp (a4.trans hp')),
        c4, by rw [jn_assoc]; exact a3, a4.jn c3, a5.jn⟩
  | @parEnd c v E U a r hv hr =>
    intro R Rf P hT hc hH; cases hT with
    | @par _ R1 R2 _ _ _ _ _ hR hc' h1 h2 h3 => cases h1 with
      | ret _ hq =>
        subst hR; rw [jn_assoc] at hH
        obtain ⟨c1, c2⟩ := hc'.assoc hc
        obtain ⟨a', rfl, h4⟩ := hq
        simp [Bind.addr] at hv; subst hv
        let R1' : Res := up R1 a' none
        have hn : jn R2 Rf a' = none := by have := c1 a'; rw [h4] at this; simpa using this
        have c1' : Compat R1' (jn R2 Rf) := by
          intro b; by_cases e : b = a'
          · subst e; exact .inl (up_same _ _ _)
          · simp only [R1', up_ne _ _ e]; exact c1 b
        have pr : Pers R1 R1' := by
          intro b q o h5 hq
          simp only [R1']; rw [up_ne]; exact h5
          rintro rfl; rw [h4] at h5; simp at h5; rcases hq with rfl | rfl <;> simp at h5
        obtain ⟨g1, g2⟩ := HOK.done (R' := jn R1' (jn R2 Rf)) hH hr (jn_l h4)
          (jn_none.2 ⟨up_same _ _ _, hn⟩) (fun b e => by simp only [jn, R1', up_ne _ _ e])
        obtain ⟨c3, c4⟩ := c1'.assoc' c2
        refine ⟨jn R1' R2, .par rfl c3 .over h2 (fun v E' R3 R4 hp hp' => h3 v E' R3 R4 (pr.trans hp) hp'),
          c4, by rw [jn_assoc]; exact g1, pr.jn c3, ?_⟩
        intro p w hp; rcases g2 p w hp with h5 | rfl
        · exact .inl h5
        · exact .inr (.inl ⟨_, jn_l h4⟩)
  | parRet =>
    intro R Rf P hT hc hH; cases hT with
    | par hR hc' h1 h2 h3 => cases h2 with
      | ret _ hq => subst hR; exact .same (h3 _ _ _ _ (.refl _) (.refl _) hc' hq) hc hH

/-! ## 6. Main theorems -/

/-- the invariant, for a whole state -/
def Good (Δ : List FnDef) (N : Nat) (H : Heap) (T : Tree) : Prop :=
  ∃ R, WT Δ R T (fun _ _ _ => True) ∧ HOK N H (jn R (fun _ => none))

theorem accepted_good {main N H T} (ha : accepted strict Δ main = true) (hr : Reach Δ main N H T) :
    Good Δ N H T := by
  simp only [accepted, Bool.and_eq_true, List.all_eq_true] at ha
  have hF : FnsOK Δ := fun g fd h => ha.1 fd (List.mem_of_getElem? h)
  obtain ⟨⟨t, Γ'⟩, hk⟩ := Option.isSome_iff_exists.1 ha.2
  have compat : ∀ R : Res, Compat R (fun _ => none) := fun R a => .inr (.inl rfl)
  have start : ∀ {N H T N' H' T'}, Steps Δ N H T N' H' T' → Good Δ N H T → Good Δ N' H' T' := by
    intro N H T N' H' T' hs hg
    induction hs with
    | refl => exact hg
    | tail _ h ih =>
      obtain ⟨R, h1, h2⟩ := ih
      obtain ⟨R', h3, _, h4, _⟩ := preserve hF h h1 (compat R) h2; exact ⟨R', h3, h4⟩
  refine start hr ⟨fun _ => none, .ev (ρ := fun _ _ => False) (Γ := C0) ?_ hk (fun _ _ _ _ _ => trivial), ?_⟩
  · refine ⟨⟨fun _ _ => False, ?_, ?_, ?_, ?_, ?_⟩, fun _ => rfl⟩
    · intro i a h; cases i <;> simp [ext, E0] at h
    · intro i j a h; cases i <;> simp [ext, E0] at h
    · intro i e h; cases i <;> simp [ext, C0] at h
    · intro i j e e' _ h; cases i <;> simp [ext, C0] at h
    · intro i e z a h; cases i <;> simp [ext, C0] at h
  · have no : ∀ p v, ¬ HOwn H0 p v := by rintro p v ⟨c, h, _⟩; simp [H0] at h
    refine ⟨fun _ _ => rfl, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
    · intro a q o h; simp [jn] at h
    · intro a c h; simp [H0] at h
    · intro p v o h; exact absurd h (no p v)
    · intro p p' v h; exact absurd h (no p v)
    · intro p v h; exact absurd h (no p v)
    · intro a c f r v h; simp [H0] at h
    · intro a a' c c' f h; simp [H0] at h
    · intro a c f h; simp [H0] at h
end

section Main
variable {Δ : List FnDef} {main : Exp} {N : Nat} {H : Heap} {T : Tree}

/-- No task is ever about to use a dead value, a dead name, or a loan whose cleanup has begun. -/
theorem no_dead_use (ha : accepted strict Δ main = true) (hr : Reach Δ main N H T) : ¬ DeadUse H T := by
  obtain ⟨R, h1, h2⟩ := accepted_good ha hr; exact h1.noDead (fun a => .inr (.inl rfl)) h2

/-- Every value has at most one owner: a name, a value being handed on, something queued to be
    dropped, a closure that captured it, or a future whose result it is. -/
theorem one_owner (ha : accepted strict Δ main = true) (hr : Reach Δ main N H T) : ¬ TwoOwners H T := by
  obtain ⟨R, h1, h2⟩ := accepted_good ha hr
  obtain ⟨h3, h4⟩ := h1.holds_own
  rintro ⟨p, q, a, hne, hp, hq⟩
  cases p with
  | inl p => cases q with
    | inl q => exact hne (by rw [h4 p q a hp hq])
    | inr q => obtain ⟨o, h5⟩ := h3 p a hp; exact h2.own_ne q a o hq (jn_l h5)
  | inr p => cases q with
    | inl q => obtain ⟨o, h5⟩ := h3 q a hq; exact h2.own_ne p a o hp (jn_l h5)
    | inr q => exact hne (by rw [h2.own_u p q a hp hq])

/-- Two callers are never inside one `mut` closure. -/
theorem mut_alone (ha : accepted strict Δ main = true) (hr : Reach Δ main N H T) : ¬ TwoInside H T := by
  obtain ⟨R, h1, h2⟩ := accepted_good ha hr
  rintro ⟨p, q, a, c, hne, hp, hq, hc, hk⟩
  rcases h1.in_mut.2 p q a hp hq with h | ⟨_, o, h3, h4⟩
  · exact hne h
  · obtain ⟨c', h5, h6, _⟩ := h2.res a _ _ (jn_l h3)
    rw [hc] at h5; simp at h5; subst h5; exact h4 (h6 ▸ hk)

/-- No `once` body is started twice. -/
theorem once_once (ha : accepted strict Δ main = true) (hr : Reach Δ main N H T) : ¬ OnceTwice H := by
  obtain ⟨R, h1, h2⟩ := accepted_good ha hr
  rintro ⟨a, c, hc, hk, hn⟩; have := (h2.once a c hc hk).1; omega

theorem Cp.old {N H j N' H'} (h : Cp N H j N' H') : N ≤ N' ∧ ∀ a, a < N → H' a = H a := by
  induction h with
  | dat | fut => exact ⟨Nat.le_succ _, fun a ha => up_ne _ _ (Nat.ne_of_lt ha)⟩
  | clo _ _ _ _ ih =>
    refine ⟨Nat.le_succ_of_le ih.1, fun a ha => ?_⟩
    rw [up_ne _ _ (Nat.ne_of_lt (Nat.lt_of_lt_of_le ha ih.1)), ih.2 a ha]
  | nil => exact ⟨Nat.le_refl _, fun _ _ => rfl⟩
  | own _ _ _ ih1 ih2 =>
    exact ⟨Nat.le_trans ih1.1 ih2.1, fun a ha => by
      rw [ih2.2 a (Nat.lt_of_lt_of_le ha ih1.1), ih1.2 a ha]⟩
  | bor _ _ ih => exact ih

/-- What is dead stays dead, so with `no_dead_use` a loan is never used again once its cleanup began. -/
theorem dead_stays {N H T N' H' T' a} (hs : Step Δ N H T N' H' T') (hd : ∀ b, N ≤ b → H b = none)
    (hx : H a ≠ none) (ha : ¬ liveA H a) : ¬ liveA H' a := by
  have lt : a < N := Nat.lt_of_not_le fun h => hx (hd a h)
  have new : ∀ {o} {H1 : Heap} {M}, a < M → ¬ liveA H1 a → ¬ liveA (up H1 M (some (.mk0 o))) a := by
    intro o H1 M h h1 ⟨c, h2, h3⟩; rw [up_ne _ _ (Nat.ne_of_lt h)] at h2; exact h1 ⟨c, h2, h3⟩
  have ch : ∀ {b c c'}, H b = some c → (c'.live = true → c.live = true) → ¬ liveA (up H b (some c')) a := by
    rintro b c c' h h1 ⟨c2, h2, h3⟩
    by_cases e : a = b
    · subst e; rw [up_same] at h2; simp at h2; subst h2; exact ha ⟨c, h, h1 h3⟩
    · rw [up_ne _ _ e] at h2; exact ha ⟨c2, h2, h3⟩
  have kl : ∀ b, ¬ liveA (kill H b) a := by
    rintro b ⟨c, h2, h3⟩; simp only [kill] at h2; split at h2
    · cases h : H b <;> simp [h] at h2; subst h2; simp at h3
    · exact ha ⟨c, h2, h3⟩
  induction hs with
  | new | clo | loan => exact new lt ha
  | spawn => exact new (Nat.lt_succ_of_lt lt) (new lt ha)
  | copy h => rintro ⟨c, h1, h2⟩; rw [h.old.2 a lt] at h1; exact ha ⟨c, h1, h2⟩
  | callOnce _ h => exact ch h (by simp)
  | call _ h | parEnd _ h => exact ch h (by simp)
  | await | finRet | drp => exact kl _
  | bnd _ ih | fin _ ih | aft _ ih | frm _ ih | parL _ ih | parR _ ih => exact ih
  | _ => exact ha

/-- When a waiting cleanup is next, the value leaving the block holds nothing of its loan. -/
theorem cleanup_waits (ha : accepted strict Δ main = true) (hr : Reach Δ main N H T) :
    ¬ EarlyCleanup H T := by
  obtain ⟨R, h1, h2⟩ := accepted_good ha hr; exact h1.noEarly (fun a => .inr (.inl rfl)) h2

/-- Two tasks are never both about to touch one thing when one of them changes it. -/
theorem no_race (ha : accepted strict Δ main = true) (hr : Reach Δ main N H T) : ¬ T.race := by
  obtain ⟨R, h1, h2⟩ := accepted_good ha hr; exact h1.noRace

end Main

/-! ## 7. Running programs

An executable machine. `run_sound` ties it to `Step`, so each run below is a real one. -/

mutual
def cpOne : Nat → Nat → Heap → Bind → Option (Nat × Heap × Bind)
  | 0, _, _, _ => none
  | k+1, N, H, b => match b.addr with
    | none => none
    | some a => match H a with
      | none => none
      | some c => match c.obj with
        | .dat => some (N+1, up H N (some (.mk0 .dat)), .own N)
        | .fut f => some (N+1, up H N (some (.mk0 (.fut f))), .own N)
        | .clo q caps C body => match cpMany k N H caps C with
          | none => none
          | some (N', H', C') => some (N'+1, up H' N' (some (.mk0 (.clo q caps C' body))), .own N')
        | _ => none
def cpMany : Nat → Nat → Heap → List Var → Env → Option (Nat × Heap × Env)
  | 0, _, _, _, _ => none
  | _+1, N, H, [], _ => some (N, H, fun _ => .gone)
  | k+1, N, H, y :: ys, C => match C y with
    | .gone => none
    | .own a => match cpOne k N H (.own a) with
      | none => none
      | some (N1, H1, b) => match cpMany k N1 H1 ys C with
        | none => none
        | some (N2, H2, C') => some (N2, H2, up C' y b)
    | .bor a ls => match cpMany k N H ys C with
      | none => none
      | some (N2, H2, C') => some (N2, H2, up C' y (.bor a ls))
end

theorem cp_sound : ∀ k,
    (∀ N H b N' H' b', cpOne k N H b = some (N', H', b') → Cp N H (.one b b') N' H') ∧
    (∀ N H xs C N' H' C', cpMany k N H xs C = some (N', H', C') → Cp N H (.many xs C C') N' H') := by
  intro k; induction k with
  | zero => exact ⟨by intros; simp_all [cpOne], by intros; simp_all [cpMany]⟩
  | succ k ih =>
    refine ⟨?_, ?_⟩
    · intro N H b N' H' b' h
      simp only [cpOne] at h
      split at h
      · simp at h
      · rename_i a ha; split at h
        · simp at h
        · rename_i c hc; split at h
          · rename_i ho; simp at h; obtain ⟨rfl, rfl, rfl⟩ := h; exact .dat ha hc ho
          · rename_i f ho; simp at h; obtain ⟨rfl, rfl, rfl⟩ := h; exact .fut ha hc ho
          · rename_i q caps C body ho; split at h
            · simp at h
            · rename_i N1 H1 C1 h1; simp at h; obtain ⟨rfl, rfl, rfl⟩ := h
              exact .clo ha hc ho (ih.2 _ _ _ _ _ _ _ h1)
          · simp at h
    · intro N H xs C N' H' C' h
      cases xs with
      | nil => simp [cpMany] at h; obtain ⟨rfl, rfl, rfl⟩ := h; exact .nil
      | cons y ys =>
        simp only [cpMany] at h; split at h
        · simp at h
        · rename_i a ha; split at h
          · simp at h
          · rename_i N1 H1 b h1; split at h
            · simp at h
            · rename_i N2 H2 C2 h2; simp at h; obtain ⟨rfl, rfl, rfl⟩ := h
              exact .own ha (ih.1 _ _ _ _ _ _ h1) (ih.2 _ _ _ _ _ _ _ h2)
        · rename_i a ls ha; split at h
          · simp at h
          · rename_i N2 H2 C2 h2; simp at h; obtain ⟨rfl, rfl, rfl⟩ := h
            rw [← ha]; exact .bor ha (ih.2 _ _ _ _ _ _ _ h2)

abbrev St := Nat × Heap × Tree

/-- One step. `o` settles what is open: the branch of an `ite`, and which side of a `par` goes first. -/
def next (Δ : List FnDef) (o : Bool) (N : Nat) (H : Heap) : Tree → Option St
  | .ev E .nil => some (N, H, .ret .gone E)
  | .ev E .new => some (N+1, up H N (some (.mk0 .dat)), .ret (.own N) E)
  | .ev E (.mv x) => some (N, H, .ret (E x) (restEnv E [x]))
  | .ev E (.acc _ _) => some (N, H, .ret .gone E)
  | .ev E (.drop x) => match (E x).addr with
    | some a => some (N, H, .drp [a] .gone (up E x .gone)) | none => none
  | .ev E (.copy x) => match cpOne 20 N H (E x) with
    | some (N', H', b) => some (N', H', .ret b E) | none => none
  | .ev E (.clo k caps body) => some (N+1, up H N (some (.mk0 (.clo k caps (capEnv caps E) body))),
      .ret (.own N) (restEnv E caps))
  | .ev E (.call k' x) => match (E x).addr with
    | none => none
    | some a => match H a with
      | none => none
      | some c => match c.obj with
        | .clo k caps C body =>
          if k' = .once ∧ k = .once then
            some (N, up H a (some { c with live := false, runs := c.runs + 1 }),
              .frm none (.ev (capEnv caps C) body) (up E x .gone) [])
          else some (N, up H a (some { c with runs := c.runs + 1 }),
              .frm (some a) (.ev (lendEnv caps C) body) (if k' = .once then up E x .gone else E)
                (if k' = .once then [a] else []))
        | _ => none
  | .ev E (.lett x a b) => some (N, H, .bnd (.ev E a) x b)
  | .ev E (.loan _ x e d) => match (E x).addr with
    | some a => some (N+1, up H N (some (.mk0 .tok)),
        .fin (.ev (up E x (.bor a (N :: (E x).toks))) e) x (E x) N d)
    | none => none
  | .ev E (.spawn caps a f b) => some (N+2, up (up H N (some (.mk0 .box))) (N+1) (some (.mk0 (.fut N))),
      .par N (.ev (capEnv caps E) a) (.ev (up (restEnv E caps) f (.own (N+1))) b))
  | .ev E (.await x) => match (E x).addr with
    | none => none
    | some a => match H a with
      | none => none
      | some c => match c.obj with
        | .fut f => match H f with
          | none => none
          | some r => match r.res with
            | none => none
            | some v => some (N, kill H a, .ret (.own v) (up E x .gone))
        | _ => none
  | .ev E (.app g xs) => match Δ[g]? with
    | some fd => some (N, H, .frm none (.ev (argEnv E xs) fd.body) (restEnv E xs) []) | none => none
  | .ev E (.ite a b) => some (N, H, .ev E (if o then a else b))
  | .ret _ _ | .over => none
  | .bnd (.ret v E) x e => some (N, H, .ev (up E x v) e)
  | .bnd T x e => (next Δ o N H T).map fun s => (s.1, s.2.1, .bnd s.2.2 x e)
  | .fin (.ret v E) x b l d => some (N, kill H l, .aft v (.ev (up E x b) d))
  | .fin T x b l d => (next Δ o N H T).map fun s => (s.1, s.2.1, .fin s.2.2 x b l d)
  | .aft v (.ret _ E) => some (N, H, .ret v E)
  | .aft v T => (next Δ o N H T).map fun s => (s.1, s.2.1, .aft v s.2.2)
  | .drp [] v E => some (N, H, .ret v E)
  | .drp (a :: as) v E => match H a with
    | some c => some (N, kill H a, .drp (c.obj.owned ++ as) v E) | none => none
  | .frm _ (.ret v _) E as => some (N, H, .drp as v E)
  | .frm c T E as => (next Δ o N H T).map fun s => (s.1, s.2.1, .frm c s.2.2 E as)
  | .par c .over (.ret v E) => some (N, H, .ret v E)
  | .par c .over U => (next Δ o N H U).map fun s => (s.1, s.2.1, .par c .over s.2.2)
  | .par c (.ret v E) U => match v.addr, H c with
    | some a, some r => some (N, up H c (some { r with res := some a }), .par c .over U)
    | _, _ => none
  | .par c T U =>
    let l := (next Δ o N H T).map fun s => (s.1, s.2.1, Tree.par c s.2.2 U)
    let r := (next Δ o N H U).map fun s => (s.1, s.2.1, Tree.par c T s.2.2)
    if o then (match l with | some s => some s | none => r) else (match r with | some s => some s | none => l)

theorem next_sound {Δ o N H} : ∀ {T N' H' T'}, next Δ o N H T = some (N', H', T') →
    Step Δ N H T N' H' T' := by
  intro T; induction T with
  | ev E e =>
    intro N' H' T' h
    cases e <;> simp only [next] at h
    case nil => simp at h; obtain ⟨rfl, rfl, rfl⟩ := h; exact .nil
    case new => simp at h; obtain ⟨rfl, rfl, rfl⟩ := h; exact .new
    case mv => simp at h; obtain ⟨rfl, rfl, rfl⟩ := h; exact .mv
    case acc => simp at h; obtain ⟨rfl, rfl, rfl⟩ := h; exact .acc
    case clo => simp at h; obtain ⟨rfl, rfl, rfl⟩ := h; exact .clo
    case lett => simp at h; obtain ⟨rfl, rfl, rfl⟩ := h; exact .lett
    case spawn => simp at h; obtain ⟨rfl, rfl, rfl⟩ := h; exact .spawn
    case ite => simp at h; obtain ⟨rfl, rfl, rfl⟩ := h; cases o; exact .iteR; exact .iteL
    case drop => split at h
                 · rename_i ha; simp at h; obtain ⟨rfl, rfl, rfl⟩ := h; exact .drop ha
                 · simp at h
    case loan => split at h
                 · rename_i ha; simp at h; obtain ⟨rfl, rfl, rfl⟩ := h; exact .loan ha
                 · simp at h
    case app => split at h
                · rename_i ha; simp at h; obtain ⟨rfl, rfl, rfl⟩ := h; exact .app ha
                · simp at h
    case copy => split at h
                 · rename_i ha; simp at h; obtain ⟨rfl, rfl, rfl⟩ := h
                   exact .copy ((cp_sound 20).1 _ _ _ _ _ _ ha)
                 · simp at h
    case await =>
      split at h; · simp at h
      rename_i a ha; split at h; · simp at h
      rename_i c hc; split at h
      · rename_i f ho; split at h; · simp at h
        rename_i r hr; split at h; · simp at h
        rename_i v hv; simp at h; obtain ⟨rfl, rfl, rfl⟩ := h; exact .await ha hc ho hr hv
      · simp at h
    case call k' x =>
      split at h; · simp at h
      rename_i a ha; split at h; · simp at h
      rename_i c hc; split at h
      · rename_i k caps C body ho; split at h
        · rename_i hk; obtain ⟨rfl, rfl⟩ := hk
          simp at h; obtain ⟨rfl, rfl, rfl⟩ := h; exact .callOnce ha hc ho
        · rename_i hk; simp only [Option.some.injEq, Prod.mk.injEq] at h
          obtain ⟨rfl, rfl, rfl⟩ := h
          refine .call ha hc ho ?_
          by_cases h1 : k' = .once
          · exact .inr fun h2 => hk ⟨h1, h2⟩
          · exact .inl h1
      · simp at h
  | ret | over => intro N' H' T' h; simp [next] at h
  | bnd T x e ih =>
    intro N' H' T' h; cases T <;> simp only [next] at h
    case ret => simp at h; obtain ⟨rfl, rfl, rfl⟩ := h; exact .bndRet
    all_goals
      simp only [Option.map_eq_some_iff] at h; obtain ⟨⟨_, _, _⟩, h1, h2⟩ := h
      simp at h2; obtain ⟨rfl, rfl, rfl⟩ := h2; exact .bnd (ih h1)
  | fin T x b l d ih =>
    intro N' H' T' h; cases T <;> simp only [next] at h
    case ret => simp at h; obtain ⟨rfl, rfl, rfl⟩ := h; exact .finRet
    all_goals
      simp only [Option.map_eq_some_iff] at h; obtain ⟨⟨_, _, _⟩, h1, h2⟩ := h
      simp at h2; obtain ⟨rfl, rfl, rfl⟩ := h2; exact .fin (ih h1)
  | aft v T ih =>
    intro N' H' T' h; cases T <;> simp only [next] at h
    case ret => simp at h; obtain ⟨rfl, rfl, rfl⟩ := h; exact .aftRet
    all_goals
      simp only [Option.map_eq_some_iff] at h; obtain ⟨⟨_, _, _⟩, h1, h2⟩ := h
      simp at h2; obtain ⟨rfl, rfl, rfl⟩ := h2; exact .aft (ih h1)
  | drp as v E =>
    intro N' H' T' h; cases as <;> simp only [next] at h
    · simp at h; obtain ⟨rfl, rfl, rfl⟩ := h; exact .drpNil
    · split at h
      · rename_i hc; simp at h; obtain ⟨rfl, rfl, rfl⟩ := h; exact .drp hc
      · simp at h
  | frm c T E as ih =>
    intro N' H' T' h; cases T <;> simp only [next] at h
    case ret => simp at h; obtain ⟨rfl, rfl, rfl⟩ := h; exact .frmRet
    all_goals
      simp only [Option.map_eq_some_iff] at h; obtain ⟨⟨_, _, _⟩, h1, h2⟩ := h
      simp at h2; obtain ⟨rfl, rfl, rfl⟩ := h2; exact .frm (ih h1)
  | par c T U ih1 ih2 =>
    intro N' H' T' h
    have R : ∀ {s : St}, (next Δ o N H U).map (fun s => (s.1, s.2.1, Tree.par c T s.2.2)) = some s →
        Step Δ N H (.par c T U) s.1 s.2.1 s.2.2 := by
      intro s h1; simp only [Option.map_eq_some_iff] at h1; obtain ⟨⟨_, _, _⟩, h1, h2⟩ := h1
      subst h2; exact .parR (ih2 h1)
    have L : ∀ {s : St}, (next Δ o N H T).map (fun s => (s.1, s.2.1, Tree.par c s.2.2 U)) = some s →
        Step Δ N H (.par c T U) s.1 s.2.1 s.2.2 := by
      intro s h1; simp only [Option.map_eq_some_iff] at h1; obtain ⟨⟨_, _, _⟩, h1, h2⟩ := h1
      subst h2; exact .parL (ih1 h1)
    cases T
    case over =>
      cases U <;> simp only [next] at h
      case ret => simp at h; obtain ⟨rfl, rfl, rfl⟩ := h; exact .parRet
      all_goals exact R (s := (N', H', T')) h
    case ret =>
      simp only [next] at h; split at h
      · rename_i ha hr; simp at h; obtain ⟨rfl, rfl, rfl⟩ := h; exact .parEnd ha hr
      · simp at h
    all_goals
      simp only [next] at h; split at h
      · split at h
        · rename_i h1; simp only [Option.some.injEq] at h; subst h; exact L h1
        · exact R (s := (N', H', T')) h
      · split at h
        · rename_i h1; simp only [Option.some.injEq] at h; subst h; exact R h1
        · exact L (s := (N', H', T')) h

def runs (Δ : List FnDef) : List Bool → St → Option St
  | [], s => some s
  | o :: os, s => match next Δ o s.1 s.2.1 s.2.2 with | some s' => runs Δ os s' | none => none

theorem Steps.trans {Δ N H T N1 H1 T1 N2 H2 T2} (h : Steps Δ N H T N1 H1 T1)
    (h' : Steps Δ N1 H1 T1 N2 H2 T2) : Steps Δ N H T N2 H2 T2 := by
  induction h' with | refl => exact h | tail _ s ih => exact .tail ih s

theorem run_sound {Δ} : ∀ {os s s'}, runs Δ os s = some s' →
    Steps Δ s.1 s.2.1 s.2.2 s'.1 s'.2.1 s'.2.2 := by
  intro os; induction os with
  | nil => intro s s' h; simp [runs] at h; subst h; exact .refl
  | cons o os ih =>
    intro s s' h; simp only [runs] at h; split at h
    · rename_i s1 h1; exact Steps.trans (.tail .refl (next_sound h1)) (ih h)
    · simp at h

/-- after the schedule `os` of `main`, `p` holds -/
def after (Δ : List FnDef) (main : Exp) (os : List Bool) (p : St → Bool) : Bool :=
  match runs Δ os (0, H0, .ev E0 main) with | some s => p s | none => false

theorem after_reach {Δ main os p} (h : after Δ main os p = true) :
    ∃ N H T, Reach Δ main N H T ∧ p (N, H, T) = true := by
  simp only [after] at h; split at h
  · rename_i s h1; exact ⟨s.1, s.2.1, s.2.2, run_sound h1, h⟩
  · simp at h

/-! Tests for the bad states; each implies the real thing. -/

def liveB (H : Heap) (a : Addr) : Bool := match H a with | some c => c.live | none => false
theorem liveB_iff {H a} : liveB H a = true ↔ liveA H a := by
  simp only [liveB, liveA]; cases H a <;> simp
def usableB (H : Heap) (b : Bind) : Bool :=
  match b.addr with | some a => liveB H a && b.toks.all (liveB H) | none => false

def deadB (H : Heap) : Tree → Bool
  | .ev E e => e.uses.any fun x => !usableB H (E x)
  | .bnd T _ _ | .fin T _ _ _ _ | .aft _ T | .frm _ T _ _ => deadB H T
  | .drp as _ _ => as.any fun a => !liveB H a
  | .par _ T U => deadB H T || deadB H U
  | _ => false

theorem deadB_sound {H T} (h : deadB H T = true) : DeadUse H T := by
  induction T with
  | ev E e =>
    simp only [deadB, List.any_eq_true] at h; obtain ⟨x, h1, h2⟩ := h
    refine .inl ⟨x, h1, ?_⟩
    rintro ⟨a, h3, h4, h5⟩
    simp only [usableB, h3, Bool.not_eq_true', Bool.and_eq_false_iff] at h2
    rcases h2 with h2 | h2
    · rw [liveB_iff.2 h4] at h2; simp at h2
    · have : (E x).toks.all (liveB H) = true := List.all_eq_true.2 fun t ht => liveB_iff.2 (h5 t ht)
      rw [this] at h2; simp at h2
  | ret | over => simp [deadB] at h
  | bnd _ _ _ ih | fin _ _ _ _ _ ih | aft _ _ ih | frm _ _ _ _ ih => exact ih h
  | drp as v E =>
    simp only [deadB, List.any_eq_true] at h; obtain ⟨a, h1, h2⟩ := h
    refine ⟨a, h1, fun h3 => ?_⟩; rw [liveB_iff.2 h3] at h2; simp at h2
  | par _ _ _ ih1 ih2 => simp only [deadB, Bool.or_eq_true] at h; exact h.imp ih1 ih2

def insB : Tree → List Nat → Addr → Bool
  | .bnd T _ _, p, c | .fin T _ _ _ _, p, c | .aft _ T, p, c => insB T p c
  | .frm o _ _ _, [], c => o == some c
  | .frm _ T _ _, 0 :: q, c => insB T q c
  | .par _ T _, 0 :: q, c => insB T q c
  | .par _ _ U, 1 :: q, c => insB U q c
  | _, _, _ => false

theorem insB_sound {T p c} (h : insB T p c = true) : T.inside p c := by
  induction T generalizing p with
  | ev | ret | over | drp => simp [insB] at h
  | bnd _ _ _ ih | fin _ _ _ _ _ ih | aft _ _ ih => exact ih h
  | frm o T E as ih =>
    rcases p with _ | ⟨_ | n, q⟩
    · simp [insB] at h; exact .inl ⟨rfl, h⟩
    · exact .inr ⟨q, rfl, ih h⟩
    · simp [insB] at h
  | par _ T U ih1 ih2 =>
    rcases p with _ | ⟨_ | _ | n, q⟩
    · simp [insB] at h
    · exact .inl ⟨q, rfl, ih1 h⟩
    · exact .inr ⟨q, rfl, ih2 h⟩
    · simp [insB] at h

def kindB (H : Heap) (a : Addr) (k : Kind) (n : Nat) : Bool :=
  match H a with
  | some c => (match c.obj with | .clo k' _ _ _ => k' == k | _ => false) && decide (n ≤ c.runs)
  | none => false

theorem kindB_sound {H a k n} (h : kindB H a k n = true) :
    ∃ c, H a = some c ∧ c.obj.kindIs k ∧ n ≤ c.runs := by
  simp only [kindB] at h; split at h
  · rename_i c hc; refine ⟨c, hc, ?_⟩
    simp only [Bool.and_eq_true, decide_eq_true_eq] at h
    refine ⟨?_, h.2⟩
    have := h.1; split at this
    · rename_i ho; rw [ho]; simpa using this
    · simp at this
  · simp at h

theorem twoInside {H T a} (p q : List Nat) (hne : p ≠ q)
    (h : (insB T p a && insB T q a && kindB H a .mut 0) = true) : TwoInside H T := by
  simp only [Bool.and_eq_true] at h
  obtain ⟨c, h1, h2, _⟩ := kindB_sound h.2
  exact ⟨p, q, a, c, hne, insB_sound h.1.1, insB_sound h.1.2, h1, h2⟩

/-- the owners a name or a live future has -/
def ownB : Tree → List Nat → Addr → Bool
  | .ev E _, [x], a | .ret _ E, [x], a => E x == .own a
  | .bnd T _ _, p, a => ownB T p a
  | .frm _ T _ _, 0 :: q, a | .fin T _ _ _ _, 0 :: q, a | .aft _ T, 0 :: q, a | .par _ T _, 0 :: q, a => ownB T q a
  | .par _ _ U, 1 :: q, a => ownB U q a
  | _, _, _ => false

theorem ownB_sound {T p a} (h : ownB T p a = true) : T.holds p a := by
  induction T generalizing p with
  | over | drp => simp [ownB] at h
  | ev E e =>
    rcases p with _ | ⟨x, _ | ⟨y, q⟩⟩ <;> simp [ownB] at h; exact ⟨x, rfl, h⟩
  | ret v E =>
    rcases p with _ | ⟨x, _ | ⟨y, q⟩⟩ <;> simp [ownB] at h; exact .inr ⟨x, rfl, h⟩
  | bnd _ _ _ ih => exact ih h
  | fin T x b l d ih =>
    rcases p with _ | ⟨_ | n, q⟩ <;> simp [ownB] at h; exact .inr ⟨q, rfl, ih h⟩
  | aft v T ih =>
    rcases p with _ | ⟨_ | n, q⟩ <;> simp [ownB] at h; exact .inr ⟨q, rfl, ih h⟩
  | frm o T E as ih =>
    rcases p with _ | ⟨_ | n, q⟩ <;> simp [ownB] at h; exact .inl ⟨q, rfl, ih h⟩
  | par _ T U ih1 ih2 =>
    rcases p with _ | ⟨_ | _ | n, q⟩ <;> simp [ownB] at h
    · exact .inl ⟨q, rfl, ih1 h⟩
    · exact .inr ⟨q, rfl, ih2 h⟩

theorem twoOwners {H T a} (p q : List Nat) (hne : p ≠ q) (h : (ownB T p a && ownB T q a) = true) :
    TwoOwners H T := by
  simp only [Bool.and_eq_true] at h
  exact ⟨.inl p, .inl q, a, by simpa using hne, ownB_sound h.1, ownB_sound h.2⟩

/-- does `b` hold the loan `l`, itself or as a capture? -/
def viaB (H : Heap) (l : Addr) (b : Bind) : Bool :=
  b.toks.contains l || match b.addr with
    | some a => (match H a with
      | some c => (match c.obj with
        | .clo _ caps C _ => caps.any fun y => (C y).toks.contains l
        | _ => false)
      | none => false)
    | none => false

theorem viaB_sound {H l b} (h : viaB H l b = true) : Via H l b := by
  simp only [viaB, Bool.or_eq_true, List.contains_iff_mem] at h
  rcases h with h | h
  · exact .tok h
  · split at h
    · rename_i a ha; split at h
      · rename_i c hc; split at h
        · rename_i ho; simp only [List.any_eq_true, List.contains_iff_mem] at h
          obtain ⟨y, hy, h1⟩ := h; exact .cap ha hc ho hy (.tok h1)
        · simp at h
      · simp at h
    · simp at h

def earlyB (H : Heap) : Tree → Bool
  | .fin (.ret v _) _ _ l _ => viaB H l v
  | .bnd T _ _ => earlyB H T
  | _ => false
theorem earlyB_sound {H T} (h : earlyB H T = true) : EarlyCleanup H T := by
  induction T with
  | bnd _ _ _ ih => exact ih h
  | fin T x b l d => cases T <;> simp [earlyB] at h; exact viaB_sound h
  | _ => simp [earlyB] at h

def doesB : Tree → Mode → Addr → Bool
  | .ev E e, m, a => match e.touch with | some (m', x) => m' == m && (E x).addr == some a | none => false
  | .bnd T _ _, m, a | .fin T _ _ _ _, m, a | .aft _ T, m, a | .frm _ T _ _, m, a => doesB T m a
  | .par _ T U, m, a => doesB T m a || doesB U m a
  | _, _, _ => false
theorem doesB_sound {T m a} (h : doesB T m a = true) : T.does m a := by
  induction T with
  | ev E e => simp only [doesB] at h; split at h
              · rename_i m' x ht; simp at h; exact ⟨x, by rw [ht, h.1], h.2⟩
              · simp at h
  | bnd _ _ _ ih | fin _ _ _ _ _ ih | aft _ _ ih | frm _ _ _ _ ih => exact ih h
  | par _ _ _ ih1 ih2 => simp only [doesB, Bool.or_eq_true] at h; exact h.imp ih1 ih2
  | _ => simp [doesB] at h
/-- both tasks of some scope are about to change `a` -/
def raceB : Tree → Addr → Bool
  | .bnd T _ _, a | .fin T _ _ _ _, a | .aft _ T, a | .frm _ T _ _, a => raceB T a
  | .par _ T U, a => (doesB T .mut a && doesB U .mut a) || raceB T a || raceB U a
  | _, _ => false
theorem raceB_sound {T a} (h : raceB T a = true) : T.race := by
  induction T with
  | bnd _ _ _ ih | fin _ _ _ _ _ ih | aft _ _ ih | frm _ _ _ _ ih => exact ih h
  | par _ _ _ ih1 ih2 =>
    simp only [raceB, Bool.or_eq_true, Bool.and_eq_true] at h
    rcases h with (h | h) | h
    · exact .inl ⟨a, _, _, doesB_sound h.1, doesB_sound h.2, .inl rfl⟩
    · exact .inr (.inl (ih1 h))
    · exact .inr (.inr (ih2 h))
  | _ => simp [raceB] at h

def doneB : Tree → Bool | .ret _ _ => true | _ => false
theorem doneB_sound {T} (h : doneB T = true) : ∃ v E, T = .ret v E := by
  cases T <;> simp [doneB] at h; exact ⟨_, _, rfl⟩

/-! ## 8. Dropping a rule breaks the design

Each program is rejected by `strict`, accepted once one rule is off, and really goes wrong. -/

def someDead (Δ : List FnDef) (main : Exp) (os : List Bool) : Bool :=
  after Δ main os fun s => deadB s.2.1 s.2.2

theorem dead_of {Δ main os} (h : someDead Δ main os = true) :
    ∃ N H T, Reach Δ main N H T ∧ DeadUse H T := by
  obtain ⟨N, H, T, h1, h2⟩ := after_reach h; exact ⟨N, H, T, h1, deadB_sound h2⟩

/-- `own x = new; own f = look () -> |x| { drop x }; f(); f()` -/
def pDrop : Exp :=
  .lett 0 .new (.lett 1 (.clo .look [0] (.drop 0))
    (.loan .shr 1 (.lett 5 (.call .look 1) (.call .look 1)) .nil))
theorem drop_must_be_once :
    accepted strict [] pDrop = false ∧ accepted { strict with dropIsOnce := false } [] pDrop = true ∧
    ∃ N H T, Reach [] pDrop N H T ∧ DeadUse H T :=
  ⟨by decide +kernel, by decide +kernel, dead_of (os := List.replicate 16 true) (by decide +kernel)⟩

/-- `twice(f: look () -> ()) { scope { own t = spawn |f| { f(); new }; f(); drop (await t) } }` -/
def twice : FnDef :=
  ⟨[(.fn .look false true, .shr)], none,
    .spawn [0] (.lett 1 (.call .look 0) .new) 1 (.lett 2 (.call .look 0) (.lett 3 (.await 1) (.drop 3)))⟩
/-- `own x = new; { borrow mut x; own f = mut () -> |mut x| { change x }; twice(f) }` -/
def pMut : Exp :=
  .lett 0 .new (.loan .mut 0 (.lett 1 (.clo .mut [0] (.acc .mut 0))
    (.loan .shr 1 (.app 0 [1]) .nil)) .nil)
def osMut : List Bool := (List.range 14).map fun i => i % 2 == 1
theorem mut_must_not_fit_look :
    accepted strict [twice] pMut = false ∧ accepted { strict with mutNotLook := false } [twice] pMut = true ∧
    ∃ N H T, Reach [twice] pMut N H T ∧ TwoInside H T ∧ T.race := by
  refine ⟨by decide +kernel, by decide +kernel, ?_⟩
  obtain ⟨N, H, T, h1, h2⟩ := after_reach (Δ := [twice]) (main := pMut) (os := osMut)
    (p := fun s => (insB s.2.2 [0, 0] 2 && insB s.2.2 [0, 1] 2 && kindB s.2.1 2 .mut 0)
      && raceB s.2.2 0) (by decide +kernel)
  rw [Bool.and_eq_true] at h2
  exact ⟨N, H, T, h1, twoInside [0, 0] [0, 1] (by decide) h2.1, raceB_sound h2.2⟩

/-- `own f = spawn { new }; own g = copy f; own a = await f; own b = await g; drop a; drop b` -/
def pFut : Exp :=
  .spawn [] .new 0 (.lett 1 (.copy 0) (.lett 2 (.await 0) (.lett 3 (.await 1)
    (.lett 4 (.drop 2) (.drop 3)))))
theorem future_must_not_copy :
    accepted strict [] pFut = false ∧ accepted { strict with futNoCopy := false } [] pFut = true ∧
    (∃ N H T, Reach [] pFut N H T ∧ TwoOwners H T) ∧ ∃ N H T, Reach [] pFut N H T ∧ DeadUse H T := by
  refine ⟨by decide +kernel, by decide +kernel, ?_, dead_of (os := List.replicate 17 true) (by decide +kernel)⟩
  obtain ⟨N, H, T, h1, h2⟩ := after_reach (Δ := []) (main := pFut) (os := List.replicate 12 true)
    (p := fun s => ownB s.2.2 [1, 2] 2 && ownB s.2.2 [1, 3] 2) (by decide +kernel)
  exact ⟨N, H, T, h1, twoOwners _ _ (by decide) h2⟩

theorem early_of {Δ main os} (h : after Δ main os (fun s => earlyB s.2.1 s.2.2) = true) :
    ∃ N H T, Reach Δ main N H T ∧ EarlyCleanup H T := by
  obtain ⟨N, H, T, h1, h2⟩ := after_reach h; exact ⟨N, H, T, h1, earlyB_sound h2⟩

/-- `own x = new; borrow mut y = { borrow mut v = lend(mut x); v }; change y`, where `lend` has
    `defer { change x }` -/
def pLoan : Exp :=
  .lett 0 .new (.lett 1 (.loan .mut 0 (.mv 0) (.acc .mut 0)) (.acc .mut 1))
theorem loan_must_not_leave :
    accepted strict [] pLoan = false ∧ accepted { strict with noLoanOut := false } [] pLoan = true ∧
    (∃ N H T, Reach [] pLoan N H T ∧ EarlyCleanup H T) ∧ ∃ N H T, Reach [] pLoan N H T ∧ DeadUse H T :=
  ⟨by decide +kernel, by decide +kernel, early_of (os := List.replicate 6 true) (by decide +kernel),
    dead_of (os := List.replicate 10 true) (by decide +kernel)⟩

/-- The same loan leaving inside a closure: `own f = { borrow mut v = lend(mut x); mut () -> |mut v| { change v } }; f()`.
    So "the name can't be the block's value" is not enough: nothing that holds it can be either. -/
def pDeep : Exp :=
  .lett 0 .new (.lett 1 (.loan .mut 0 (.clo .mut [0] (.acc .mut 0)) (.acc .mut 0))
    (.loan .mut 1 (.call .mut 1) .nil))
theorem loan_must_not_leave_in_closure :
    accepted strict [] pDeep = false ∧ accepted { strict with loanDeep := false } [] pDeep = true ∧
    (∃ N H T, Reach [] pDeep N H T ∧ EarlyCleanup H T) ∧ ∃ N H T, Reach [] pDeep N H T ∧ DeadUse H T :=
  ⟨by decide +kernel, by decide +kernel, early_of (os := List.replicate 6 true) (by decide +kernel),
    dead_of (os := List.replicate 12 true) (by decide +kernel)⟩

/-- A `once` closure that owns a future, copied: `own g = once () -> |f| { drop (await f) }; own h = copy g; g(); h()` -/
def pOnce : Exp :=
  .spawn [] .new 0 (.lett 1 (.clo .once [0] (.lett 2 (.await 0) (.drop 2)))
    (.lett 3 (.copy 1) (.lett 4 (.call .once 1) (.call .once 3))))
theorem kind_is_not_enough_to_copy :
    accepted strict [] pOnce = false ∧ accepted { strict with copyInType := false } [] pOnce = true ∧
    ∃ N H T, Reach [] pOnce N H T ∧ DeadUse H T :=
  ⟨by decide +kernel, by decide +kernel, dead_of (os := List.replicate 24 true) (by decide +kernel)⟩

/-- A `mut` closure passed where `once` is asked for, and copied there: two tasks change one thing. -/
def copier : FnDef :=
  ⟨[(.fn .once false true, .own)], none,
    .lett 1 (.copy 0) (.spawn [1] (.lett 2 (.call .once 1) .new) 2
      (.lett 3 (.call .once 0) (.lett 4 (.await 2) (.drop 4))))⟩
def pHide : Exp :=
  .lett 0 .new (.loan .mut 0 (.lett 1 (.clo .mut [0] (.acc .mut 0)) (.app 0 [1])) .nil)
theorem hidden_mut_must_not_copy :
    accepted strict [copier] pHide = false ∧ accepted { strict with copyInType := false } [copier] pHide = true ∧
    ∃ N H T, Reach [copier] pHide N H T ∧ T.race := by
  refine ⟨by decide +kernel, by decide +kernel, ?_⟩
  obtain ⟨N, H, T, h1, h2⟩ := after_reach (Δ := [copier]) (main := pHide) (os := (List.range 16).map fun i => i % 2 == 1)
    (p := fun s => raceB s.2.2 0) (by decide +kernel)
  exact ⟨N, H, T, h1, raceB_sound h2⟩

/-! ## 9. The theorems are not empty -/

/-- `each(f: mut () -> ()) { if ? { f(); each(f) } }`: calls `f` any number of times -/
def each : FnDef :=
  ⟨[(.fn .mut false true, .mut)], none,
    .ite (.lett 1 (.call .mut 0) (.loan .mut 0 (.app 0 [0]) .nil)) .nil⟩

/-- A `mut` closure called by `each`, under a loan whose cleanup changes `x`; a `look` closure that owns
    `x`, called by two tasks at once in `twice`; copies of it; and a `once` closure that drops it,
    copied, and each copy called. -/
def pGood : Exp :=
  .lett 0 .new
  (.lett 9 (.loan .mut 0 (.lett 1 (.clo .mut [0] (.acc .mut 0))
      (.lett 8 (.loan .mut 1 (.app 0 [1]) .nil) (.drop 1))) (.acc .mut 0))
  (.lett 2 (.clo .look [0] (.acc .shr 0))
  (.lett 8 (.loan .shr 2 (.app 1 [2]) .nil)
  (.lett 3 (.copy 2)
  (.lett 4 (.clo .once [2] (.drop 2))
  (.lett 5 (.copy 4)
  (.lett 6 (.call .once 4) (.lett 7 (.call .once 5) (.drop 3)))))))))

def osGood : List Bool := (List.range 133).map fun i => decide (i < 21) || i % 2 == 1

theorem good_accepted : accepted strict [each, twice] pGood = true := by decide +kernel

def cleanB (N : Nat) (H : Heap) : Bool := (List.range N).all fun a => match H a with
  | some c => (match c.obj with | .box => true | _ => !c.live) | none => true

/-- It runs to the end. The `mut` closure ran `3` times, and nothing is left alive but the empty
    box the task used. -/
theorem good_runs : ∃ N H v E, Reach [each, twice] pGood N H (.ret v E) ∧
    kindB H 2 .mut 3 = true ∧ cleanB N H = true := by
  obtain ⟨N, H, T, h1, h2⟩ := after_reach (Δ := [each, twice]) (main := pGood) (os := osGood)
    (p := fun s => doneB s.2.2 && (kindB s.2.1 2 .mut 3 && cleanB s.1 s.2.1)) (by decide +kernel)
  simp only [Bool.and_eq_true] at h2
  obtain ⟨v, E, rfl⟩ := doneB_sound h2.1
  exact ⟨N, H, v, E, h1, h2.2.1, h2.2.2⟩

/-- On the way, two tasks are inside the `look` closure at the same time. -/
theorem good_shares : ∃ N H T p q a c, Reach [each, twice] pGood N H T ∧ p ≠ q ∧
    T.inside p a ∧ T.inside q a ∧ H a = some c ∧ c.obj.kindIs .look := by
  obtain ⟨N, H, T, h1, h2⟩ := after_reach (Δ := [each, twice]) (main := pGood) (os := osGood.take 80)
    (p := fun s => insB s.2.2 [0, 0] 7 && insB s.2.2 [0, 1] 7 && kindB s.2.1 7 .look 0)
    (by decide +kernel)
  simp only [Bool.and_eq_true] at h2
  obtain ⟨c, h3, h4, _⟩ := kindB_sound h2.2
  exact ⟨N, H, T, _, _, _, c, h1, by decide, insB_sound h2.1.1, insB_sound h2.1.2, h3, h4⟩

end Clo

#print axioms Clo.no_dead_use
#print axioms Clo.one_owner
#print axioms Clo.mut_alone
#print axioms Clo.once_once
#print axioms Clo.cleanup_waits
#print axioms Clo.no_race
#print axioms Clo.dead_stays
#print axioms Clo.drop_must_be_once
#print axioms Clo.mut_must_not_fit_look
#print axioms Clo.future_must_not_copy
#print axioms Clo.loan_must_not_leave
#print axioms Clo.loan_must_not_leave_in_closure
#print axioms Clo.kind_is_not_enough_to_copy
#print axioms Clo.hidden_mut_must_not_copy
#print axioms Clo.good_accepted
#print axioms Clo.good_runs
#print axioms Clo.good_shares
