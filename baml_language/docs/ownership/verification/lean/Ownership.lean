/-
  Soundness of the core of the ownership design in `../../ownership.md`.

  Lean 4 (v4.24.0), no Mathlib, no lake:   lean Ownership.lean

  Layout
    1. Syntax
    2. Dynamic semantics: real indexes, real targets, what "bad" means
    3. Static checker: a computable function, knows neither indexes nor targets
    4. The invariant relating the two, and its proofs
    5. Main theorem and corollaries
    6. Examples: accepted programs, rejected programs, rejected programs that
       really do go wrong
  Sections 2 and 3 share only the syntax, the `Mode` type and prefix overlap `ov`.

  Not modelled: types, function definitions (a call is its `loans` clause; a body can be inlined with
  `block`), fields frozen on owned objects, `Mutex`, errors and cancellation, silent copies of
  numbers and strings, shadowing.
-/
set_option autoImplicit false
set_option linter.unusedVariables false
set_option linter.unusedSimpArgs false

namespace Own

/-! ## 1. Syntax -/

abbrev Var := Nat
abbrev Fld := Nat

/-- `shr` is a look, `mut` is a borrow for change. -/
inductive Mode | shr | mut
deriving DecidableEq, Repr

/-- One step of a place as written: a field, or `[i]` with `i` unknown to the compiler. -/
inductive PE | fld (f : Fld) | idx
deriving DecidableEq, Repr

/-- A place the program borrows from: `mut foo.items[i]` is `⟨.mut, foo, [.fld items, .idx]⟩`. -/
structure SrcE where
  mode : Mode
  root : Var
  path : List PE
deriving DecidableEq, Repr

/-- One piece of a borrow. A plain borrow has one part, at `[]`; a view has one per field.
    `srcs` lists what it MAY point into (a `loans { a, b }` clause has several).
    With `srcs = []` the part is data the view made for itself, like `curr: 0`.
    `use` is what the holder may do; the mode in each source is how that source is locked. -/
structure PartE where
  at_  : List Fld
  use  : Mode
  srcs : List SrcE
deriving DecidableEq, Repr

inductive Stmt
  | skip
  /-- `own x = <literal or call taking own y₁, own y₂ ...>`. A move is `own x [y]`. -/
  | own (x : Var) (takes : List Var)
  /-- `borrow x = ...`: plain borrow, call with a `loans` clause, or view. -/
  | borrow (x : Var) (parts : List PartE)
  /-- read (`shr`) or write (`mut`) the place `x.p` -/
  | acc (m : Mode) (x : Var) (p : List PE)
  | drop (x : Var)
  | seq (a b : Stmt)
  | ite (a b : Stmt)
  | loop (b : Stmt)
  /-- `{ b }`; every name `b` declares ends here, except those in `keep`.
      `borrow x = { b; y }` is `block [x] (b; borrow x = y)`. -/
  | block (keep : List Var) (b : Stmt)
  /-- `scope { b }`: waits for the tasks spawned in `b`. -/
  | scope (b : Stmt)
  /-- `spawn |captures| { ... }`. `acts` are the places of its captures the task touches,
      at any time from now until the scope has finished waiting. -/
  | spawn (x : Var) (parts : List PartE) (acts : List (Mode × List PE))
deriving Repr

/-- names a statement declares in the block it stands in -/
def Stmt.decls : Stmt → List Var
  | .own x _ => [x]
  | .borrow x _ => [x]
  | .seq a b => a.decls ++ b.decls
  | .block keep _ => keep
  | _ => []

/-- two paths overlap if one is a prefix of the other -/
def ov {α : Type} (a b : List α) : Prop := a <+: b ∨ b <+: a

instance {α : Type} [DecidableEq α] (a b : List α) : Decidable (ov a b) := by
  unfold ov; infer_instance

/-! ## 2. Dynamic semantics -/

/-- a real step: the index is a number -/
inductive Proj | fld (f : Fld) | idx (n : Nat)
deriving DecidableEq, Repr

/-- a written path, run: every `[i]` becomes some number -/
inductive Inst : List PE → List Proj → Prop
  | nil : Inst [] []
  | fld {p r} (f : Fld) : Inst p r → Inst (.fld f :: p) (.fld f :: r)
  | idx {p r} (n : Nat) : Inst p r → Inst (.idx :: p) (.idx n :: r)

/-- storage: a slot belongs to an owner; a temporary is data a view made for itself -/
inductive Cell | slot (n : Nat) | tmp (n : Nat)
deriving DecidableEq, Repr

/-- A live pointer. It points at exactly ONE real place: `cell` + `path`.
    `anc` are the loans it was derived through (its parent, the parent's parent, ...). -/
structure Loan where
  id   : Nat
  anc  : List Nat
  at_  : List Fld
  cell : Cell
  path : List Proj
  mode : Mode
  use  : Mode
deriving Repr

inductive DBind | dead | own (c : Nat) | bor (ls : List Loan)

structure DTask where
  loans : List Loan
  acts  : List (Mode × List PE)

structure DState where
  env    : Var → DBind
  /-- one list of running tasks per open `scope`, innermost first -/
  frames : List (List DTask)
  next   : Nat

inductive Holder | v (x : Var) | tk

def In (σ : DState) : Holder → Loan → Prop
  | .v x, l => ∃ ls, σ.env x = .bor ls ∧ l ∈ ls
  | .tk, l => ∃ F, F ∈ σ.frames ∧ ∃ t, t ∈ F ∧ l ∈ t.loans

/-- held by some live name or some running task -/
def Live (σ : DState) (l : Loan) : Prop := ∃ h, In σ h l

/-- Follow the real path `rp` from a holder into a part sitting at `a`.
    `some ([], s)`: the path goes `s` deeper than the part.
    `some (r, [])`: the path stops above the part, which is then touched whole. -/
def strip : List Fld → List Proj → Option (List Fld × List Proj)
  | [], rp => some ([], rp)
  | f :: a, [] => some (f :: a, [])
  | f :: a, .fld g :: rp => if f = g then strip a rp else none
  | _ :: _, .idx _ :: _ => none

/-- Touching the place (`c`,`p`) with mode `m` collides with a live borrow that is not in
    `trail` (the borrow being used and the ones it was derived from). -/
def Clash (σ : DState) (m : Mode) (trail : List Nat) (c : Cell) (p : List Proj) : Prop :=
  ∃ l, Live σ l ∧ l.id ∉ trail ∧ l.cell = c ∧ ov l.path p ∧ (m = .mut ∨ l.mode = .mut)

/-- wrong use through borrowed parts: a change through a look, or a collision -/
def ThruBad (σ : DState) (m : Mode) (ls : List Loan) (rp : List Proj) : Prop :=
  ∃ l, l ∈ ls ∧ ∃ r s, strip l.at_ rp = some (r, s) ∧
    ((m = .mut ∧ l.use = .shr) ∨ Clash σ m (l.id :: l.anc) l.cell (l.path ++ s))

/-- touching `x.rp` goes wrong -/
def AccBad (σ : DState) (m : Mode) (x : Var) (rp : List Proj) : Prop :=
  match σ.env x with
  | .dead => True                              -- use after give-away or drop
  | .own c => Clash σ m [] (.slot c) rp
  | .bor ls => ThruBad σ m ls rp

/-- a live borrow whose target's owner is gone -/
def Dangling (σ : DState) : Prop :=
  ∃ l, Live σ l ∧ ∃ c, l.cell = .slot c ∧ ∀ x, σ.env x ≠ .own c

/-- two live borrows overlap, one is for change, and neither was derived from the other -/
def Alias (σ : DState) : Prop :=
  ∃ l k, Live σ l ∧ Live σ k ∧ l.id ≠ k.id ∧ l.cell = k.cell ∧ ov l.path k.path ∧
    (l.mode = .mut ∨ k.mode = .mut) ∧ k.id ∉ l.anc ∧ l.id ∉ k.anc

def TwoOwners (σ : DState) : Prop :=
  ∃ x y c, x ≠ y ∧ σ.env x = .own c ∧ σ.env y = .own c

/-- Some running task, doing any of its accesses right now, goes wrong.
    Asking this in every state is the same as trying every interleaving. -/
def TaskBad (σ : DState) : Prop :=
  ∃ F, F ∈ σ.frames ∧ ∃ t, t ∈ F ∧ ∃ m p, (m, p) ∈ t.acts ∧ ∃ rp, Inst p rp ∧
    ThruBad σ m t.loans rp

def StateBad (σ : DState) : Prop :=
  Dangling σ ∨ Alias σ ∨ TwoOwners σ ∨ TaskBad σ

inductive Out | bad | ok (σ : DState)

/-- finish a statement: a bad state is a bad outcome -/
def Fin (σ : DState) (o : Out) : Prop :=
  (StateBad σ ∧ o = .bad) ∨ (¬ StateBad σ ∧ o = .ok σ)

def DState.set (σ : DState) (x : Var) (b : DBind) : DState :=
  { σ with env := fun y => if y = x then b else σ.env y }

def DState.kills (σ : DState) (K : List Var) : DState :=
  { σ with env := fun y => if y ∈ K then .dead else σ.env y }

/-- give values away, one after the other; only a live owner can -/
def Gives : List Var → DState → Out → Prop
  | [], σ, o => o = .ok σ
  | y :: ys, σ, o =>
    ((∀ c, σ.env y ≠ .own c) ∧ o = .bad) ∨
    ((∃ c, σ.env y = .own c) ∧ Gives ys (σ.set y .dead) o)

/-- the loans made by borrowing `rp` through the loans `ls` -/
def derive (n : Nat) (ls : List Loan) (rp : List Proj) (a : List Fld) (m use : Mode) : List Loan :=
  ls.filterMap fun l => (strip l.at_ rp).map fun rs =>
    { id := n + l.id, anc := l.id :: l.anc, at_ := a ++ rs.1, cell := l.cell,
      path := l.path ++ rs.2, mode := m, use := use }

def newLoans (σ : DState) (z : Var) (rp : List Proj) (a : List Fld) (m use : Mode) : List Loan :=
  match σ.env z with
  | .dead => []
  | .own c => [{ id := σ.next, anc := [], at_ := a, cell := .slot c, path := rp, mode := m, use := use }]
  | .bor ls => derive σ.next ls rp a m use

def addTo (σ : DState) (x : Var) (N : List Loan) : DState :=
  { σ with
    env := fun y => if y = x then
        (match σ.env x with | .bor ls => .bor (ls ++ N) | _ => .bor N) else σ.env y
    next := σ.next + σ.next + 1 }

/-- Add one part to the borrow `x`. The run picks one source, the real indexes, and how far
    below the source the borrow lands (`e`; a callee may return `self.items[7].name` for
    `loans { self.items }`), or it may pick something newly made. -/
def Attach (x : Var) (P : PartE) (σ : DState) (o : Out) : Prop :=
  (o = .ok (addTo σ x [{ id := σ.next, anc := [], at_ := P.at_, cell := .tmp σ.next, path := [],
                         mode := P.use, use := P.use }])) ∨
  ∃ s, s ∈ P.srcs ∧ ∃ rp e, Inst s.path rp ∧
    (((AccBad σ s.mode s.root (rp ++ e) ∨ (P.use = .mut ∧ s.mode = .shr)) ∧ o = .bad) ∨
     (¬ (AccBad σ s.mode s.root (rp ++ e) ∨ (P.use = .mut ∧ s.mode = .shr)) ∧
       o = .ok (addTo σ x (newLoans σ s.root (rp ++ e) P.at_ s.mode P.use))))

def Attaches (x : Var) : List PartE → DState → Out → Prop
  | [], σ, o => o = .ok σ
  | P :: Ps, σ, o =>
    (Attach x P σ .bad ∧ o = .bad) ∨ ∃ σ1, Attach x P σ (.ok σ1) ∧ Attaches x Ps σ1 o

/-- run `R`, then continue with `k` unless it went wrong -/
def Then (R : DState → Out → Prop) (k : DState → Out → Prop) (σ : DState) (o : Out) : Prop :=
  (R σ .bad ∧ o = .bad) ∨ ∃ σ1, R σ (.ok σ1) ∧ k σ1 o

inductive Iter (R : DState → Out → Prop) : DState → Out → Prop
  | stop {σ} : Iter R σ (.ok σ)
  | bad {σ} : R σ .bad → Iter R σ .bad
  | step {σ σ1 o} : R σ (.ok σ1) → Iter R σ1 o → Iter R σ o

def loansOf : DBind → List Loan
  | .bor ls => ls
  | _ => []

/-- move the finished captures of `x` into a new task of the innermost scope -/
def Launch (x : Var) (acts : List (Mode × List PE)) (σ : DState) (o : Out) : Prop :=
  match σ.frames with
  | [] => o = .bad
  | F :: Fs => Fin { σ.set x .dead with frames := (⟨loansOf (σ.env x), acts⟩ :: F) :: Fs } o

/-- `Exec p σ o`: running `p` from `σ` can end with outcome `o`. -/
def Exec : Stmt → DState → Out → Prop
  | .skip => fun σ o => o = .ok σ
  | .own x ys => Then (Gives ys) fun σ => Fin { σ.set x (.own σ.next) with next := σ.next + 1 }
  | .borrow x Ps => fun σ => Then (Attaches x Ps) Fin (σ.set x (.bor []))
  | .acc m x p => fun σ o => ∃ rp, Inst p rp ∧
      ((AccBad σ m x rp ∧ o = .bad) ∨ (¬ AccBad σ m x rp ∧ o = .ok σ))
  | .drop x => fun σ o =>
      (σ.env x = .dead ∧ o = .bad) ∨ (σ.env x ≠ .dead ∧ Fin (σ.set x .dead) o)
  | .seq a b => Then (Exec a) (Exec b)
  | .ite a b => fun σ o =>
      Then (Exec a) (fun σ => Fin (σ.kills a.decls)) σ o ∨
      Then (Exec b) (fun σ => Fin (σ.kills b.decls)) σ o
  | .loop b => Iter (Then (Exec b) fun σ => Fin (σ.kills b.decls))
  | .block keep b => Then (Exec b) fun σ => Fin (σ.kills (b.decls.filter (· ∉ keep)))
  | .scope b => fun σ =>
      -- the block's own names end first, THEN the scope waits for its tasks
      Then (Then (Exec b) fun σ => Fin (σ.kills b.decls))
        (fun σ => Fin { σ with frames := σ.frames.tail }) { σ with frames := [] :: σ.frames }
  | .spawn x Ps acts => fun σ => Then (Attaches x Ps) (Launch x acts) (σ.set x (.bor []))

def start : DState := { env := fun _ => .dead, frames := [], next := 0 }

/-! ## 3. The static checker -/

/-- What the compiler keeps of a written path: the fields up to the first `[i]`. -/
def erS : List PE → List Fld
  | .fld f :: p => f :: erS p
  | _ => []

/-- a static source: lock mode, root name, fields -/
structure Src where
  mode : Mode
  root : Var
  path : List Fld
deriving DecidableEq, Repr

structure SPart where
  at_  : List Fld
  use  : Mode
  srcs : List Src
deriving DecidableEq, Repr

inductive Kind | own | bor (Ps : List SPart)
deriving DecidableEq, Repr

/-- `maybe`: ended on some path only. The name is dead, its locks still count. -/
inductive Status | live | maybe | gone
deriving DecidableEq, Repr

structure Entry where
  kind : Kind
  st   : Status
deriving DecidableEq, Repr

structure STask where
  parts : List SPart
  acts  : List (Mode × List PE)
deriving DecidableEq, Repr

structure SState where
  env    : List (Var × Entry)
  frames : List (List STask)
deriving DecidableEq, Repr

def look : List (Var × Entry) → Var → Option Entry
  | [], _ => none
  | (y, e) :: E, x => if x = y then some e else look E x

def partSrcs (Ps : List SPart) : List Src := Ps.flatMap SPart.srcs

def Entry.srcs (e : Entry) : List Src :=
  if e.st = .gone then [] else match e.kind with | .own => [] | .bor Ps => partSrcs Ps

/-- every lock currently held -/
def SState.srcs (S : SState) : List Src :=
  S.env.flatMap (fun p => p.2.srcs) ++ S.frames.flatMap (fun F => F.flatMap fun T => partSrcs T.parts)

/-- nobody borrows from `x` -/
def notLent (S : SState) (x : Var) : Bool := S.srcs.all fun s => decide (s.root ≠ x)

/-- many looks or one change, on static paths -/
def noConf (S : SState) (m : Mode) (x : Var) (q : List Fld) : Bool :=
  S.srcs.all fun s => decide (s.root = x → ov s.path q → m = .shr ∧ s.mode = .shr)

def mayUse (Ps : List SPart) (m : Mode) (q : List Fld) : Bool :=
  Ps.all fun P => decide (m = .mut → ov P.at_ q → P.use = .mut)

def chkAcc (S : SState) (m : Mode) (x : Var) (p : List PE) : Bool :=
  match look S.env x with
  | some ⟨.own, .live⟩ => noConf S m x (erS p)
  | some ⟨.bor Ps, .live⟩ => noConf S m x (erS p) && mayUse Ps m (erS p)
  | _ => false

/-- End `x`. Whatever was borrowed from the borrow `x` now borrows from `x`'s sources.
    Ending an owner that is lent out is an error. -/
def sub (x : Var) (Ps : List SPart) (ss : List Src) : List Src :=
  ss.flatMap fun s =>
    if s.root = x then
      (Ps.filter fun P => decide (ov P.at_ s.path)).flatMap fun P =>
        P.srcs.map fun t => { t with mode := s.mode }
    else [s]

def subParts (x : Var) (Ps Qs : List SPart) : List SPart :=
  Qs.map fun Q => { Q with srcs := sub x Ps Q.srcs }

def subKind (x : Var) (Ps : List SPart) : Kind → Kind
  | .own => .own
  | .bor Qs => .bor (subParts x Ps Qs)

def endEntry (x : Var) (Ps : List SPart) (y : Var) (e : Entry) : Entry :=
  { kind := subKind x Ps e.kind, st := if y = x then .gone else e.st }

def endVar (S : SState) (x : Var) : Option SState :=
  match look S.env x with
  | none => some S
  | some ⟨.own, _⟩ =>
    if notLent S x then
      some { S with env := S.env.map fun p => (p.1, { p.2 with st := if p.1 = x then .gone else p.2.st }) }
    else none
  | some ⟨.bor Ps, _⟩ =>
    some { env := S.env.map fun p => (p.1, endEntry x Ps p.1 p.2)
           frames := S.frames.map fun F => F.map fun T => { T with parts := subParts x Ps T.parts } }

def endVars : List Var → SState → Option SState
  | [], S => some S
  | x :: K, S => (endVar S x).bind (endVars K)

/-- end of a block: end its names, newest first, then forget them -/
def endBlock (K : List Var) (S : SState) : Option SState :=
  (endVars K.reverse S).map fun S => { S with env := S.env.filter fun p => decide (p.1 ∉ K) }

/-- names are not reused while known (shadowing is renamed away first) -/
def canDeclare (S : SState) (x : Var) : Bool := (look S.env x).isNone && notLent S x

def chkGives : List Var → SState → Option SState
  | [], S => some S
  | y :: ys, S =>
    match look S.env y with
    | some ⟨.own, .live⟩ => (endVar S y).bind (chkGives ys)
    | _ => none

def PartE.static (P : PartE) : SPart :=
  { at_ := P.at_, use := P.use, srcs := P.srcs.map fun s => ⟨s.mode, s.root, erS s.path⟩ }

def addPart (S : SState) (x : Var) (P : SPart) : SState :=
  { S with env := S.env.map fun p => (p.1, if p.1 = x then
      { p.2 with kind := match p.2.kind with | .own => .own | .bor Ps => .bor (Ps ++ [P]) } else p.2) }

def chkAttach (x : Var) (P : PartE) (S : SState) : Option SState :=
  if P.srcs.all (fun s => decide (s.root ≠ x) && chkAcc S s.mode s.root s.path &&
      decide (P.use = .mut → s.mode = .mut)) then
    some (addPart S x P.static) else none

def chkAttaches (x : Var) : List PartE → SState → Option SState
  | [], S => some S
  | P :: Ps, S => (chkAttach x P S).bind (chkAttaches x Ps)

def chkBorrow (x : Var) (Ps : List PartE) (S : SState) : Option SState :=
  if canDeclare S x then chkAttaches x Ps { S with env := (x, ⟨.bor [], .live⟩) :: S.env } else none

def joinSt : Status → Status → Status
  | .live, .live => .live
  | .gone, .gone => .gone
  | _, _ => .maybe

/-- where two paths meet: usable only if usable on both, locked if locked on either -/
def join (A B : SState) : SState :=
  { env := List.zipWith (fun a b => (a.1, ⟨a.2.kind, joinSt a.2.st b.2.st⟩)) A.env B.env
    frames := List.zipWith (· ++ ·) A.frames B.frames }

def leEnv : List (Var × Entry) → List (Var × Entry) → Bool
  | [], [] => true
  | a :: A, b :: B => decide (a.1 = b.1 ∧ a.2.kind = b.2.kind ∧ (a.2.st ≠ .gone → b.2.st ≠ .gone) ∧
      (b.2.st = .live → a.2.st = .live)) && leEnv A B
  | _, _ => false

def leFrames : List (List STask) → List (List STask) → Bool
  | [], [] => true
  | F :: A, G :: B => F.all (fun T => decide (T ∈ G)) && leFrames A B
  | _, _ => false

/-- `B` promises no more than `A` does -/
def le (A B : SState) : Bool := leEnv A.env B.env && leFrames A.frames B.frames

def chkLaunch (x : Var) (acts : List (Mode × List PE)) (S : SState) : Option SState :=
  match look S.env x, S.frames with
  | some ⟨.bor Ps, .live⟩, F :: Fs =>
    if notLent S x && acts.all (fun a => mayUse Ps a.1 (erS a.2)) then
      some { env := S.env.filter fun p => decide (p.1 ∉ [x]), frames := (⟨Ps, acts⟩ :: F) :: Fs }
    else none
  | _, _ => none

def check : Stmt → SState → Option SState
  | .skip, S => some S
  | .own x ys, S => (chkGives ys S).bind fun S =>
      if canDeclare S x then some { S with env := (x, ⟨.own, .live⟩) :: S.env } else none
  | .borrow x Ps, S => chkBorrow x Ps S
  | .acc m x p, S => if chkAcc S m x p then some S else none
  | .drop x, S =>
      -- `notLent` is section 5's "`x` is lent to `y`". For a borrow `x` the proof never uses it:
      -- `endVar` would hand `y` over to the sources of `x`, which is also sound.
      match look S.env x with
      | some ⟨_, .live⟩ => if notLent S x then endVar S x else none
      | _ => none
  | .seq a b, S => (check a S).bind (check b)
  | .ite a b, S =>
      ((check a S).bind (endBlock a.decls)).bind fun A =>
      ((check b S).bind (endBlock b.decls)).bind fun B =>
      let J := join A B
      if le A J && le B J then some J else none
  | .loop b, S =>
      -- check the body twice: the second pass starts from what the first one left locked
      ((check b S).bind (endBlock b.decls)).bind fun S1 =>
      let J := join S S1
      ((check b J).bind (endBlock b.decls)).bind fun S2 =>
      if le S J && le S2 J then some J else none
  | .block keep b, S => (check b S).bind (endBlock (b.decls.filter (· ∉ keep)))
  | .scope b, S =>
      ((check b { S with frames := [] :: S.frames }).bind (endBlock b.decls)).map fun S =>
        { S with frames := S.frames.tail }
  | .spawn x Ps acts, S => (chkBorrow x Ps S).bind (chkLaunch x acts)

def empty : SState := { env := [], frames := [] }

def accepts (p : Stmt) : Bool := (check p empty).isSome


/-! ## 4. The invariant -/

/-! ### paths -/

def er : List Proj → List Fld
  | .fld f :: p => f :: er p
  | _ => []

theorem er_inst {p : List PE} {r : List Proj} (h : Inst p r) : er r = erS p := by
  induction h with
  | nil => rfl
  | fld f _ ih => simp [er, erS, ih]
  | idx n _ ih => simp [er, erS]

theorem er_app (a b : List Proj) : er a <+: er (a ++ b) := by
  induction a with
  | nil => simp [er]
  | cons x a ih => cases x <;> simp [er, List.cons_prefix_cons, ih]

theorem er_mono {a b : List Proj} (h : a <+: b) : er a <+: er b := by
  obtain ⟨t, rfl⟩ := h; exact er_app a t

theorem er_map (a : List Fld) (s : List Proj) : er (a.map .fld ++ s) = a ++ er s := by
  induction a with
  | nil => rfl
  | cons x a ih => simp [er, ih]

theorem er_map' (a : List Fld) : er (a.map .fld) = a := by
  induction a with
  | nil => rfl
  | cons x a ih => simp [er, ih]

section
variable {α : Type} {a b c : List α}
theorem ov.symm (h : ov a b) : ov b a := Or.symm h
theorem ov_pre (h : a <+: b) (o : ov b c) : ov a c := by
  rcases o with o | o
  · exact .inl (h.trans o)
  · exact List.prefix_or_prefix_of_prefix h o
theorem ov_pre' (h : a <+: b) (o : ov c b) : ov c a := (ov_pre h o.symm).symm
theorem ov_app_iff (p : List α) : ov (p ++ a) (p ++ b) ↔ ov a b := by
  simp [ov, List.prefix_append_right_inj]
end

theorem ov_er {a b : List Proj} (h : ov a b) : ov (er a) (er b) :=
  h.elim (fun h => .inl (er_mono h)) (fun h => .inr (er_mono h))

theorem strip_spec {a : List Fld} {rp : List Proj} {r : List Fld} {s : List Proj}
    (h : strip a rp = some (r, s)) :
    (r = [] ∧ rp = a.map .fld ++ s) ∨ (s = [] ∧ ∃ b, a = b ++ r ∧ rp = b.map .fld) := by
  induction a generalizing rp with
  | nil => simp [strip] at h; left; simp [h]
  | cons f a ih =>
    match rp with
    | [] => simp [strip] at h; right; exact ⟨h.2, [], by simp [h.1], rfl⟩
    | .idx _ :: _ => simp [strip] at h
    | .fld g :: rp =>
      simp only [strip] at h
      split at h
      · rename_i e; subst e
        rcases ih h with ⟨h1, h2⟩ | ⟨h1, b, h2, h3⟩
        · left; simp [h1, h2]
        · right; exact ⟨h1, f :: b, by simp [h2], by simp [h3]⟩
      · cases h

theorem strip_self (a : List Fld) (s : List Proj) : strip a (a.map .fld ++ s) = some ([], s) := by
  induction a with
  | nil => rfl
  | cons f a ih => simp [strip, ih]

theorem strip_ov {a : List Fld} {rp r s} (h : strip a rp = some (r, s)) : ov a (er rp) := by
  rcases strip_spec h with ⟨_, h1⟩ | ⟨_, b, h1, h2⟩
  · subst h1; rw [er_map]; exact .inl (List.prefix_append _ _)
  · subst h2; rw [er_map']; exact .inr ⟨r, h1.symm⟩

theorem strip_touch {a : List Fld} {rp rp' r r' s s'} (h : strip a rp = some (r, s))
    (h' : strip a rp' = some (r', s')) (o : ov s s') : ov rp rp' := by
  have key : ∀ {b r : List Fld} {u : List Proj}, a = b ++ r →
      ov (b.map Proj.fld) (a.map Proj.fld ++ u) := by
    intro b r u e; subst e; left; simp
  rcases strip_spec h with ⟨_, h1⟩ | ⟨_, b, h1, h2⟩ <;>
    rcases strip_spec h' with ⟨_, k1⟩ | ⟨_, d, k1, k2⟩
  · subst h1; subst k1; exact (ov_app_iff _).2 o
  · subst h1; subst k2; exact (key k1).symm
  · subst k1; subst h2; exact key h1
  · subst h2; subst k2
    have := List.prefix_or_prefix_of_prefix (l₁ := b) (l₂ := d) (l₃ := a) ⟨r, h1.symm⟩ ⟨r', k1.symm⟩
    exact this.elim (fun h => .inl (h.map _)) (fun h => .inr (h.map _))

theorem strip_ext {a : List Fld} {rp r s} (h : strip a rp = some (r, s)) (u : List Proj) :
    ∃ rp' r', strip a rp' = some (r', s ++ u) ∧ er rp <+: er rp' := by
  refine ⟨a.map .fld ++ (s ++ u), [], strip_self _ _, ?_⟩
  rcases strip_spec h with ⟨_, h1⟩ | ⟨_, b, h1, h2⟩
  · subst h1; apply er_mono; rw [← List.append_assoc]; exact List.prefix_append _ _
  · subst h2; rw [er_map', er_map, h1, List.append_assoc]; exact List.prefix_append _ _

/-! ### the relation between checker state and run state -/

/-- the live loan `l` really came from the static source `s` -/
def SrcOK (σ : DState) (l : Loan) (s : Src) : Prop :=
  l.mode = s.mode ∧
  ((∃ c, σ.env s.root = .own c ∧ l.cell = .slot c ∧ s.path <+: er l.path ∧
      ∀ k, Live σ k → k.id ∉ l.anc) ∨
   (∃ ls k rp r u, σ.env s.root = .bor ls ∧ k ∈ ls ∧ strip k.at_ rp = some (r, u) ∧
      s.path <+: er rp ∧ l.cell = k.cell ∧ l.path = k.path ++ u ∧
      (∀ i, i = k.id ∨ i ∈ k.anc → i ∈ l.anc) ∧
      (l.mode = .mut → k.use = .mut) ∧
      ∀ j, Live σ j → j.id ∈ l.anc → j.id = k.id ∨ j.id ∈ k.anc))

def PartOK (σ : DState) (l : Loan) (P : SPart) : Prop :=
  P.at_ <+: l.at_ ∧ l.use = P.use ∧
  (((∃ n, l.cell = .tmp n) ∧ ∀ k, Live σ k → k.id ∉ l.anc) ∨ ∃ s, s ∈ P.srcs ∧ SrcOK σ l s)

def PartsOK (σ : DState) (Ps : List SPart) (ls : List Loan) : Prop :=
  ∀ l, l ∈ ls → ∃ P, P ∈ Ps ∧ PartOK σ l P

def KindOK (σ : DState) : Kind → DBind → Prop
  | .own, .own _ => True
  | .bor Ps, .bor ls => PartsOK σ Ps ls
  | _, _ => False

def VarOK (S : SState) (σ : DState) (x : Var) : Prop :=
  (σ.env x = .dead ∧ ∀ e, look S.env x = some e → e.st ≠ .live) ∨
  ∃ e, look S.env x = some e ∧ e.st ≠ .gone ∧ KindOK σ e.kind (σ.env x)

def TaskOK (σ : DState) (t : DTask) (T : STask) : Prop :=
  PartsOK σ T.parts t.loans ∧ t.acts = T.acts ∧
    ∀ a, a ∈ T.acts → mayUse T.parts a.1 (erS a.2) = true

def FrameOK (σ : DState) (F : List DTask) (G : List STask) : Prop :=
  ∀ t, t ∈ F → ∃ T, T ∈ G ∧ TaskOK σ t T

inductive FramesOK (σ : DState) : List (List DTask) → List (List STask) → Prop
  | nil : FramesOK σ [] []
  | cons {F G A B} : FrameOK σ F G → FramesOK σ A B → FramesOK σ (F :: A) (G :: B)

/-- facts about the run state alone -/
structure Good (σ : DState) : Prop where
  uniq  : ∀ h k l j, In σ h l → In σ k j → l.id = j.id → h = k ∧ l = j
  bound : ∀ l, Live σ l → l.id < σ.next ∧ (∀ i, i ∈ l.anc → i < l.id) ∧ ∀ c, l.cell = .tmp c → c < σ.next
  useM  : ∀ l, Live σ l → l.use = .mut → l.mode = .mut
  axm   : ∀ l k, Live σ l → Live σ k → l.id ≠ k.id → l.cell = k.cell → ov l.path k.path →
            (l.mode = .mut ∨ k.mode = .mut) → k.id ∈ l.anc ∨ l.id ∈ k.anc
  same  : ∀ x l k, In σ (.v x) l → In σ (.v x) k → k.id ∉ l.anc
  owns  : ∀ x y c, σ.env x = .own c → σ.env y = .own c → x = y
  slot  : ∀ x c, σ.env x = .own c → c < σ.next

structure R (S : SState) (σ : DState) : Prop where
  vars   : ∀ x, VarOK S σ x
  frames : FramesOK σ σ.frames S.frames
  good   : Good σ

/-! ### transport along state changes -/

theorem SrcOK.mono {σ τ : DState} {l s} (h : SrcOK σ l s)
    (ho : ∀ c, σ.env s.root = .own c → τ.env s.root = .own c)
    (hb : ∀ ls, σ.env s.root = .bor ls → ∃ ls', τ.env s.root = .bor ls' ∧ ∀ k, k ∈ ls → k ∈ ls')
    (hl : ∀ k, Live τ k → k.id ∈ l.anc → Live σ k) : SrcOK τ l s := by
  obtain ⟨hm, h⟩ := h
  refine ⟨hm, ?_⟩
  rcases h with ⟨c, h1, h2, h3, h4⟩ | ⟨ls, k, rp, r, u, h1, h2, h3, h4, h5, h6, h7, h8, h9⟩
  · exact .inl ⟨c, ho c h1, h2, h3, fun k hk hi => h4 k (hl k hk hi) hi⟩
  · obtain ⟨ls', e, sub⟩ := hb ls h1
    exact .inr ⟨ls', k, rp, r, u, e, sub k h2, h3, h4, h5, h6, h7, h8,
      fun j hj hi => h9 j (hl j hj hi) hi⟩

theorem PartOK.mono {σ τ : DState} {l P} (h : PartOK σ l P)
    (hs : ∀ s, s ∈ P.srcs → SrcOK σ l s → SrcOK τ l s)
    (hl : ∀ k, Live τ k → k.id ∈ l.anc → Live σ k) : PartOK τ l P := by
  obtain ⟨h1, h2, h3⟩ := h
  refine ⟨h1, h2, ?_⟩
  rcases h3 with ⟨h3, h4⟩ | ⟨s, h3, h4⟩
  · exact .inl ⟨h3, fun k hk hi => h4 k (hl k hk hi) hi⟩
  · exact .inr ⟨s, h3, hs s h3 h4⟩

theorem FramesOK.imp {σ τ : DState} {A B} (h : FramesOK σ A B)
    (f : ∀ F, F ∈ A → ∀ t, t ∈ F → ∀ G, G ∈ B → ∀ T, T ∈ G → TaskOK σ t T → TaskOK τ t T) : FramesOK τ A B := by
  induction h with
  | nil => exact .nil
  | cons h1 h2 ih =>
    refine .cons (fun t ht => ?_) (ih fun F hF t ht G hG T hT =>
      f F (List.mem_cons_of_mem _ hF) t ht G (List.mem_cons_of_mem _ hG) T hT)
    obtain ⟨T, hT, h⟩ := h1 t ht
    exact ⟨T, hT, f _ List.mem_cons_self t ht _ List.mem_cons_self T hT h⟩

/-- a static source that is still counted as a lock -/
theorem mem_srcs_env {S : SState} {x e Ps P s} (h : look S.env x = some e) (hg : e.st ≠ .gone)
    (hk : e.kind = .bor Ps) (hP : P ∈ Ps) (hs : s ∈ P.srcs) : s ∈ S.srcs := by
  have : ∀ E, look E x = some e → (x, e) ∈ E := by
    intro E; induction E with
    | nil => simp [look]
    | cons p E ih =>
      obtain ⟨y, e'⟩ := p
      simp only [look]; split
      · rename_i h; subst h; intro h; cases h; exact List.mem_cons_self
      · exact fun h => List.mem_cons_of_mem _ (ih h)
  refine List.mem_append_left _ (List.mem_flatMap.2 ⟨_, this _ h, ?_⟩)
  simp only [Entry.srcs, hg, if_false, hk]
  exact List.mem_flatMap.2 ⟨P, hP, hs⟩

theorem mem_srcs_frames {S : SState} {G T P s} (h : G ∈ S.frames) (hT : T ∈ G)
    (hP : P ∈ T.parts) (hs : s ∈ P.srcs) : s ∈ S.srcs :=
  List.mem_append_right _ (List.mem_flatMap.2 ⟨G, h, List.mem_flatMap.2 ⟨T, hT, List.mem_flatMap.2 ⟨P, hP, hs⟩⟩⟩)

theorem FramesOK.get {σ : DState} {A B} (h : FramesOK σ A B) {F t} (hF : F ∈ A) (ht : t ∈ F) :
    ∃ G, G ∈ B ∧ ∃ T, T ∈ G ∧ TaskOK σ t T := by
  induction h with
  | nil => cases hF
  | cons h1 h2 ih =>
    rcases List.mem_cons.1 hF with rfl | hF
    · obtain ⟨T, hT, h⟩ := h1 t ht; exact ⟨_, List.mem_cons_self, T, hT, h⟩
    · obtain ⟨G, hG, r⟩ := ih hF; exact ⟨G, List.mem_cons_of_mem _ hG, r⟩

/-- every live loan is explained by a part whose sources are all counted as locks -/
theorem R.part {S σ} (h : R S σ) {l} (hl : Live σ l) :
    ∃ P, PartOK σ l P ∧ ∀ s, s ∈ P.srcs → s ∈ S.srcs := by
  obtain ⟨hd, hl⟩ := hl
  cases hd with
  | v x =>
    obtain ⟨ls, he, hm⟩ := hl
    rcases h.vars x with ⟨h1, _⟩ | ⟨e, h1, h2, h3⟩
    · rw [he] at h1; cases h1
    · rw [he] at h3
      cases hk : e.kind with
      | own => rw [hk] at h3; exact h3.elim
      | bor Ps =>
        rw [hk] at h3
        obtain ⟨P, hP, hok⟩ := h3 l hm
        exact ⟨P, hok, fun s hs => mem_srcs_env h1 h2 hk hP hs⟩
  | tk =>
    obtain ⟨F, hF, t, ht, hm⟩ := hl
    obtain ⟨G, hG, T, hT, hok⟩ := h.frames.get hF ht
    obtain ⟨P, hP, hok⟩ := hok.1 l hm
    exact ⟨P, hok, fun s hs => mem_srcs_frames hG hT hP hs⟩

/-- climb from a live loan to the owner it finally points into -/
theorem R.root {S σ} (h : R S σ) : ∀ n l, l.id < n → Live σ l → ∀ c, l.cell = .slot c →
    ∃ s, s ∈ S.srcs ∧ σ.env s.root = .own c ∧ (l.mode = .mut → s.mode = .mut) ∧
      ∃ p, p <+: l.path ∧ s.path <+: er p := by
  intro n
  induction n with
  | zero => intro l hn; omega
  | succ n ih =>
    intro l hn hl c hc
    obtain ⟨P, ⟨_, _, hP⟩, hS⟩ := h.part hl
    rcases hP with ⟨⟨m, hm⟩, _⟩ | ⟨s, hs, hmode, hs'⟩
    · rw [hc] at hm; cases hm
    · rcases hs' with ⟨c', h1, h2, h3, _⟩ | ⟨ls, k, rp, r, u, h1, h2, h3, h4, h5, h6, h7, h8, _⟩
      · rw [hc] at h2; cases h2
        exact ⟨s, hS s hs, h1, fun h => hmode ▸ h, l.path, List.prefix_refl _, h3⟩
      · have hk : Live σ k := ⟨.v s.root, ls, h1, h2⟩
        have := (h.good.bound l hl).2.1 _ (h7 _ (.inl rfl))
        obtain ⟨s', a1, a2, a3, p, a4, a5⟩ := ih k (by omega) hk c (h5 ▸ hc)
        exact ⟨s', a1, a2, fun h' => a3 (h.good.useM k hk (h8 h')), p,
          a4.trans (h6 ▸ List.prefix_append _ _), a5⟩

/-- climb from a live loan to the child of one of its live ancestors -/
theorem R.child {S σ} (h : R S σ) {hd k} (hk : In σ hd k) : ∀ n l, l.id < n → Live σ l → k.id ∈ l.anc →
    ∃ s, s ∈ S.srcs ∧ hd = .v s.root ∧ (l.mode = .mut → s.mode = .mut) ∧
      ∃ rp r u, strip k.at_ rp = some (r, u) ∧ s.path <+: er rp ∧ l.cell = k.cell ∧ k.path ++ u <+: l.path := by
  intro n
  induction n with
  | zero => intro l hn; omega
  | succ n ih =>
    intro l hn hl hi
    obtain ⟨P, ⟨_, _, hP⟩, hS⟩ := h.part hl
    rcases hP with ⟨_, hP⟩ | ⟨s, hs, hmode, hs'⟩
    · exact absurd hi (hP k ⟨hd, hk⟩)
    · rcases hs' with ⟨c', _, _, _, h4⟩ | ⟨ls, j, rp, r, u, h1, h2, h3, h4, h5, h6, h7, h8, h9⟩
      · exact absurd hi (h4 k ⟨hd, hk⟩)
      · have hj' : In σ (.v s.root) j := ⟨ls, h1, h2⟩
        have hj : Live σ j := ⟨_, hj'⟩
        rcases h9 k ⟨hd, hk⟩ hi with e | e
        · obtain ⟨e1, e2⟩ := h.good.uniq _ _ _ _ hk hj' e
          subst e2
          exact ⟨s, hS s hs, e1, fun h => hmode ▸ h, rp, r, u, h3, h4, h5, h6 ▸ List.prefix_refl _⟩
        · have := (h.good.bound l hl).2.1 _ (h7 _ (.inl rfl))
          obtain ⟨s', a1, a2, a3, rp, r, u, a4, a5, a6, a7⟩ := ih j (by omega) hj e
          exact ⟨s', a1, a2, fun h' => a3 (h.good.useM j hj (h8 h')), rp, r, u, a4, a5,
            h5.trans a6, a7.trans (h6 ▸ List.prefix_append _ _)⟩

/-! ### an access the checker allows does not go wrong -/

theorem noConf_spec {S : SState} {m x q} (h : noConf S m x q = true) {s} (hs : s ∈ S.srcs)
    (hr : s.root = x) (ho : ov s.path q) : m = .shr ∧ s.mode = .shr := by
  have := List.all_eq_true.1 h s hs
  exact of_decide_eq_true this hr ho

theorem clash_mut {m m' : Mode} (h : m = .mut ∨ m' = .mut) (h2 : m = .shr ∧ m' = .shr) : False := by
  obtain ⟨rfl, rfl⟩ := h2; rcases h with h | h <;> cases h

theorem thru_ok {S σ m hd ls Ps rp q} (h : R S σ)
    (hls : ∀ l, l ∈ ls → In σ hd l) (hp : PartsOK σ Ps ls)
    (hq : q <+: er rp) (hu : mayUse Ps m q = true)
    (hc : ∀ x, hd = .v x → noConf S m x q = true) : ¬ ThruBad σ m ls rp := by
  rintro ⟨k, hk, r, u, hst, hbad⟩
  obtain ⟨P, hP, hok⟩ := hp k hk
  have hmu : m = .mut → k.use = .mut := by
    intro hm
    have := of_decide_eq_true (List.all_eq_true.1 hu P hP) hm
    rw [hok.2.1]
    exact this (ov_pre hok.1 (ov_pre' hq (strip_ov hst)))
  rcases hbad with ⟨h1, h2⟩ | ⟨l, hl, hi, hcell, hov, hm⟩
  · rw [hmu h1] at h2; cases h2
  · have hkL : Live σ k := ⟨hd, hls k hk⟩
    simp only [List.mem_cons, not_or] at hi
    have hm' : l.mode = .mut ∨ k.mode = .mut :=
      hm.elim (fun h' => .inr (h.good.useM k hkL (hmu h'))) .inl
    rcases h.good.axm l k hl hkL hi.1 hcell
        (ov_pre' (List.prefix_append _ _) hov) hm' with ha | ha
    · obtain ⟨s, s1, s2, s3, rp', r', u', s4, s5, s6, s7⟩ := h.child (hls k hk) _ l (Nat.lt_succ_self _) hl ha
      have o1 : ov (k.path ++ u') (k.path ++ u) := ov_pre s7 hov
      have o2 := ov_er (strip_touch s4 hst ((ov_app_iff _).1 o1))
      exact clash_mut (hm.imp id s3) (noConf_spec (hc _ s2) s1 rfl (ov_pre s5 (ov_pre' hq o2)))
    · exact hi.2 ha

theorem chkAcc_ok {S σ m x p rp e} (h : R S σ) (hc : chkAcc S m x p = true) (hi : Inst p rp) :
    ¬ AccBad σ m x (rp ++ e) := by
  have hq : erS p <+: er (rp ++ e) := er_inst hi ▸ er_app rp e
  unfold chkAcc at hc
  unfold AccBad
  split at hc
  · rename_i hlk
    rcases h.vars x with ⟨_, h2⟩ | ⟨e', h1, h2, h3⟩
    · exact absurd rfl (h2 _ hlk)
    · rw [hlk] at h1; cases h1
      cases he : σ.env x with
      | dead => rw [he] at h3; exact h3.elim
      | bor ls => rw [he] at h3; exact h3.elim
      | own c =>
        rintro ⟨l, hl, _, hcell, hov, hm⟩
        obtain ⟨s, s1, s2, s3, p', s4, s5⟩ := h.root _ l (Nat.lt_succ_self _) hl c hcell
        have := h.good.owns _ _ _ s2 he
        exact clash_mut (hm.imp id s3)
          (noConf_spec hc s1 this (ov_pre s5 (ov_pre' hq (ov_er (ov_pre s4 hov)))))
  · rename_i Ps hlk
    rw [Bool.and_eq_true] at hc
    rcases h.vars x with ⟨_, h2⟩ | ⟨e', h1, h2, h3⟩
    · exact absurd rfl (h2 _ hlk)
    · rw [hlk] at h1; cases h1
      cases he : σ.env x with
      | dead => rw [he] at h3; exact h3.elim
      | own c => rw [he] at h3; exact h3.elim
      | bor ls =>
        rw [he] at h3
        exact thru_ok (hd := .v x) h (fun l hl => ⟨ls, he, hl⟩) h3 hq hc.2
          (fun y hy => by cases hy; exact hc.1)
  · cases hc

/-- a state the checker's state describes is not a bad state -/
theorem R.notBad {S σ} (h : R S σ) : ¬ StateBad σ := by
  rintro (⟨l, hl, c, hc, hn⟩ | ⟨l, k, h1, h2, h3, h4, h5, h6, h7, h8⟩ | ⟨x, y, c, h1, h2, h3⟩ |
    ⟨F, hF, t, ht, m, p, ha, rp, hi, hb⟩)
  · obtain ⟨s, _, s2, _⟩ := h.root _ l (Nat.lt_succ_self _) hl c hc
    exact hn _ s2
  · exact (h.good.axm l k h1 h2 h3 h4 h5 h6).elim h7 h8
  · exact h1 (h.good.owns _ _ _ h2 h3)
  · obtain ⟨G, hG, T, hT, h1, h2, h3⟩ := h.frames.get hF ht
    exact thru_ok (hd := .tk) h (fun l hl => ⟨F, hF, t, ht, hl⟩) h1 (er_inst hi ▸ List.prefix_refl _)
      (h3 _ (h2 ▸ ha)) (fun x hx => by cases hx) hb

/-! ### ending names -/

theorem Good.shrink {σ τ : DState} (h : Good σ) (hi : ∀ hd l, In τ hd l → In σ hd l)
    (ho : ∀ x c, τ.env x = .own c → σ.env x = .own c) (hn : τ.next = σ.next) : Good τ := by
  have hl : ∀ l, Live τ l → Live σ l := fun l ⟨hd, h'⟩ => ⟨hd, hi hd l h'⟩
  exact {
    uniq := fun a b l j h1 h2 => h.uniq a b l j (hi _ _ h1) (hi _ _ h2)
    bound := fun l h1 => hn ▸ h.bound l (hl l h1)
    useM := fun l h1 => h.useM l (hl l h1)
    axm := fun l k h1 h2 => h.axm l k (hl l h1) (hl k h2)
    same := fun x l k h1 h2 => h.same x l k (hi _ _ h1) (hi _ _ h2)
    owns := fun x y c h1 h2 => h.owns x y c (ho _ _ h1) (ho _ _ h2)
    slot := fun x c h1 => hn ▸ h.slot x c (ho _ _ h1) }

theorem look_map (f : Var → Entry → Entry) (E : List (Var × Entry)) (x : Var) :
    look (E.map fun p => (p.1, f p.1 p.2)) x = (look E x).map (f x) := by
  induction E with
  | nil => rfl
  | cons p E ih =>
    simp only [List.map_cons, look]
    split
    · rename_i h; subst h; rfl
    · exact ih

theorem look_filter (K : List Var) (E : List (Var × Entry)) (x : Var) :
    look (E.filter fun p => decide (p.1 ∉ K)) x = if x ∈ K then none else look E x := by
  induction E with
  | nil => simp [look]
  | cons p E ih =>
    obtain ⟨y, e⟩ := p
    by_cases hy : y ∈ K
    · rw [List.filter_cons_of_neg (by simp [hy]), ih]
      simp only [look]
      by_cases hx : x ∈ K
      · simp [hx]
      · have : x ≠ y := fun h => hx (h ▸ hy)
        simp [hx, this]
    · rw [List.filter_cons_of_pos (by simp [hy])]
      simp only [look, ih]
      by_cases hxy : x = y
      · subst hxy; simp [hy]
      · simp [hxy]

theorem FramesOK.map {σ τ : DState} {A B} (f : STask → STask) (h : FramesOK σ A B)
    (g : ∀ F, F ∈ A → ∀ t, t ∈ F → ∀ T, TaskOK σ t T → TaskOK τ t (f T)) :
    FramesOK τ A (B.map fun G => G.map f) := by
  induction h with
  | nil => exact .nil
  | cons h1 h2 ih =>
    refine .cons (fun t ht => ?_) (ih fun F hF t ht T h =>
      g F (List.mem_cons_of_mem _ hF) t ht T h)
    obtain ⟨T, hT, h⟩ := h1 t ht
    exact ⟨f T, List.mem_map_of_mem hT, g _ List.mem_cons_self t ht T h⟩

theorem set_in {σ : DState} {x : Var} {hd l} (h : In (σ.set x .dead) hd l) : In σ hd l := by
  cases hd with
  | tk => exact h
  | v y =>
    obtain ⟨ls, h1, h2⟩ := h
    simp only [DState.set] at h1
    split at h1
    · cases h1
    · exact ⟨ls, h1, h2⟩

theorem set_live {σ : DState} {x : Var} {l} (h : Live (σ.set x .dead) l) : Live σ l :=
  h.elim fun hd h => ⟨hd, set_in h⟩

theorem set_good {σ : DState} (x : Var) (h : Good σ) : Good (σ.set x .dead) :=
  h.shrink (fun _ _ => set_in) (fun y c hy => by
    simp only [DState.set] at hy; split at hy
    · cases hy
    · exact hy) rfl

theorem set_ne {σ : DState} {x y : Var} (b : DBind) (h : y ≠ x) : (σ.set x b).env y = σ.env y := by
  simp [DState.set, h]

theorem set_eq {σ : DState} {x : Var} (b : DBind) : (σ.set x b).env x = b := by simp [DState.set]

theorem SrcOK.kill {σ : DState} {x l s} (h : SrcOK σ l s) (hr : s.root ≠ x) :
    SrcOK (σ.set x .dead) l s :=
  h.mono (fun c hc => by rw [set_ne _ hr]; exact hc)
    (fun ls hc => ⟨ls, by rw [set_ne _ hr]; exact hc, fun _ => id⟩) (fun k hk _ => set_live hk)

theorem notLent_spec {S : SState} {x : Var} (h : notLent S x = true) {s} (hs : s ∈ S.srcs) : s.root ≠ x :=
  of_decide_eq_true (List.all_eq_true.1 h s hs)

/-- a loan derived through the dying borrow `x` is explained by the sources of `x` -/
theorem sub_part {S σ x Ps st l P} (h : R S σ) (hx : look S.env x = some ⟨.bor Ps, st⟩)
    (hl : Live σ l) (hP : PartOK σ l P) :
    PartOK (σ.set x .dead) l { P with srcs := sub x Ps P.srcs } := by
  obtain ⟨h1, h2, h3⟩ := hP
  refine ⟨h1, h2, ?_⟩
  rcases h3 with ⟨h3, h4⟩ | ⟨s, hs, hok⟩
  · exact .inl ⟨h3, fun k hk => h4 k (set_live hk)⟩
  by_cases hr : s.root = x
  case neg =>
    exact .inr ⟨s, List.mem_flatMap.2 ⟨s, hs, by simp [hr]⟩, hok.kill hr⟩
  obtain ⟨hmode, ⟨c, e1, _⟩ | ⟨ls, k, rp, r, u, e1, e2, e3, e4, e5, e6, e7, e8, e9⟩⟩ := hok
  · exfalso
    rw [hr] at e1
    rcases h.vars x with ⟨a, _⟩ | ⟨e, a, _, b⟩
    · rw [e1] at a; cases a
    · rw [hx] at a; cases a; rw [e1] at b; exact b
  rw [hr] at e1
  have hkx : In σ (.v x) k := ⟨ls, e1, e2⟩
  have hk : Live σ k := ⟨_, hkx⟩
  have hPs : PartsOK σ Ps ls := by
    rcases h.vars x with ⟨a, _⟩ | ⟨e, a, _, b⟩
    · rw [e1] at a; cases a
    · rw [hx] at a; cases a; rw [e1] at b; exact b
  obtain ⟨Q, hQ, q1, q2, q3⟩ := hPs k e2
  -- the dead parent itself is no longer live
  have hdead : ∀ j, Live (σ.set x .dead) j → j.id ≠ k.id := by
    rintro j ⟨hd, hj⟩ he
    obtain ⟨a, _⟩ := h.good.uniq _ _ _ _ (set_in hj) hkx he
    subst a
    obtain ⟨_, hj, _⟩ := hj
    rw [set_eq] at hj; cases hj
  have hanc : ∀ j, Live (σ.set x .dead) j → j.id ∈ l.anc → j.id ∈ k.anc := fun j hj hi =>
    (e9 j (set_live hj) hi).resolve_left (hdead j hj)
  rcases q3 with ⟨⟨n, q3⟩, q4⟩ | ⟨t, ht, hmt, hok⟩
  · exact .inl ⟨⟨n, e5.trans q3⟩, fun j hj hi => q4 j (set_live hj) (hanc j hj hi)⟩
  have hmem : { t with mode := s.mode } ∈ sub x Ps P.srcs := by
    refine List.mem_flatMap.2 ⟨s, hs, ?_⟩
    simp only [hr, if_true]
    refine List.mem_flatMap.2 ⟨Q, List.mem_filter.2 ⟨hQ, decide_eq_true ?_⟩, List.mem_map_of_mem ht⟩
    exact ov_pre q1 (ov_pre' e4 (strip_ov e3))
  have hroot : t.root ≠ x := by
    intro htx
    rcases hok with ⟨c, a, _⟩ | ⟨ls', k', _, _, _, a1, a2, _, _, _, _, a3, _, _⟩
    · rw [htx, e1] at a; cases a
    · rw [htx, e1] at a1; cases a1
      exact h.good.same x k k' hkx ⟨ls, e1, a2⟩ (a3 _ (.inl rfl))
  refine .inr ⟨_, hmem, hmode, ?_⟩
  rcases hok with ⟨c, a1, a2, a3, a4⟩ | ⟨ls', k', rp', r', u', a1, a2, a3, a4, a5, a6, a7, a8, a9⟩
  · refine .inl ⟨c, by rw [set_ne _ hroot]; exact a1, e5.trans a2, ?_, ?_⟩
    · rw [e6]; exact a3.trans (er_app _ _)
    · exact fun j hj hi => a4 j (set_live hj) (hanc j hj hi)
  · obtain ⟨rp2, r2, b1, b2⟩ := strip_ext a3 u
    refine .inr ⟨ls', k', rp2, r2, u' ++ u, by rw [set_ne _ hroot]; exact a1, a2, b1, a4.trans b2,
      e5.trans a5, ?_, ?_, ?_, ?_⟩
    · rw [e6, a6, List.append_assoc]
    · exact fun i hi => e7 i (.inr (a7 i hi))
    · exact fun hm => a8 (h.good.useM k hk (e8 hm))
    · exact fun j hj hi => a9 j (set_live hj) (hanc j hj hi)

theorem mayUse_sub (x : Var) (Ps Qs : List SPart) (m : Mode) (q : List Fld) :
    mayUse (subParts x Ps Qs) m q = mayUse Qs m q := by
  simp only [mayUse, subParts, List.all_map]; rfl

theorem partsOK_sub {S σ x Ps st Qs ls} (h : R S σ) (hx : look S.env x = some ⟨.bor Ps, st⟩)
    (hl : ∀ l, l ∈ ls → Live σ l) (hP : PartsOK σ Qs ls) :
    PartsOK (σ.set x .dead) (subParts x Ps Qs) ls := by
  intro l hm
  obtain ⟨P, hP, hok⟩ := hP l hm
  exact ⟨_, List.mem_map_of_mem hP, sub_part h hx (hl l hm) hok⟩

theorem set_dead {σ : DState} {x : Var} (h : σ.env x = .dead) : σ.set x .dead = σ := by
  cases σ; simp only [DState.set, DState.mk.injEq, and_self, and_true]
  funext y; split
  · rename_i e; subst e; exact h.symm
  · rfl

theorem endVar_ok {S S' σ x} (h : R S σ) (he : endVar S x = some S') : R S' (σ.set x .dead) := by
  unfold endVar at he
  split at he
  · rename_i hx; cases he
    rcases h.vars x with ⟨a, _⟩ | ⟨e, a, _⟩
    · rw [set_dead a]; exact h
    · rw [hx] at a; cases a
  · rename_i st hx
    split at he
    case isFalse => cases he
    rename_i hnl; cases he
    have hs : ∀ l s, s ∈ S.srcs → SrcOK σ l s → SrcOK (σ.set x .dead) l s := fun l s hs hok =>
      hok.kill (notLent_spec hnl hs)
    have hlk := look_map (fun y (e : Entry) => { e with st := if y = x then Status.gone else e.st }) S.env
    refine ⟨fun y => ?_, ?_, set_good x h.good⟩
    · by_cases hy : y = x
      · subst hy
        refine .inl ⟨set_eq _, fun e he => ?_⟩
        rw [hlk, hx] at he; simp at he; subst he; simp
      · rcases h.vars y with ⟨a, b⟩ | ⟨e, a, b, c⟩
        · refine .inl ⟨by rw [set_ne _ hy]; exact a, fun e he => ?_⟩
          rw [hlk] at he
          cases hh : look S.env y with
          | none => rw [hh] at he; cases he
          | some e' => rw [hh] at he; simp [hy] at he; subst he; exact b _ hh
        · refine .inr ⟨e, by rw [hlk, a]; simp [hy], b, ?_⟩
          rw [set_ne _ hy]
          cases hk : e.kind with
          | own => rw [hk] at c; cases hb : σ.env y <;> rw [hb] at c <;> exact c
          | bor Ps =>
            rw [hk] at c
            cases hb : σ.env y with
            | dead => rw [hb] at c; exact c
            | own _ => rw [hb] at c; exact c
            | bor ls =>
              rw [hb] at c
              intro l hl
              obtain ⟨P, hP, hok⟩ := c l hl
              exact ⟨P, hP, hok.mono (fun s hs' => hs l s (mem_srcs_env a b hk hP hs')) fun k hk _ => set_live hk⟩
    · refine h.frames.imp fun F hF t ht G hG T hT hok => ⟨fun l hl => ?_, hok.2⟩
      obtain ⟨P, hP, hok⟩ := hok.1 l hl
      exact ⟨P, hP, hok.mono (fun s hs' => hs l s (mem_srcs_frames hG hT hP hs')) fun k hk _ => set_live hk⟩
  · rename_i Ps st hx
    cases he
    have hlk := look_map (endEntry x Ps) S.env
    refine ⟨fun y => ?_, ?_, set_good x h.good⟩
    · by_cases hy : y = x
      · subst hy
        refine .inl ⟨set_eq _, fun e he => ?_⟩
        rw [hlk, hx] at he; simp [endEntry] at he; subst he; simp
      · rcases h.vars y with ⟨a, b⟩ | ⟨e, a, b, c⟩
        · refine .inl ⟨by rw [set_ne _ hy]; exact a, fun e he => ?_⟩
          rw [hlk] at he
          cases hh : look S.env y with
          | none => rw [hh] at he; cases he
          | some e' => rw [hh] at he; simp [hy, endEntry] at he; subst he; exact fun h => b _ hh h
        · refine .inr ⟨endEntry x Ps y e, by rw [hlk, a]; rfl, by simpa [endEntry, hy] using b, ?_⟩
          rw [set_ne _ hy]
          simp only [endEntry]
          cases hk : e.kind with
          | own => rw [hk] at c; cases hb : σ.env y <;> rw [hb] at c <;> exact c
          | bor Qs =>
            rw [hk] at c
            cases hb : σ.env y with
            | dead => rw [hb] at c; exact c
            | own _ => rw [hb] at c; exact c
            | bor ls =>
              rw [hb] at c
              exact partsOK_sub h hx (fun l hl => ⟨.v y, ls, hb, hl⟩) c
    · refine h.frames.map _ fun F hF t ht T hok => ⟨?_, hok.2.1, fun a ha => ?_⟩
      · exact partsOK_sub h hx (fun l hl => ⟨.tk, F, hF, t, ht, hl⟩) hok.1
      · simp only [mayUse_sub]; exact hok.2.2 a ha

theorem kills_cons (σ : DState) (x : Var) (K : List Var) : (σ.set x .dead).kills K = σ.kills (x :: K) := by
  simp only [DState.set, DState.kills, DState.mk.injEq, and_true]
  funext y
  by_cases h1 : y = x <;> by_cases h2 : y ∈ K <;> simp [h1, h2]

theorem kills_nil (σ : DState) : σ.kills [] = σ := by cases σ; simp [DState.kills]

theorem endVars_ok {K S S' σ} (h : R S σ) (he : endVars K S = some S') : R S' (σ.kills K) := by
  induction K generalizing S σ with
  | nil => cases he; rw [kills_nil]; exact h
  | cons x K ih =>
    simp only [endVars, Option.bind_eq_some_iff] at he
    obtain ⟨S1, h1, h2⟩ := he
    rw [← kills_cons]; exact ih (endVar_ok h h1) h2

theorem R.forget {S σ} (K : List Var) (h : R S σ) (hd : ∀ x, x ∈ K → σ.env x = .dead) :
    R { S with env := S.env.filter fun p => decide (p.1 ∉ K) } σ := by
  refine ⟨fun x => ?_, h.frames, h.good⟩
  simp only [VarOK, look_filter]
  by_cases hx : x ∈ K
  · simp only [hx, if_true]; exact .inl ⟨hd x hx, by simp⟩
  · simp only [hx, if_false]; exact h.vars x

theorem kills_reverse (σ : DState) (K : List Var) : σ.kills K.reverse = σ.kills K := by
  simp [DState.kills]

theorem endBlock_ok {K S S' σ} (h : R S σ) (he : endBlock K S = some S') : R S' (σ.kills K) := by
  simp only [endBlock, Option.map_eq_some_iff] at he
  obtain ⟨S1, h1, rfl⟩ := he
  exact (kills_reverse σ K ▸ endVars_ok h h1).forget K fun x hx => by simp [DState.kills, hx]

/-! ### weakening (where paths meet) -/

theorem leEnv_look : ∀ {A B : List (Var × Entry)}, leEnv A B = true → ∀ x,
    (look A x = none ∧ look B x = none) ∨ ∃ a b, look A x = some a ∧ look B x = some b ∧
      a.kind = b.kind ∧ (a.st ≠ .gone → b.st ≠ .gone) ∧ (b.st = .live → a.st = .live)
  | [], [], _, x => .inl ⟨rfl, rfl⟩
  | (y, a) :: A, (z, b) :: B, h, x => by
    simp only [leEnv, Bool.and_eq_true, decide_eq_true_eq] at h
    obtain ⟨⟨h1, h2, h3, h4⟩, h5⟩ := h
    subst h1
    simp only [look]
    split
    · exact .inr ⟨a, b, rfl, rfl, h2, h3, h4⟩
    · exact leEnv_look h5 x
  | [], _ :: _, h, _ => by simp [leEnv] at h
  | _ :: _, [], h, _ => by simp [leEnv] at h

theorem leFrames_ok {σ : DState} : ∀ {A : List (List DTask)} {B C}, FramesOK σ A B → leFrames B C = true →
    FramesOK σ A C
  | _, _, [], .nil, _ => .nil
  | _, _, [], .cons _ _, h => by simp [leFrames] at h
  | _, _, _ :: _, .nil, h => by simp [leFrames] at h
  | _, _, G :: C, .cons h1 h2, h => by
    simp only [leFrames, Bool.and_eq_true, List.all_eq_true, decide_eq_true_eq] at h
    exact .cons (fun t ht => let ⟨T, hT, hok⟩ := h1 t ht; ⟨T, h.1 T hT, hok⟩) (leFrames_ok h2 h.2)

theorem R.weaken {A B σ} (h : R A σ) (hle : le A B = true) : R B σ := by
  simp only [le, Bool.and_eq_true] at hle
  refine ⟨fun x => ?_, leFrames_ok h.frames hle.2, h.good⟩
  rcases leEnv_look hle.1 x with ⟨h1, h2⟩ | ⟨a, b, h1, h2, h3, h4, h5⟩
  · rcases h.vars x with ⟨c, _⟩ | ⟨e, c, _⟩
    · exact .inl ⟨c, by simp [h2]⟩
    · rw [h1] at c; cases c
  · rcases h.vars x with ⟨c, d⟩ | ⟨e, c, d, f⟩
    · refine .inl ⟨c, fun e he => ?_⟩
      rw [h2] at he; cases he
      exact fun hb => d a h1 (h5 hb)
    · rw [h1] at c; cases c
      exact .inr ⟨b, h2, h4 d, h3 ▸ f⟩

/-! ### declaring names, making borrows, starting tasks -/

theorem decl_ok {S σ x} (h : R S σ) (hd : canDeclare S x = true) (k : Kind) (b : DBind) (n : Nat)
    (hk : ∀ τ, KindOK τ k b) (hb : ∀ ls, b = .bor ls → ls = [])
    (ho : ∀ c, b = .own c → c = σ.next ∧ n = σ.next + 1) (hn : σ.next ≤ n) :
    R { S with env := (x, ⟨k, .live⟩) :: S.env } { σ.set x b with next := n } := by
  simp only [canDeclare, Bool.and_eq_true, Option.isNone_iff_eq_none] at hd
  have hx : σ.env x = .dead := by
    rcases h.vars x with ⟨a, _⟩ | ⟨e, a, _⟩
    · exact a
    · rw [hd.1] at a; cases a
  let τ : DState := { σ.set x b with next := n }
  have hne : ∀ y, y ≠ x → τ.env y = σ.env y := fun y hy => set_ne b hy
  have heq : τ.env x = b := set_eq b
  have hin : ∀ hd l, In τ hd l → In σ hd l := by
    intro hd l hl
    cases hd with
    | tk => exact hl
    | v y =>
      obtain ⟨ls, h1, h2⟩ := hl
      by_cases hy : y = x
      · subst hy; rw [heq] at h1; rw [hb ls h1] at h2; cases h2
      · exact ⟨ls, hne y hy ▸ h1, h2⟩
  have hlv : ∀ l, Live τ l → Live σ l := fun l ⟨hd, h'⟩ => ⟨hd, hin hd l h'⟩
  have hs : ∀ l s, SrcOK σ l s → SrcOK τ l s := fun l s hok => by
    have hr : s.root ≠ x := by
      intro hr
      rcases hok with ⟨_, ⟨c, a, _⟩ | ⟨ls, _, _, _, _, a, _⟩⟩ <;> rw [hr, hx] at a <;> cases a
    exact hok.mono (fun c hc => (hne _ hr).trans hc) (fun ls hc => ⟨ls, (hne _ hr).trans hc, fun _ => id⟩)
      fun k hk _ => hlv k hk
  have hp : ∀ Ps ls, PartsOK σ Ps ls → PartsOK τ Ps ls := fun Ps ls hok l hl =>
    let ⟨P, hP, hh⟩ := hok l hl
    ⟨P, hP, hh.mono (fun s _ => hs l s) fun k hk _ => hlv k hk⟩
  refine ⟨fun y => ?_, h.frames.imp fun F _ t _ G _ T _ hok => ⟨hp _ _ hok.1, hok.2⟩, ?_⟩
  · by_cases hy : y = x
    · subst hy
      exact .inr ⟨⟨k, .live⟩, by simp [look], by simp, by rw [show (_ : DState).env y = b from heq]; exact hk _⟩
    · simp only [VarOK, look, hy, if_false]
      rw [show (_ : DState).env y = σ.env y from hne y hy]
      refine (h.vars y).imp id fun ⟨e, a, c, d⟩ => ⟨e, a, c, ?_⟩
      revert d; cases e.kind <;> cases σ.env y <;> simp only [KindOK] <;> first | exact id | exact hp _ _
  · have hnew : ∀ c, b = .own c → ∀ y, σ.env y ≠ .own c := fun c hc y hy => by
      have := h.good.slot y c hy; have := (ho c hc).1; omega
    exact {
      uniq := fun a b' l j h1 h2 => h.good.uniq a b' l j (hin _ _ h1) (hin _ _ h2)
      bound := fun l h1 => by
        obtain ⟨a, b', c⟩ := h.good.bound l (hlv l h1)
        exact ⟨Nat.lt_of_lt_of_le a hn, b', fun d hd => Nat.lt_of_lt_of_le (c d hd) hn⟩
      useM := fun l h1 => h.good.useM l (hlv l h1)
      axm := fun l k h1 h2 => h.good.axm l k (hlv l h1) (hlv k h2)
      same := fun y l k h1 h2 => h.good.same y l k (hin _ _ h1) (hin _ _ h2)
      owns := fun y z c h1 h2 => by
        by_cases hy : y = x <;> by_cases hz : z = x
        · exact hy.trans hz.symm
        · subst hy; exact absurd ((hne z hz).symm.trans h2) (hnew c (heq.symm.trans h1) z)
        · subst hz; exact absurd ((hne y hy).symm.trans h1) (hnew c (heq.symm.trans h2) y)
        · exact h.good.owns y z c ((hne y hy).symm.trans h1) ((hne z hz).symm.trans h2)
      slot := fun y c h1 => by
        by_cases hy : y = x
        · subst hy; have := ho c (heq.symm.trans h1); show c < n; omega
        · exact Nat.lt_of_lt_of_le (h.good.slot y c ((hne y hy).symm.trans h1)) hn }

/-- state while the parts of the new borrow `x` are being added -/
structure Building (S : SState) (σ : DState) (x : Var) : Prop where
  ok   : R S σ
  live : ∃ Ps, look S.env x = some ⟨.bor Ps, .live⟩
  free : ∀ s, s ∈ S.srcs → s.root ≠ x

theorem Building.env {S σ x} (h : Building S σ x) : ∃ Ps ls, look S.env x = some ⟨.bor Ps, .live⟩ ∧
    σ.env x = .bor ls ∧ PartsOK σ Ps ls := by
  obtain ⟨Ps, hx⟩ := h.live
  rcases h.ok.vars x with ⟨_, b⟩ | ⟨e, a, _, c⟩
  · exact absurd rfl (b _ hx)
  · rw [hx] at a; cases a
    cases hb : σ.env x with
    | dead => rw [hb] at c; exact c.elim
    | own _ => rw [hb] at c; exact c.elim
    | bor ls => rw [hb] at c; exact ⟨Ps, ls, hx, rfl, c⟩

theorem addPart_srcs {S x P s} (h : s ∈ (addPart S x P).srcs) : s ∈ S.srcs ∨ s ∈ P.srcs := by
  simp only [SState.srcs, addPart, List.mem_append] at h ⊢
  rcases h with h | h
  · obtain ⟨p, hp, hs⟩ := List.mem_flatMap.1 h
    obtain ⟨⟨y, k, st⟩, hq, rfl⟩ := List.mem_map.1 hp
    have old : s ∈ Entry.srcs ⟨k, st⟩ → s ∈ S.env.flatMap (fun p => p.2.srcs) := fun h =>
      List.mem_flatMap.2 ⟨_, hq, h⟩
    by_cases hy : y = x
    · simp only [hy, if_true] at hs
      cases k with
      | own => exact .inl (.inl (old hs))
      | bor Ps =>
        simp only [Entry.srcs, partSrcs] at hs old
        split at hs
        · cases hs
        · rename_i hg
          rw [List.flatMap_append, List.mem_append] at hs
          rcases hs with hs | hs
          · simp only [hg, if_false] at old; exact .inl (.inl (old hs))
          · simp at hs; exact .inr hs
    · simp only [hy, if_false] at hs; exact .inl (.inl (old hs))
  · exact .inl (.inr h)

theorem add_ok {S σ x P N} (h : Building S σ x)
    (hroot : ∀ s, s ∈ P.srcs → s.root ≠ x)
    (n1 : ∀ l, l ∈ N → σ.next ≤ l.id ∧ l.id < σ.next + σ.next + 1 ∧ (∀ i, i ∈ l.anc → i < σ.next) ∧
      ∀ c, l.cell = .tmp c → c < σ.next + σ.next + 1)
    (n2 : ∀ l, l ∈ N → l.use = .mut → l.mode = .mut)
    (n3 : ∀ l, l ∈ N → ∀ k, Live σ k → l.cell = k.cell → ov l.path k.path →
      (l.mode = .mut ∨ k.mode = .mut) → k.id ∈ l.anc)
    (n4 : ∀ l, l ∈ N → ∀ k, k ∈ N → l.id = k.id → l = k)
    (n5 : ∀ l, l ∈ N → ∀ k, k ∈ N → l.id ≠ k.id → l.cell = k.cell → ov l.path k.path →
      ¬ (l.mode = .mut ∨ k.mode = .mut))
    (n6 : ∀ l, l ∈ N → ∀ k, In σ (.v x) k → k.id ∉ l.anc)
    (n7 : ∀ l, l ∈ N → PartOK σ l P) :
    Building (addPart S x P) (addTo σ x N) x := by
  obtain ⟨Ps, ls, hx, he, hPs⟩ := h.env
  have hr := h.ok
  have hg := hr.good
  let τ := addTo σ x N
  have heq : τ.env x = .bor (ls ++ N) := by simp [τ, addTo, he]
  have hne : ∀ y, y ≠ x → τ.env y = σ.env y := fun y hy => by simp [τ, addTo, hy]
  have hin : ∀ hd l, In τ hd l → In σ hd l ∨ (hd = .v x ∧ l ∈ N) := by
    intro hd l hl
    cases hd with
    | tk => exact .inl hl
    | v y =>
      obtain ⟨ls', h1, h2⟩ := hl
      by_cases hy : y = x
      · subst hy; rw [heq] at h1; cases h1
        rcases List.mem_append.1 h2 with h2 | h2
        · exact .inl ⟨ls, he, h2⟩
        · exact .inr ⟨rfl, h2⟩
      · exact .inl ⟨ls', hne y hy ▸ h1, h2⟩
  have hlv : ∀ l, Live τ l → Live σ l ∨ l ∈ N := fun l ⟨hd, h'⟩ =>
    (hin hd l h').imp (fun h => ⟨hd, h⟩) And.right
  have hs : ∀ l s, (∀ i, i ∈ l.anc → i < σ.next) → SrcOK σ l s → SrcOK τ l s := fun l s hi hok => by
    refine hok.mono (fun c hc => ?_) (fun ls' hc => ?_) fun k hk hki => ?_
    · by_cases hy : s.root = x
      · rw [hy, he] at hc; cases hc
      · exact (hne _ hy).trans hc
    · by_cases hy : s.root = x
      · rw [hy, he] at hc; cases hc
        exact ⟨_, by rw [hy]; exact heq, fun k hk => List.mem_append_left _ hk⟩
      · exact ⟨ls', (hne _ hy).trans hc, fun _ => id⟩
    · rcases hlv k hk with hk | hk
      · exact hk
      · have := (n1 k hk).1; have := hi _ hki; omega
  have hpt : ∀ l Q, (∀ i, i ∈ l.anc → i < σ.next) → PartOK σ l Q → PartOK τ l Q := fun l Q hi hok =>
    hok.mono (fun s _ => hs l s hi) fun k hk hki => by
      rcases hlv k hk with hk | hk
      · exact hk
      · have := (n1 k hk).1; have := hi _ hki; omega
  have hanc : ∀ l, Live σ l → ∀ i, i ∈ l.anc → i < σ.next := fun l hl i hi => by
    have := (hg.bound l hl).1; have := (hg.bound l hl).2.1 i hi; omega
  have hp : ∀ Ps ls, (∀ l, l ∈ ls → Live σ l) → PartsOK σ Ps ls → PartsOK τ Ps ls := fun Ps ls hl hok l hm =>
    let ⟨P, hP, hh⟩ := hok l hm
    ⟨P, hP, hpt l P (hanc l (hl l hm)) hh⟩
  have hlk : ∀ y, look (addPart S x P).env y = (look S.env y).map fun e => if y = x then
      { e with kind := match e.kind with | .own => .own | .bor Ps => .bor (Ps ++ [P]) } else e :=
    look_map (fun y (e : Entry) => if y = x then
      { e with kind := match e.kind with | .own => Kind.own | .bor Ps => .bor (Ps ++ [P]) } else e) S.env
  have hlkx : look (addPart S x P).env x = some ⟨.bor (Ps ++ [P]), .live⟩ := by rw [hlk, hx]; simp
  refine ⟨⟨fun y => ?_, ?_, ?_⟩, ⟨_, hlkx⟩, fun s hs => (addPart_srcs hs).elim (h.free s) (hroot s)⟩
  · by_cases hy : y = x
    · subst hy
      refine .inr ⟨_, hlkx, by simp, ?_⟩
      rw [heq]
      intro l hl
      rcases List.mem_append.1 hl with hl | hl
      · obtain ⟨Q, hQ, hok⟩ := hp Ps ls (fun l hl => ⟨.v y, ls, he, hl⟩) hPs l hl
        exact ⟨Q, List.mem_append_left _ hQ, hok⟩
      · exact ⟨P, List.mem_append_right _ List.mem_cons_self, hpt l P (n1 l hl).2.2.1 (n7 l hl)⟩
    · simp only [VarOK, hlk, hy, if_false, Option.map_id']
      rw [show (addTo σ x N).env y = σ.env y from hne y hy]
      refine (hr.vars y).imp id fun ⟨e, a, c, d⟩ => ⟨e, a, c, ?_⟩
      revert d; cases e.kind <;> cases hb : σ.env y <;> simp only [KindOK] <;>
        first | exact id | exact hp _ _ fun l hl => ⟨.v y, _, hb, hl⟩
  · exact hr.frames.imp fun F hF t ht G _ T _ hok =>
      ⟨hp _ _ (fun l hl => ⟨.tk, F, hF, t, ht, hl⟩) hok.1, hok.2⟩
  · have hold : ∀ l, Live σ l → ∀ k, k ∈ N → l.id ≠ k.id := fun l hl k hk e => by
      have := (hg.bound l hl).1; have := (n1 k hk).1; omega
    exact {
      uniq := fun a b l j h1 h2 e => by
        rcases hin _ _ h1 with a1 | ⟨e1, a1⟩ <;> rcases hin _ _ h2 with a2 | ⟨e2, a2⟩
        · exact hg.uniq a b l j a1 a2 e
        · exact absurd e (hold l ⟨_, a1⟩ j a2)
        · exact absurd e.symm (hold j ⟨_, a2⟩ l a1)
        · exact ⟨e1.trans e2.symm, n4 l a1 j a2 e⟩
      bound := fun l h1 => by
        rcases hlv l h1 with h1 | h1
        · obtain ⟨a, b, c⟩ := hg.bound l h1
          refine ⟨?_, b, fun d hd => ?_⟩
          · show l.id < σ.next + σ.next + 1; omega
          · have := c d hd; show d < σ.next + σ.next + 1; omega
        · obtain ⟨a, b, c, d⟩ := n1 l h1
          exact ⟨b, fun i hi => Nat.lt_of_lt_of_le (c i hi) a, d⟩
      useM := fun l h1 => (hlv l h1).elim (hg.useM l) (n2 l)
      axm := fun l k h1 h2 e1 e2 e3 e4 => by
        rcases hlv l h1 with h1 | h1 <;> rcases hlv k h2 with h2 | h2
        · exact hg.axm l k h1 h2 e1 e2 e3 e4
        · exact .inr (n3 k h2 l h1 e2.symm e3.symm e4.symm)
        · exact .inl (n3 l h1 k h2 e2 e3 e4)
        · exact absurd e4 (n5 l h1 k h2 e1 e2 e3)
      same := fun y l k h1 h2 => by
        rcases hin _ _ h1 with a1 | ⟨e, a1⟩ <;> rcases hin _ _ h2 with a2 | ⟨e', a2⟩
        · exact hg.same y l k a1 a2
        · intro hi; have := hanc l ⟨_, a1⟩ _ hi; have := (n1 k a2).1; omega
        · exact n6 l a1 k (e ▸ a2)
        · intro hi; have := (n1 l a1).2.2.1 _ hi; have := (n1 k a2).1; omega
      owns := fun y z c h1 h2 => by
        by_cases hy : y = x
        · subst hy; rw [show (addTo σ y N).env y = _ from heq] at h1; cases h1
        by_cases hz : z = x
        · subst hz; rw [show (addTo σ z N).env z = _ from heq] at h2; cases h2
        exact hg.owns y z c ((hne y hy).symm.trans h1) ((hne z hz).symm.trans h2)
      slot := fun y c h1 => by
        by_cases hy : y = x
        · subst hy; rw [show (addTo σ y N).env y = _ from heq] at h1; cases h1
        have := hg.slot y c ((hne y hy).symm.trans h1)
        show c < σ.next + σ.next + 1; omega }

theorem attach_ok {S S' σ x P o} (h : Building S σ x) (hc : chkAttach x P S = some S')
    (he : Attach x P σ o) : ∃ τ, o = .ok τ ∧ Building S' τ x := by
  simp only [chkAttach, Option.ite_none_right_eq_some, Option.some.injEq] at hc
  obtain ⟨hc, rfl⟩ := hc
  have hsrc : ∀ s, s ∈ P.srcs → s.root ≠ x ∧ chkAcc S s.mode s.root s.path = true ∧
      (P.use = .mut → s.mode = .mut) := fun s hs => by
    have := List.all_eq_true.1 hc s hs
    simp only [Bool.and_eq_true, decide_eq_true_eq] at this
    exact ⟨this.1.1, this.1.2, this.2⟩
  have hroot : ∀ s, s ∈ P.static.srcs → s.root ≠ x := fun s hs => by
    obtain ⟨t, ht, rfl⟩ := List.mem_map.1 hs; exact (hsrc t ht).1
  have hr := h.ok
  have hg := hr.good
  rcases he with rfl | ⟨s, hs, rp, e, hi, he⟩
  · refine ⟨_, rfl, add_ok h hroot ?_ ?_ ?_ ?_ ?_ ?_ ?_⟩ <;> intro l hl <;> cases List.mem_singleton.1 hl
    · refine ⟨Nat.le_refl _, by show σ.next < _; omega, by simp, fun c hc => ?_⟩
      cases hc; omega
    · exact id
    · intro k hk hcell
      have := (hg.bound k hk).2.2 _ hcell.symm; omega
    · intro k hk _; exact (List.mem_singleton.1 hk).symm
    · intro k hk hne; cases List.mem_singleton.1 hk; exact absurd rfl hne
    · intro k _; simp
    · exact ⟨List.prefix_refl _, rfl, .inl ⟨⟨_, rfl⟩, by simp⟩⟩
  · obtain ⟨hz, hacc, hum⟩ := hsrc s hs
    have hok := chkAcc_ok (e := e) hr hacc hi
    have hnb : ¬ (AccBad σ s.mode s.root (rp ++ e) ∨ (P.use = .mut ∧ s.mode = .shr)) := by
      rintro (hb | ⟨h1, h2⟩)
      · exact hok hb
      · rw [hum h1] at h2; cases h2
    have hq : erS s.path <+: er (rp ++ e) := er_inst hi ▸ er_app rp e
    have hst : (⟨s.mode, s.root, erS s.path⟩ : Src) ∈ P.static.srcs := List.mem_map_of_mem hs
    rcases he with ⟨hb, _⟩ | ⟨_, rfl⟩
    · exact absurd hb hnb
    refine ⟨_, rfl, ?_⟩
    cases hb : σ.env s.root with
    | dead => exact absurd (by simp [AccBad, hb]) hok
    | own c =>
      simp only [newLoans, hb]
      simp only [AccBad, hb] at hok
      refine add_ok h hroot ?_ ?_ ?_ ?_ ?_ ?_ ?_ <;> intro l hl <;> cases List.mem_singleton.1 hl
      · exact ⟨Nat.le_refl _, by show σ.next < _; omega, by simp, fun c hc => by cases hc⟩
      · exact hum
      · intro k hk hcell hov hm
        exact absurd ⟨k, hk, by simp, hcell.symm, hov.symm, hm⟩ hok
      · intro k hk _; exact (List.mem_singleton.1 hk).symm
      · intro k hk hne; cases List.mem_singleton.1 hk; exact absurd rfl hne
      · intro k _; simp
      · exact ⟨List.prefix_refl _, rfl, .inr ⟨_, hst, rfl, .inl ⟨c, hb, rfl, hq, by simp⟩⟩⟩
    | bor ls =>
      simp only [newLoans, hb]
      simp only [AccBad, hb] at hok
      have hd : ∀ l, l ∈ derive σ.next ls (rp ++ e) P.at_ s.mode P.use → ∃ k, k ∈ ls ∧ ∃ r u,
          strip k.at_ (rp ++ e) = some (r, u) ∧
          l = { id := σ.next + k.id, anc := k.id :: k.anc, at_ := P.at_ ++ r, cell := k.cell,
                path := k.path ++ u, mode := s.mode, use := P.use } := by
        intro l hl
        obtain ⟨k, hk, hl⟩ := List.mem_filterMap.1 hl
        obtain ⟨⟨r, u⟩, h1, h2⟩ := Option.map_eq_some_iff.1 hl
        exact ⟨k, hk, r, u, h1, h2.symm⟩
      have hkin : ∀ k, k ∈ ls → In σ (.v s.root) k := fun k hk => ⟨ls, hb, hk⟩
      have hkl : ∀ k, k ∈ ls → Live σ k := fun k hk => ⟨_, hkin k hk⟩
      have huse : ∀ k, k ∈ ls → ∀ r u, strip k.at_ (rp ++ e) = some (r, u) → s.mode = .mut → k.use = .mut := by
        intro k hk r u hst hm
        cases hh : k.use
        · exact absurd ⟨k, hk, r, u, hst, .inl ⟨hm, hh⟩⟩ hok
        · rfl
      refine add_ok h hroot ?_ ?_ ?_ ?_ ?_ ?_ ?_ <;> intro l hl <;>
        obtain ⟨k, hk, r, u, hstr, rfl⟩ := hd l hl
      · obtain ⟨b1, b2, b3⟩ := hg.bound k (hkl k hk)
        refine ⟨Nat.le_add_right _ _, by show σ.next + k.id < _; omega, fun i hi => ?_, fun c hc => ?_⟩
        · rcases List.mem_cons.1 hi with rfl | hi
          · exact b1
          · have := b2 i hi; omega
        · have := b3 c hc; omega
      · exact hum
      · intro j hj hcell hov hm
        refine Classical.byContradiction fun hn => hok ⟨k, hk, r, u, hstr, .inr ?_⟩
        exact ⟨j, hj, hn, hcell.symm, hov.symm, hm⟩
      · intro l' hl' hid
        obtain ⟨k', hk', r', u', hstr', rfl⟩ := hd l' hl'
        have : k.id = k'.id := by simp only at hid; omega
        obtain ⟨_, rfl⟩ := hg.uniq _ _ _ _ (hkin k hk) (hkin k' hk') this
        rw [hstr] at hstr'; cases hstr'; rfl
      · intro l' hl' hid hcell hov hm
        obtain ⟨k', hk', r', u', hstr', rfl⟩ := hd l' hl'
        have hne : k.id ≠ k'.id := fun h => hid (by simp only [h])
        have hm : s.mode = .mut := hm.elim id id
        have hov' : ov k.path k'.path :=
          ov_pre (List.prefix_append _ _) (ov_pre' (List.prefix_append _ _) hov)
        rcases hg.axm k k' (hkl k hk) (hkl k' hk') hne hcell hov'
          (.inl (hg.useM k (hkl k hk) (huse k hk _ _ hstr hm))) with a | a
        · exact hg.same _ k k' (hkin k hk) (hkin k' hk') a
        · exact hg.same _ k' k (hkin k' hk') (hkin k hk) a
      · intro j hj hi
        rcases List.mem_cons.1 hi with hi | hi
        · have := (hg.uniq _ _ _ _ hj (hkin k hk) hi).1
          cases this; exact hz rfl
        · obtain ⟨t, t1, t2, _⟩ := hr.child hj _ k (Nat.lt_succ_self _) (hkl k hk) hi
          cases t2; exact h.free t t1 rfl
      · refine ⟨List.prefix_append _ _, rfl, .inr ⟨_, hst, rfl, .inr ⟨ls, k, rp ++ e, r, u, hb, hk, hstr, hq,
          rfl, rfl, fun i hi => List.mem_cons.2 hi, huse k hk r u hstr, fun j _ hj => List.mem_cons.1 hj⟩⟩⟩

theorem attaches_ok {Ps S S' σ x o} (h : Building S σ x) (hc : chkAttaches x Ps S = some S')
    (he : Attaches x Ps σ o) : ∃ τ, o = .ok τ ∧ Building S' τ x := by
  induction Ps generalizing S σ with
  | nil => cases hc; exact ⟨σ, he, h⟩
  | cons P Ps ih =>
    simp only [chkAttaches, Option.bind_eq_some_iff] at hc
    obtain ⟨S1, h1, h2⟩ := hc
    rcases he with ⟨hb, _⟩ | ⟨σ1, h3, h4⟩
    · obtain ⟨τ, h5, _⟩ := attach_ok h h1 hb; cases h5
    · obtain ⟨τ, h5, h6⟩ := attach_ok h h1 h3; cases h5
      exact ih h6 h2 h4

theorem borrow_ok {Ps S S' σ x o} (h : R S σ) (hc : chkBorrow x Ps S = some S')
    (he : Attaches x Ps (σ.set x (.bor [])) o) : ∃ τ, o = .ok τ ∧ Building S' τ x := by
  simp only [chkBorrow, Option.ite_none_right_eq_some] at hc
  obtain ⟨hd, hc⟩ := hc
  have h1 := decl_ok h hd (.bor []) (.bor []) σ.next (fun _ _ h => by cases h)
    (fun _ h => by cases h; rfl) (fun _ h => by cases h) (Nat.le_refl _)
  refine attaches_ok ⟨h1, ⟨[], by simp [look]⟩, fun s hs => ?_⟩ hc he
  simp only [canDeclare, Bool.and_eq_true] at hd
  refine notLent_spec hd.2 ?_
  simpa [SState.srcs, Entry.srcs, partSrcs] using hs

theorem fin_ok {S σ o} (h : R S σ) (hf : Fin σ o) : ∃ τ, o = .ok τ ∧ R S τ := by
  rcases hf with ⟨hb, _⟩ | ⟨_, rfl⟩
  · exact absurd hb h.notBad
  · exact ⟨σ, rfl, h⟩

theorem launch_ok {S S' σ x acts o} (h : Building S σ x) (hc : chkLaunch x acts S = some S')
    (he : Launch x acts σ o) : ∃ τ, o = .ok τ ∧ R S' τ := by
  obtain ⟨Ps, ls, hx, hb, hPs⟩ := h.env
  have hr := h.ok
  have hg := hr.good
  unfold chkLaunch at hc
  rw [hx] at hc
  unfold Launch at he
  rw [hb] at he
  have hfr := hr.frames
  cases hsf : S.frames with
  | nil => rw [hsf] at hc; cases hc
  | cons G Gs =>
    rw [hsf] at hc hfr
    simp only [Option.ite_none_right_eq_some, Option.some.injEq, Bool.and_eq_true, List.all_eq_true] at hc
    obtain ⟨⟨hnl, hacts⟩, rfl⟩ := hc
    cases hdf : σ.frames with
    | nil => rw [hdf] at hfr; cases hfr
    | cons F Fs =>
      rw [hdf] at he hfr
      refine fin_ok ?_ he
      let τ : DState := { σ.set x .dead with frames := (⟨ls, acts⟩ :: F) :: Fs }
      have hin : ∀ hd l, In τ hd l → (In σ hd l ∧ hd ≠ .v x) ∨ (hd = .tk ∧ In σ (.v x) l) := by
        intro hd l hl
        cases hd with
        | v y =>
          obtain ⟨ls', h1, h2⟩ := hl
          by_cases hy : y = x
          · subst hy; rw [show τ.env y = _ from set_eq _] at h1; cases h1
          · exact .inl ⟨⟨ls', (set_ne _ hy).symm.trans h1, h2⟩, fun h => by cases h; exact hy rfl⟩
        | tk =>
          obtain ⟨F', hF, t, ht, hm⟩ := hl
          have old : ∀ F', F' ∈ F :: Fs → t ∈ F' → In σ .tk l := fun F' hF ht => ⟨F', hdf ▸ hF, t, ht, hm⟩
          rcases List.mem_cons.1 hF with rfl | hF
          · rcases List.mem_cons.1 ht with rfl | ht
            · exact .inr ⟨rfl, ls, hb, hm⟩
            · exact .inl ⟨old F List.mem_cons_self ht, by simp⟩
          · exact .inl ⟨old F' (List.mem_cons_of_mem _ hF) ht, by simp⟩
      have hlv : ∀ l, Live τ l → Live σ l := fun l ⟨hd, h'⟩ =>
        (hin hd l h').elim (fun h => ⟨_, h.1⟩) (fun h => ⟨_, h.2⟩)
      have hs : ∀ l s, s ∈ S.srcs → SrcOK σ l s → SrcOK τ l s := fun l s hm hok => by
        have hne := h.free s hm
        exact hok.mono (fun c hc => (set_ne _ hne).trans hc)
          (fun ls hc => ⟨ls, (set_ne _ hne).trans hc, fun _ => id⟩) fun k hk _ => hlv k hk
      have hp : ∀ Qs ls, (∀ P, P ∈ Qs → ∀ s, s ∈ P.srcs → s ∈ S.srcs) → PartsOK σ Qs ls → PartsOK τ Qs ls :=
        fun Qs ls hm hok l hl =>
          let ⟨P, hP, hh⟩ := hok l hl
          ⟨P, hP, hh.mono (fun s h1 => hs l s (hm P hP s h1)) fun k hk _ => hlv k hk⟩
      have hfr' : FramesOK τ (F :: Fs) (G :: Gs) := hfr.imp fun F hF t ht G' hG T hT hok =>
        ⟨hp _ _ (fun P hP s h1 => mem_srcs_frames (hsf ▸ hG) hT hP h1) hok.1, hok.2⟩
      refine ⟨fun y => ?_, ?_, ?_⟩
      · unfold VarOK
        rw [look_filter]
        simp only [List.mem_singleton]
        by_cases hy : y = x
        · subst hy; exact .inl ⟨set_eq _, by simp⟩
        · simp only [hy, if_false]
          rw [show (_ : DState).env y = σ.env y from set_ne _ hy]
          refine (hr.vars y).imp id fun ⟨e, a, c, d⟩ => ⟨e, a, c, ?_⟩
          revert d
          cases hk : e.kind <;> cases hb' : σ.env y <;> simp only [KindOK] <;>
            first | exact id | exact hp _ _ fun P hP s h1 => mem_srcs_env a c hk hP h1
      · cases hfr' with
        | cons h1 h2 =>
          refine .cons (fun t ht => ?_) h2
          rcases List.mem_cons.1 ht with rfl | ht
          · exact ⟨_, List.mem_cons_self, hp _ _ (fun P hP s h1 => mem_srcs_env hx (by simp) rfl hP h1) hPs,
              rfl, hacts⟩
          · obtain ⟨T, hT, hok⟩ := h1 t ht; exact ⟨T, List.mem_cons_of_mem _ hT, hok⟩
      · exact {
          uniq := fun a b l j h1 h2 e => by
            rcases hin _ _ h1 with ⟨a1, n1⟩ | ⟨e1, a1⟩ <;> rcases hin _ _ h2 with ⟨a2, n2⟩ | ⟨e2, a2⟩
            · exact hg.uniq a b l j a1 a2 e
            · exact absurd (hg.uniq _ _ l j a1 a2 e).1 n1
            · exact absurd (hg.uniq _ _ l j a1 a2 e).1.symm n2
            · exact ⟨e1.trans e2.symm, (hg.uniq _ _ l j a1 a2 e).2⟩
          bound := fun l h1 => hg.bound l (hlv l h1)
          useM := fun l h1 => hg.useM l (hlv l h1)
          axm := fun l k h1 h2 => hg.axm l k (hlv l h1) (hlv k h2)
          same := fun y l k h1 h2 => by
            rcases hin _ _ h1 with ⟨h1, _⟩ | ⟨e, _⟩
            · rcases hin _ _ h2 with ⟨h2, _⟩ | ⟨e, _⟩
              · exact hg.same y l k h1 h2
              · cases e
            · cases e
          owns := fun y z c h1 h2 => by
            have (y) (h1 : τ.env y = .own c) : σ.env y = .own c := by
              by_cases hy : y = x
              · subst hy; rw [show τ.env y = _ from set_eq _] at h1; cases h1
              · exact (set_ne _ hy).symm.trans h1
            exact hg.owns y z c (this y h1) (this z h2)
          slot := fun y c h1 => by
            by_cases hy : y = x
            · subst hy; rw [show τ.env y = _ from set_eq _] at h1; cases h1
            · exact hg.slot y c ((set_ne _ hy).symm.trans h1) }

theorem gives_ok {ys S S' σ o} (h : R S σ) (hc : chkGives ys S = some S') (he : Gives ys σ o) :
    ∃ τ, o = .ok τ ∧ R S' τ := by
  induction ys generalizing S σ with
  | nil => cases hc; exact ⟨σ, he, h⟩
  | cons y ys ih =>
    unfold chkGives at hc
    split at hc
    · rename_i hy
      obtain ⟨S1, h1, h2⟩ := Option.bind_eq_some_iff.1 hc
      rcases he with ⟨hb, _⟩ | ⟨_, he⟩
      · exfalso
        rcases h.vars y with ⟨_, b⟩ | ⟨e, a, _, c⟩
        · exact b _ hy rfl
        · rw [hy] at a; cases a
          cases hh : σ.env y with
          | own c => exact hb c hh
          | dead => rw [hh] at c; exact c
          | bor ls => rw [hh] at c; exact c
      · exact ih (endVar_ok h h1) h2 he
    · cases hc

theorem FramesOK.tail {σ : DState} {A B} (h : FramesOK σ A B) : FramesOK σ A.tail B.tail := by
  cases h with
  | nil => exact .nil
  | cons _ h => exact h

/-- changing only which tasks run, never adding a loan -/
theorem PartsOK.reframe {σ : DState} {Fs Ps ls} (h : PartsOK σ Ps ls)
    (hi : ∀ hd l, In { σ with frames := Fs } hd l → In σ hd l) : PartsOK { σ with frames := Fs } Ps ls :=
  fun l hl =>
    let ⟨P, hP, hok⟩ := h l hl
    have hlv : ∀ k, Live { σ with frames := Fs } k → Live σ k := fun k ⟨hd, h'⟩ => ⟨hd, hi hd k h'⟩
    ⟨P, hP, hok.mono (fun s _ hs => hs.mono (fun _ => id) (fun ls h => ⟨ls, h, fun _ => id⟩)
      fun k hk _ => hlv k hk) fun k hk _ => hlv k hk⟩

theorem R.reframe {S σ Fs Gs} (h : R S σ) (hi : ∀ hd l, In { σ with frames := Fs } hd l → In σ hd l)
    (hf : FramesOK { σ with frames := Fs } Fs Gs) :
    R { S with frames := Gs } { σ with frames := Fs } := by
  refine ⟨fun y => ?_, hf, h.good.shrink hi (fun _ _ => id) rfl⟩
  refine (h.vars y).imp id fun ⟨e, a, c, d⟩ => ⟨e, a, c, ?_⟩
  revert d
  show KindOK σ e.kind (σ.env y) → KindOK _ e.kind (σ.env y)
  cases e.kind <;> cases σ.env y <;> simp only [KindOK] <;> first | exact id | exact fun d => d.reframe hi

/-! ## 5. The theorem -/

theorem then_ok {Q k : DState → Out → Prop} {σ o} {Φ : DState → Prop}
    (hQ : ∀ o, Q σ o → ∃ τ, o = .ok τ ∧ Φ τ) (h : Then Q k σ o) : ∃ τ, Φ τ ∧ k τ o := by
  rcases h with ⟨h, _⟩ | ⟨τ, h, hk⟩
  · obtain ⟨_, h, _⟩ := hQ _ h; cases h
  · obtain ⟨_, h, hp⟩ := hQ _ h; cases h; exact ⟨τ, hp, hk⟩

theorem iter_ok {Q : DState → Out → Prop} {J : SState}
    (hQ : ∀ σ o, R J σ → Q σ o → ∃ τ, o = .ok τ ∧ R J τ) {σ o} (h : Iter Q σ o) :
    R J σ → ∃ τ, o = .ok τ ∧ R J τ := by
  induction h with
  | stop => exact fun h => ⟨_, rfl, h⟩
  | bad hb => exact fun h => by obtain ⟨_, h, _⟩ := hQ _ _ h hb; cases h
  | step h1 _ ih => exact fun h => by obtain ⟨_, h, hr⟩ := hQ _ _ h h1; cases h; exact ih hr

/-- One step of the invariant: from a state the checker describes, an accepted program ends in
    a state the checker describes, and never in `bad`. -/
theorem preserve (p : Stmt) : ∀ {S S' σ o}, R S σ → check p S = some S' → Exec p σ o →
    ∃ τ, o = .ok τ ∧ R S' τ := by
  -- a body followed by the end of its block
  have blk : ∀ (b : Stmt) (K : List Var), (∀ {S S' σ o}, R S σ → check b S = some S' → Exec b σ o →
      ∃ τ, o = .ok τ ∧ R S' τ) → ∀ {S S' σ o}, R S σ → (check b S).bind (endBlock K) = some S' →
      Then (Exec b) (fun σ => Fin (σ.kills K)) σ o → ∃ τ, o = .ok τ ∧ R S' τ := by
    intro b K ih S S' σ o h hc he
    obtain ⟨S1, h1, h2⟩ := Option.bind_eq_some_iff.1 hc
    obtain ⟨τ, hr, hf⟩ := then_ok (Φ := R S1) (fun o => ih h h1) he
    exact fin_ok (endBlock_ok hr h2) hf
  induction p with
  | skip => intro S S' σ o h hc he; cases hc; exact ⟨σ, he, h⟩
  | own x ys =>
    intro S S' σ o h hc he
    obtain ⟨S1, h1, h2⟩ := Option.bind_eq_some_iff.1 hc
    simp only [Option.ite_none_right_eq_some, Option.some.injEq] at h2
    obtain ⟨hd, rfl⟩ := h2
    obtain ⟨τ, hr, hf⟩ := then_ok (Φ := R S1) (fun o => gives_ok h h1) he
    exact fin_ok (decl_ok hr hd .own (.own τ.next) (τ.next + 1) (fun _ => trivial)
      (fun _ h => by cases h) (fun _ h => by cases h; exact ⟨rfl, rfl⟩) (Nat.le_succ _)) hf
  | borrow x Ps =>
    intro S S' σ o h hc he
    obtain ⟨τ, hr, hf⟩ := then_ok (Φ := fun τ => Building S' τ x) (fun o => borrow_ok h hc) he
    exact fin_ok hr.ok hf
  | acc m x q =>
    intro S S' σ o h hc he
    simp only [check, Option.ite_none_right_eq_some, Option.some.injEq] at hc
    obtain ⟨hc, rfl⟩ := hc
    obtain ⟨rp, hi, ⟨hb, _⟩ | ⟨_, rfl⟩⟩ := he
    · exact absurd (by rwa [List.append_nil]) (chkAcc_ok (e := []) h hc hi)
    · exact ⟨σ, rfl, h⟩
  | drop x =>
    intro S S' σ o h hc he
    unfold check at hc
    split at hc
    · rename_i k hx
      simp only [Option.ite_none_right_eq_some] at hc
      rcases he with ⟨hb, _⟩ | ⟨_, hf⟩
      · rcases h.vars x with ⟨_, b⟩ | ⟨e, a, _, c⟩
        · exact absurd rfl (b _ hx)
        · rw [hb] at c; cases hk : e.kind <;> rw [hk] at c <;> exact c.elim
      · exact fin_ok (endVar_ok h hc.2) hf
    · cases hc
  | seq a b iha ihb =>
    intro S S' σ o h hc he
    obtain ⟨S1, h1, h2⟩ := Option.bind_eq_some_iff.1 hc
    obtain ⟨τ, hr, hf⟩ := then_ok (Φ := R S1) (fun o => iha h h1) he
    exact ihb hr h2 hf
  | ite a b iha ihb =>
    intro S S' σ o h hc he
    obtain ⟨A, h1, hc⟩ := Option.bind_eq_some_iff.1 hc
    obtain ⟨B, h2, hc⟩ := Option.bind_eq_some_iff.1 hc
    simp only [Option.ite_none_right_eq_some, Option.some.injEq, Bool.and_eq_true] at hc
    obtain ⟨⟨la, lb⟩, rfl⟩ := hc
    rcases he with he | he
    · obtain ⟨τ, e, hr⟩ := blk a _ iha h h1 he; exact ⟨τ, e, hr.weaken la⟩
    · obtain ⟨τ, e, hr⟩ := blk b _ ihb h h2 he; exact ⟨τ, e, hr.weaken lb⟩
  | loop b ih =>
    intro S S' σ o h hc he
    obtain ⟨A, _, hc⟩ := Option.bind_eq_some_iff.1 hc
    obtain ⟨B, h2, hc⟩ := Option.bind_eq_some_iff.1 hc
    simp only [Option.ite_none_right_eq_some, Option.some.injEq, Bool.and_eq_true] at hc
    obtain ⟨⟨la, lb⟩, rfl⟩ := hc
    exact iter_ok (fun σ o hr hq => by
      obtain ⟨τ, e, hr⟩ := blk b _ ih hr h2 hq; exact ⟨τ, e, hr.weaken lb⟩) he (h.weaken la)
  | block keep b ih =>
    intro S S' σ o h hc he
    exact blk b _ ih h hc he
  | scope b ih =>
    intro S S' σ o h hc he
    obtain ⟨A, h1, rfl⟩ := Option.map_eq_some_iff.1 hc
    -- opening a scope changes no loan
    have hin : ∀ hd l, In { σ with frames := [] :: σ.frames } hd l → In σ hd l := by
      intro hd l hl
      cases hd with
      | v y => exact hl
      | tk =>
        obtain ⟨F, hF, t, ht, hm⟩ := hl
        rcases List.mem_cons.1 hF with rfl | hF
        · cases ht
        · exact ⟨F, hF, t, ht, hm⟩
    have h0 : R { S with frames := [] :: S.frames } { σ with frames := [] :: σ.frames } :=
      h.reframe hin (.cons (fun t ht => by cases ht)
        (h.frames.imp fun F _ t _ G _ T _ hok => ⟨hok.1.reframe hin, hok.2⟩))
    obtain ⟨τ, hr, hf⟩ := then_ok (Φ := R A) (fun o => blk b _ ih h0 h1) he
    refine fin_ok ?_ hf
    have hin' : ∀ hd l, In { τ with frames := τ.frames.tail } hd l → In τ hd l := by
      intro hd l hl
      cases hd with
      | v y => exact hl
      | tk => obtain ⟨F, hF, r⟩ := hl; exact ⟨F, List.mem_of_mem_tail hF, r⟩
    exact hr.reframe hin' (hr.frames.tail.imp fun F _ t _ G _ T _ hok => ⟨hok.1.reframe hin', hok.2⟩)
  | spawn x Ps acts =>
    intro S S' σ o h hc he
    obtain ⟨S1, h1, h2⟩ := Option.bind_eq_some_iff.1 hc
    obtain ⟨τ, hr, hf⟩ := then_ok (Φ := fun τ => Building S1 τ x) (fun o => borrow_ok h h1) he
    exact launch_ok hr h2 hf

theorem start_R (n : Nat) : R { env := [], frames := List.replicate n [] }
    { start with frames := List.replicate n [] } := by
  have hf : ∀ n (σ : DState), FramesOK σ (List.replicate n []) (List.replicate n []) := by
    intro n σ; induction n with
    | zero => exact .nil
    | succ n ih => exact .cons (fun t ht => by cases ht) ih
  have hn : ∀ hd l, ¬ In { start with frames := List.replicate n [] } hd l := by
    rintro (x | _) l h
    · obtain ⟨_, h, _⟩ := h; cases h
    · obtain ⟨F, hF, t, ht, _⟩ := h
      rw [(List.mem_replicate.1 hF).2] at ht; cases ht
  have hl : ∀ l, ¬ Live { start with frames := List.replicate n [] } l := fun l ⟨hd, h⟩ => hn hd l h
  exact ⟨fun x => .inl ⟨rfl, by simp [look]⟩, hf n _, {
    uniq := fun _ _ _ _ h => absurd h (hn _ _)
    bound := fun _ h => absurd h (hl _)
    useM := fun _ h => absurd h (hl _)
    axm := fun _ _ h => absurd h (hl _)
    same := fun _ _ _ h => absurd h (hn _ _)
    owns := fun _ _ _ h => by cases h
    slot := fun _ _ h => by cases h }⟩

/-- MAIN THEOREM. If the checker accepts `p`, no run of `p` goes wrong: whatever branches,
    loop counts, loan sources and array indexes the run picks, and whenever its tasks run. -/
theorem soundness (p : Stmt) (h : accepts p = true) (o : Out) (he : Exec p start o) : o ≠ .bad := by
  obtain ⟨S, hc⟩ := Option.isSome_iff_exists.1 h
  obtain ⟨τ, rfl, _⟩ := preserve p (start_R 0) hc he
  simp

theorem accepted_state {p : Stmt} (h : accepts p = true) {σ} (he : Exec p start (.ok σ)) : ¬ StateBad σ := by
  obtain ⟨S, hc⟩ := Option.isSome_iff_exists.1 h
  obtain ⟨τ, e, hr⟩ := preserve p (start_R 0) hc he
  cases e; exact hr.notBad

/-- Rule 2, many looks or one change: two live borrows of overlapping places are both looks,
    unless one was borrowed from the other. -/
theorem aliasing_xor_mutation {p : Stmt} (h : accepts p = true) {σ} (he : Exec p start (.ok σ))
    {l k : Loan} (hl : Live σ l) (hk : Live σ k) (hne : l.id ≠ k.id)
    (hc : l.cell = k.cell) (ho : ov l.path k.path) :
    (l.mode = .shr ∧ k.mode = .shr) ∨ k.id ∈ l.anc ∨ l.id ∈ k.anc := by
  have := accepted_state h he
  by_cases h1 : k.id ∈ l.anc
  · exact .inr (.inl h1)
  by_cases h2 : l.id ∈ k.anc
  · exact .inr (.inr h2)
  refine .inl ?_
  have hm : ¬ (l.mode = .mut ∨ k.mode = .mut) := fun hm =>
    this (.inr (.inl ⟨l, k, hl, hk, hne, hc, ho, hm, h1, h2⟩))
  revert hm; cases l.mode <;> cases k.mode <;> simp

/-- Rule 4: the owner a live borrow points into is still alive. -/
theorem no_dangling {p : Stmt} (h : accepts p = true) {σ} (he : Exec p start (.ok σ))
    {l : Loan} (hl : Live σ l) {c} (hc : l.cell = .slot c) : ∃ x, σ.env x = .own c :=
  Classical.byContradiction fun hn =>
    accepted_state h he (.inl ⟨l, hl, c, hc, fun x hx => hn ⟨x, hx⟩⟩)

/-- Rule 1: a value has one owner. -/
theorem single_owner {p : Stmt} (h : accepts p = true) {σ} (he : Exec p start (.ok σ))
    {x y c} (hx : σ.env x = .own c) (hy : σ.env y = .own c) : x = y :=
  Classical.byContradiction fun hn => accepted_state h he (.inr (.inr (.inl ⟨x, y, c, hn, hx, hy⟩)))

/-- No data race. `b` is a piece of a scope's body (one scope is open around it). Two borrows held
    by running tasks that overlap are both looks. There is no "borrowed from the other" exception
    here: nothing can be borrowed from what a task holds. -/
theorem no_task_race {b : Stmt} {S'} (h : check b { env := [], frames := [[]] } = some S') {σ}
    (he : Exec b { start with frames := [[]] } (.ok σ)) {l k : Loan}
    (hl : In σ .tk l) (hk : In σ .tk k) (hne : l.id ≠ k.id)
    (hc : l.cell = k.cell) (ho : ov l.path k.path) : l.mode = .shr ∧ k.mode = .shr := by
  obtain ⟨τ, e, hr⟩ := preserve b (start_R 1) h he
  cases e
  have no : ∀ {l k : Loan}, In σ .tk l → In σ .tk k → k.id ∉ l.anc := fun {l k} hl hk hi => by
    obtain ⟨s, _, hs, _⟩ := hr.child hk _ l (Nat.lt_succ_self _) ⟨_, hl⟩ hi
    cases hs
  have hm : ¬ (l.mode = .mut ∨ k.mode = .mut) := fun hm =>
    (hr.good.axm l k ⟨_, hl⟩ ⟨_, hk⟩ hne hc ho hm).elim (no hl hk) (no hk hl)
  revert hm; cases l.mode <;> cases k.mode <;> simp

/-! ### the semantics never gets stuck, so `soundness` is not true for lack of runs -/

theorem fin_total (σ : DState) : ∃ o, Fin σ o :=
  (Classical.em (StateBad σ)).elim (fun h => ⟨_, .inl ⟨h, rfl⟩⟩) (fun h => ⟨_, .inr ⟨h, rfl⟩⟩)

theorem then_total {Q k : DState → Out → Prop} {σ} (h : ∃ o, Q σ o) (hk : ∀ τ, ∃ o, k τ o) : ∃ o, Then Q k σ o := by
  obtain ⟨o, h⟩ := h
  cases o with
  | bad => exact ⟨_, .inl ⟨h, rfl⟩⟩
  | ok τ => obtain ⟨o, h'⟩ := hk τ; exact ⟨o, .inr ⟨τ, h, h'⟩⟩

theorem gives_total : ∀ ys σ, ∃ o, Gives ys σ o
  | [], σ => ⟨_, rfl⟩
  | y :: ys, σ => by
    by_cases h : ∃ c, σ.env y = .own c
    · obtain ⟨o, h'⟩ := gives_total ys (σ.set y .dead); exact ⟨o, .inr ⟨h, h'⟩⟩
    · exact ⟨_, .inl ⟨fun c hc => h ⟨c, hc⟩, rfl⟩⟩

theorem attaches_total (x : Var) : ∀ Ps σ, ∃ o, Attaches x Ps σ o
  | [], σ => ⟨_, rfl⟩
  | P :: Ps, σ => by
    obtain ⟨o, h⟩ := attaches_total x Ps _; exact ⟨o, .inr ⟨_, .inl rfl, h⟩⟩

theorem inst_total : ∀ p, ∃ r, Inst p r
  | [] => ⟨_, .nil⟩
  | .fld f :: p => (inst_total p).elim fun r h => ⟨_, .fld f h⟩
  | .idx :: p => (inst_total p).elim fun r h => ⟨_, .idx 0 h⟩

/-- every program has an outcome from every state -/
theorem exec_total (p : Stmt) : ∀ σ, ∃ o, Exec p σ o := by
  induction p with
  | skip => exact fun σ => ⟨_, rfl⟩
  | own x ys => exact fun σ => then_total (gives_total ys σ) fun _ => fin_total _
  | borrow x Ps => exact fun σ => then_total (attaches_total x Ps _) fun _ => fin_total _
  | acc m x p =>
    intro σ
    obtain ⟨rp, h⟩ := inst_total p
    by_cases hb : AccBad σ m x rp
    · exact ⟨_, rp, h, .inl ⟨hb, rfl⟩⟩
    · exact ⟨_, rp, h, .inr ⟨hb, rfl⟩⟩
  | drop x =>
    intro σ
    by_cases h : σ.env x = .dead
    · exact ⟨_, .inl ⟨h, rfl⟩⟩
    · exact (fin_total _).elim fun o ho => ⟨o, .inr ⟨h, ho⟩⟩
  | seq a b iha ihb => exact fun σ => then_total (iha σ) ihb
  | ite a b iha _ => exact fun σ => (then_total (iha σ) fun _ => fin_total _).elim fun o h => ⟨o, .inl h⟩
  | loop b _ => exact fun σ => ⟨_, .stop⟩
  | block keep b ih => exact fun σ => then_total (ih σ) fun _ => fin_total _
  | scope b ih => exact fun σ => then_total (then_total (ih _) fun _ => fin_total _) fun _ => fin_total _
  | spawn x Ps acts =>
    refine fun σ => then_total (attaches_total x Ps _) fun τ => ?_
    unfold Launch; split
    · exact ⟨_, rfl⟩
    · exact fin_total _

/-! ## 6. Examples

  Names: 0 = foo, 1 = xs, 2 = ys, 3 = x, 4 = y, 5 = z, 6 = t.  Fields: 0 = items, 1 = name, 2 = first,
  3 = second, 4 = curr.
-/
namespace Examples

infixr:60 " ;; " => Stmt.seq
abbrev new (x : Var) := Stmt.own x []
abbrev rd (x : Var) (p : List PE := []) := Stmt.acc .shr x p
abbrev wr (x : Var) (p : List PE := []) := Stmt.acc .mut x p
/-- `borrow x = y.p` -/
abbrev bo (x y : Var) (p : List PE := []) := Stmt.borrow x [⟨[], .shr, [⟨.shr, y, p⟩]⟩]
/-- `borrow mut x = y.p` -/
abbrev bm (x y : Var) (p : List PE := []) := Stmt.borrow x [⟨[], .mut, [⟨.mut, y, p⟩]⟩]
abbrev items : PE := .fld 0
abbrev name : PE := .fld 1
/-- `Zip { first: a, second: b, curr: 0 }` -/
abbrev zip (a b : Var) : List PartE :=
  [⟨[2], .shr, [⟨.shr, a, []⟩]⟩, ⟨[3], .shr, [⟨.shr, b, []⟩]⟩, ⟨[4], .mut, []⟩]
/-- `loans { a, b }` -/
abbrev smallest (a b : Var) : List PartE := [⟨[], .shr, [⟨.shr, a, []⟩, ⟨.shr, b, []⟩]⟩]

/-! ### accepted -/
-- §1 move, then use the new owner
example : accepts (new 1 ;; .own 2 [1] ;; wr 2 ;; rd 2) = true := by decide
-- §3 looks stack
example : accepts (new 0 ;; bo 3 0 [items] ;; bo 4 0 [items] ;; rd 3 ;; rd 4 ;; rd 0) = true := by decide
-- §3 a different field stays usable, for change too
example : accepts (new 0 ;; bm 3 0 [items, .idx] ;; wr 3 [name] ;; wr 0 [name] ;; rd 3) = true := by decide
-- §3 `drop` gives access back
example : accepts (new 0 ;; bm 3 0 [items, .idx] ;; .drop 3 ;; wr 0 [items]) = true := by decide
-- §3 reborrow: the child may write while its parent is frozen; then the parent is back
example : accepts (new 0 ;; bm 3 0 ;; bm 4 3 [items] ;; wr 4 ;; rd 3 [name] ;; .drop 4 ;; wr 3) = true := by decide
-- §4 `get` loans { mut self.items }, held by a plain `borrow`: other fields stay free
example : accepts (new 0 ;; .borrow 3 [⟨[], .shr, [⟨.mut, 0, [items]⟩]⟩] ;; rd 0 [name] ;; rd 3) = true := by decide
-- §7 a view that steps: `z.curr += 1; print(xs)`
example : accepts (new 1 ;; new 2 ;; .borrow 5 (zip 1 2) ;; wr 5 [.fld 4] ;; rd 1 ;; rd 5) = true := by decide
-- §7 a view that changes what it covers (Cursor)
example : accepts (new 1 ;; .borrow 5 [⟨[0], .mut, [⟨.mut, 1, []⟩]⟩, ⟨[4], .mut, []⟩] ;; wr 5 [items] ;;
    .drop 5 ;; rd 1) = true := by decide
-- §4 loaning a loan out of a block: `borrow x = { borrow mut y = foo.items; loan y[0] }`
example : accepts (new 0 ;; .block [3] (bm 4 0 [items] ;; bm 3 4 [.idx]) ;; wr 3 ;; .drop 3 ;; wr 0) = true := by decide
/-- a block's names end newest first, so a borrow may be of an owner made in the same block -/
example : accepts (.block [] (new 0 ;; bo 1 0 ;; rd 1)) = true := by decide
-- §8 a loop that borrows each element for change
example : accepts (new 0 ;; .loop (bm 3 0 [items, .idx] ;; wr 3 [name]) ;; wr 0) = true := by decide
-- §10 two tasks look; afterwards the owner may change it
example : accepts (new 0 ;; .scope (.spawn 3 [⟨[], .shr, [⟨.shr, 0, []⟩]⟩] [(.shr, [items])] ;;
    .spawn 4 [⟨[], .shr, [⟨.shr, 0, []⟩]⟩] [(.shr, [items])] ;; rd 0) ;; wr 0) = true := by decide
-- §10 two tasks change two fields
example : accepts (new 0 ;; .scope (.spawn 3 [⟨[], .mut, [⟨.mut, 0, [items]⟩]⟩] [(.mut, [])] ;;
    .spawn 4 [⟨[], .mut, [⟨.mut, 0, [name]⟩]⟩] [(.mut, [])])) = true := by decide
-- §10 one task per element, each looking at a shared outer value
example : accepts (new 0 ;; .scope (.loop (.spawn 3 [⟨[], .shr, [⟨.shr, 0, []⟩]⟩] [(.shr, [items])]))) = true := by decide

-- §10 a task per element: the loop variable ends, the task goes on borrowing from the list itself
example : accepts (new 0 ;; .scope (.loop (bo 3 0 [items, .idx] ;;
    .spawn 4 [⟨[], .shr, [⟨.shr, 3, []⟩]⟩] [(.shr, [name])]))) = true := by decide
-- §10 `spawn |own xs|`: the task gets its own data
example : accepts (new 1 ;; .scope (.own 6 [1] ;; .spawn 3 [⟨[], .mut, []⟩] [(.mut, [])])) = true := by decide

/-! ### rejected -/
-- §1 use after move
example : accepts (new 1 ;; .own 2 [1] ;; rd 1) = false := by decide
-- §1 given away on one path only
example : accepts (new 1 ;; .ite (.own 2 [1]) .skip ;; rd 1) = false := by decide
-- §3 a method that looks at all of `foo`
example : accepts (new 0 ;; bm 3 0 [items, .idx] ;; rd 0) = false := by decide
-- §3 two elements of one array for change
example : accepts (new 0 ;; bm 3 0 [items, .idx] ;; bm 4 0 [items, .idx]) = false := by decide
-- §3 give away while borrowed
example : accepts (new 0 ;; bo 3 0 [items] ;; .own 2 [0]) = false := by decide
-- §4 `smallest(xs, ys)` locks both
example : accepts (new 1 ;; new 2 ;; .borrow 3 (smallest 1 2) ;; wr 2) = false := by decide
-- §4 change through a plain `borrow`, even of a `mut` loan
example : accepts (new 0 ;; .borrow 3 [⟨[], .shr, [⟨.mut, 0, [items]⟩]⟩] ;; wr 3) = false := by decide
-- §5 a borrow leaves the block its source lives in
example : accepts (.block [3] (new 6 ;; bo 4 6 ;; bo 3 4)) = false := by decide
-- §5 a borrow dropped on one path still locks
example : accepts (new 0 ;; bo 3 0 ;; .ite (.drop 3) .skip ;; wr 0) = false := by decide
-- §5 end a borrow that something depends on
example : accepts (new 0 ;; bo 3 0 [items] ;; bo 4 3 ;; .drop 3) = false := by decide
-- §7 the frozen part of a view
example : accepts (new 1 ;; new 2 ;; .borrow 5 (zip 1 2) ;; wr 5 [.fld 2]) = false := by decide
-- §7 fill a `mut` field from a look
example : accepts (new 1 ;; .borrow 5 [⟨[0], .mut, [⟨.shr, 1, []⟩]⟩]) = false := by decide
-- §7 one view that takes the same place twice for change
example : accepts (new 1 ;; .borrow 5 [⟨[2], .mut, [⟨.mut, 1, []⟩]⟩, ⟨[3], .mut, [⟨.mut, 1, []⟩]⟩]) = false := by decide
-- §8 give an outer value away in a loop
example : accepts (new 1 ;; .loop (.own 2 [1])) = false := by decide
-- §10 change what a task looks at
example : accepts (new 0 ;; .scope (.spawn 3 [⟨[], .shr, [⟨.shr, 0, []⟩]⟩] [(.shr, [])] ;; wr 0)) = false := by decide
-- §10 a task borrows a local of the scope
example : accepts (.scope (new 6 ;; .spawn 3 [⟨[], .shr, [⟨.shr, 6, []⟩]⟩] [(.shr, [])])) = false := by decide
-- §8 + §10 one task per iteration, all changing the same value. One pass over the body sees nothing wrong.
abbrev spawnLoop : Stmt := .spawn 3 [⟨[], .mut, [⟨.mut, 1, []⟩]⟩] [(.mut, [])]
example : accepts (new 1 ;; .scope spawnLoop) = true := by decide
example : accepts (new 1 ;; .scope (.loop spawnLoop)) = false := by decide

-- the same through a loop variable: `for (borrow mut car in foo.items) { spawn |mut car| { ... } }`
example : accepts (new 0 ;; .scope (.loop (bm 3 0 [items, .idx] ;;
    .spawn 4 [⟨[], .mut, [⟨.mut, 3, []⟩]⟩] [(.mut, [name])]))) = false := by decide

/-! ### rejected programs that really have a bad run -/

theorem then_go {Q k : DState → Out → Prop} {σ τ} (h : Q σ .bad ∨ Q σ (.ok τ)) (hk : k τ .bad) : Then Q k σ .bad :=
  h.elim (fun h => .inl ⟨h, rfl⟩) (fun h => .inr ⟨τ, h, hk⟩)

theorem fin_go (σ : DState) : Fin σ .bad ∨ Fin σ (.ok σ) :=
  (Classical.em (StateBad σ)).imp (fun h => .inl ⟨h, rfl⟩) (fun h => .inr ⟨h, rfl⟩)

theorem new_go (x : Var) (σ : DState) : Exec (new x) σ .bad ∨
    Exec (new x) σ (.ok { σ.set x (.own σ.next) with next := σ.next + 1 }) :=
  (fin_go _).imp (fun h => .inr ⟨σ, rfl, h⟩) (fun h => .inr ⟨σ, rfl, h⟩)

/-- one part, taken from exactly the place written -/
theorem attach_go (x y : Var) (a : List Fld) (m : Mode) (σ : DState) :
    Attach x ⟨a, m, [⟨m, y, []⟩]⟩ σ .bad ∨
    Attach x ⟨a, m, [⟨m, y, []⟩]⟩ σ (.ok (addTo σ x (newLoans σ y [] a m m))) := by
  by_cases h : AccBad σ m y [] ∨ (m = .mut ∧ m = .shr)
  · exact .inl (.inr ⟨_, List.mem_cons_self, [], [], .nil, .inl ⟨h, rfl⟩⟩)
  · exact .inr (.inr ⟨_, List.mem_cons_self, [], [], .nil, .inr ⟨h, rfl⟩⟩)

/-- `borrow x = xs; own ys = xs`: `x` is left pointing at nothing -/
example : Exec (new 1 ;; bo 3 1 ;; .own 2 [1]) start .bad := by
  let σ : DState := ({ start.set 1 (.own 0) with next := 1 } : DState).set 3 (.bor [])
  let σ1 := addTo σ 3 (newLoans σ 1 [] [] .shr .shr)
  refine then_go (new_go 1 _) (then_go (τ := σ1) ?_ ?_)
  · rcases attach_go 3 1 [] .shr σ with h | h
    · exact .inl (.inl ⟨.inl ⟨h, rfl⟩, rfl⟩)
    · rcases fin_go σ1 with h' | h'
      · exact .inl (.inr ⟨_, .inr ⟨_, h, rfl⟩, h'⟩)
      · exact .inr (.inr ⟨_, .inr ⟨_, h, rfl⟩, h'⟩)
  · refine .inr ⟨_, .inr ⟨⟨0, rfl⟩, rfl⟩, .inl ⟨.inl ⟨_, ⟨.v 3, _, rfl, List.mem_cons_self⟩, 0, rfl, ?_⟩, rfl⟩⟩
    intro x
    by_cases h1 : x = 1 <;> by_cases h2 : x = 2 <;> by_cases h3 : x = 3 <;>
      simp [σ1, σ, DState.set, addTo, start, h1, h2, h3]

/-- `borrow mut z = Pair { first: mut xs, second: mut xs }`: two ways to change one value -/
example : Exec (new 1 ;; .borrow 5 [⟨[2], .mut, [⟨.mut, 1, []⟩]⟩, ⟨[3], .mut, [⟨.mut, 1, []⟩]⟩]) start .bad := by
  refine then_go (new_go 1 _) (.inl ⟨?_, rfl⟩)
  rcases attach_go 5 1 [2] .mut (({ start.set 1 (.own 0) with next := 1 } : DState).set 5 (.bor [])) with h | h
  · exact .inl ⟨h, rfl⟩
  · refine .inr ⟨_, h, .inl ⟨.inr ⟨_, List.mem_cons_self, [], [], .nil, .inl ⟨.inl ?_, rfl⟩⟩, rfl⟩⟩
    exact ⟨_, ⟨.v 5, _, rfl, List.mem_cons_self⟩, by simp, rfl, .inl (List.prefix_refl _), .inl rfl⟩

/-- `scope { while (..) { spawn |mut xs| { .. } } }`: the second pass gives `xs` to a second task
    while the first still holds it. A checker that looks at the body once accepts this. -/
example : Exec (new 1 ;; .scope (.loop spawnLoop)) start .bad := by
  refine then_go (new_go 1 _) (.inl ⟨.inl ⟨?_, rfl⟩, rfl⟩)
  let σ0 : DState := { start.set 1 (.own 0) with next := 1, frames := [[]] }
  let σ1 := addTo (σ0.set 3 (.bor [])) 3 (newLoans (σ0.set 3 (.bor [])) 1 [] [] .mut .mut)
  let σ2 : DState := { σ1.set 3 .dead with frames := [[⟨loansOf (σ1.env 3), [(.mut, [])]⟩]] }
  have go : ∀ {σ τ}, (Exec spawnLoop σ .bad ∨ Exec spawnLoop σ (.ok τ)) →
      Then (Exec spawnLoop) (fun σ => Fin (σ.kills spawnLoop.decls)) σ .bad ∨
      Then (Exec spawnLoop) (fun σ => Fin (σ.kills spawnLoop.decls)) σ (.ok τ) := by
    intro σ τ h
    rcases h with h | h
    · exact .inl (.inl ⟨h, rfl⟩)
    · have := fin_go (τ.kills [])
      rw [kills_nil] at this
      refine this.imp (fun h' => .inr ⟨τ, h, ?_⟩) (fun h' => .inr ⟨τ, h, ?_⟩) <;>
        (show Fin (τ.kills []) _; rw [kills_nil]; exact h')
  have first : Exec spawnLoop σ0 .bad ∨ Exec spawnLoop σ0 (.ok σ2) := by
    rcases attach_go 3 1 [] .mut (σ0.set 3 (.bor [])) with h | h
    · exact .inl (.inl ⟨.inl ⟨h, rfl⟩, rfl⟩)
    · exact (fin_go σ2).imp (fun h' => .inr ⟨σ1, .inr ⟨_, h, rfl⟩, h'⟩)
        (fun h' => .inr ⟨σ1, .inr ⟨_, h, rfl⟩, h'⟩)
  have second : Exec spawnLoop σ2 .bad := by
    refine .inl ⟨.inl ⟨.inr ⟨_, List.mem_cons_self, [], [], .nil, .inl ⟨.inl ?_, rfl⟩⟩, rfl⟩, rfl⟩
    refine ⟨_, ⟨.tk, _, List.mem_cons_self, _, List.mem_cons_self, List.mem_cons_self⟩, ?_, rfl,
      .inl (List.prefix_refl _), .inl rfl⟩
    simp
  rcases go first with h | h
  · exact .bad h
  · exact .step h (.bad (.inl ⟨second, rfl⟩))

end Examples
end Own

#print axioms Own.soundness
#print axioms Own.aliasing_xor_mutation
#print axioms Own.no_dangling
#print axioms Own.single_owner
#print axioms Own.no_task_race
#print axioms Own.exec_total
