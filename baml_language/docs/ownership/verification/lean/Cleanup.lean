/-
  Cleanup is safe: `defer` after a `loan`, thrown errors, cancelled tasks, and drop bodies of classes.
  Lean 4.24.0, no dependencies. Check with `lean Cleanup.lean`.

  A small language of its own, made for this question. `J` (section 3) is the static rule, `Step` (section 4) is the machine, `WfProg` says that
  every function and the main program is accepted. The theorems are about every state an accepted program can reach (`Reach`),
  in every order in which workers can run its tasks, and for every choice of which of two errors goes on.

  1  `defers_run_exactly_once`, `defers_run_newest_first`, `no_deadlock`
  2  `waiting_cleanup_is_undisturbed`, `no_race`
  3  `use_is_safe`, `names_alive`
  4  `closed_scope_is_empty`, `leaving_scope`, `cleanup_not_cancelled`
  5  `drop_bodies_run_exactly_once`, `drop_body_unborrowed`
  6  `Ex4.bad`: the clause must count a waiting drop body. With that, 2 covers it.
  The short rule ("check a `defer` where it is written, then keep its names"): `defer_stays_valid`, and its hole, `Ex5.bad`.

  Left out: types, frozen fields, what conditions evaluate to, `Mutex`, channels, closures other than the body of a `spawn`, the results of `await`,
  `loan` inside a `scope`, more than one `own` argument, views over several sources, drop bodies of nested values, and whether a cleanup body ends.
  Names must be fresh where they are declared (no hiding). Every live borrow counts at a `loan`, also a plain local one.
-/

set_option autoImplicit false
set_option linter.unusedVariables false
set_option linter.unusedSimpArgs false

namespace Cleanup

/-! ## 1. Places and modes -/

abbrev Var := Nat
abbrev Path := List Nat

/-- `shr` is a look, `mut` is for change -/
inductive Mode | shr | mut
deriving DecidableEq, Repr

/-- a path below some name, and what may be done there -/
abbrev Rt := Path × Mode
/-- a lock: name, path below it, mode. Clauses `loans { mut a.p, b }` are lists of these too. -/
abbrev Lk := Var × Rt

def MLe (a b : Mode) : Prop := a = .shr ∨ b = .mut
instance (a b : Mode) : Decidable (MLe a b) := by unfold MLe; infer_instance

/-- two uses of places below the same thing get in each other's way:
    one path is a prefix of the other, and one of the two changes something -/
def Clash (a b : Rt) : Prop := (a.2 = .mut ∨ b.2 = .mut) ∧ (a.1 <+: b.1 ∨ b.1 <+: a.1)
instance (a b : Rt) : Decidable (Clash a b) := by unfold Clash; infer_instance

/-- the use `r` is allowed by one of the entries of `al` -/
def Cov (al : List Rt) (r : Rt) : Prop := ∃ a ∈ al, a.1 <+: r.1 ∧ MLe r.2 a.2
instance (al : List Rt) (r : Rt) : Decidable (Cov al r) := by unfold Cov; infer_instance

/-! ## 2. Programs -/

/-- an argument or a capture: inside, `a` stands for the caller's place `y.p`, borrowed with mode `m` -/
structure Arg where
  a : Var
  y : Var
  p : Path
  m : Mode
deriving DecidableEq, Repr

/-- Code. Every constructor but `done`, `throw`, `loan` carries the code that follows it (`k`). -/
inductive Stmt
  | done
  /-- read or change the place `x.p` -/
  | acc (m : Mode) (x : Var) (p : Path) (k : Stmt)
  /-- `own x = C { .. }`; `dt` is the class if it has a drop body -/
  | own (x : Var) (dt : Option Nat) (k : Stmt)
  /-- `own y = own x` -/
  | mv (y x : Var) (k : Stmt)
  /-- `borrow x = y.p`; with a class it is a view over `y.p` whose class has a drop body -/
  | bor (x : Var) (m : Mode) (y : Var) (p : Path) (dt : Option Nat) (k : Stmt)
  /-- `borrow x = f(args, own y)`; `gv = some (a, y)` gives `y` away, `a` is its name inside -/
  | call (x : Var) (f : Nat) (args : List Arg) (gv : Option (Var × Var)) (k : Stmt)
  | drop (x : Var) (k : Stmt)
  | dfr (d k : Stmt)
  | block (b k : Stmt)
  /-- `{ b } catch { h }` -/
  | tr (b h k : Stmt)
  | throw (e : Nat)
  /-- `if (..) { a } else { b }`: the condition is not modelled, either may run -/
  | br (a b k : Stmt)
  /-- `while (..) { b }`: any number of passes -/
  | loop (b k : Stmt)
  /-- `loan y.p`, ends the function -/
  | loan (y : Var) (p : Path)
  | scope (b k : Stmt)
  /-- `spawn |args, own y| { b }` -/
  | spawn (args : List Arg) (gv : Option (Var × Var)) (b k : Stmt)
  /-- `spawn detached |own y| { b }` -/
  | detach (gv : Option (Var × Var)) (b k : Stmt)
  /-- a checkpoint: `await` or an IO call. May fail, and is where a cancelled task stops. -/
  | chk (k : Stmt)

/-- what a caller sees: borrowed parameters, an `own` parameter and its class, the clause, the result's mode -/
structure Sig where
  ps : List (Var × Mode)
  ow : Option (Var × Option Nat)
  cl : List Lk
  rm : Mode

structure Prog where
  sg   : Nat → Option Sig
  body : Nat → Stmt
  /-- the drop body of a class, written out for the value called `self` -/
  dtor : Nat → Var → Stmt

/-! ## 3. The static rule

  `J` walks the code the way `checker.py` does, one path at a time, with a table `Σ` of what the
  function still has open, newest first. It is the doc's rule, with one addition: at every point that can
  fail (a call, a checkpoint, a `throw`, the end of a loan) it also walks the way out. It knows
  other functions only by signature. It knows nothing of the run-time state of section 4. -/

inductive Kind | own | bor | call | par
deriving DecidableEq, Repr

/-- how a stretch of cleanup is under way: normal end, error, cancellation -/
inductive SSig | go | err | can
deriving DecidableEq, Repr

/-- a second error during cleanup: cancellation stays cancellation, everything else is an error -/
def SSig.cmb : SSig → SSig
  | .can => .can
  | _ => .err

/-- where to go on after a cleanup body -/
inductive SRet | sig (σ : SSig) | run (k : Stmt)

inductive SEnt
  /-- a name: what it may do (`al`), what it holds (`lk`), a drop body that hasn't run yet -/
  | nam (x : Var) (kd : Kind) (al : List Rt) (lk : List Lk) (dt : Option Nat)
  | dfr (d : Stmt)
  /-- a `scope` and what its tasks hold -/
  | scp (lk : List Lk)
  /-- end of a block; `k` follows -/
  | blk (k : Stmt)
  | tr (h k : Stmt)
  /-- end of a cleanup body -/
  | dm (r : SRet)

abbrev Tbl := List SEnt

def SEnt.lks : SEnt → List Lk
  | .nam _ _ _ lk _ => lk
  | .scp lk => lk
  | _ => []

def SEnt.isNam (x : Var) : SEnt → Bool
  | .nam y .. => x == y
  | _ => false

def Fresh (x : Var) (S : Tbl) : Prop := ∀ e ∈ S, e.isNam x = false
/-- nothing holds a borrow made through the name `x` -/
def NoLock (x : Var) (S : Tbl) : Prop := ∀ e ∈ S, ∀ l ∈ e.lks, l.1 ≠ x
def rm (x : Var) (S : Tbl) : Tbl := S.filter fun e => !e.isNam x
/-- the drop body of `x` has been started -/
def SEnt.dis (x : Var) : SEnt → SEnt
  | .nam y kd al lk dt => .nam y kd al lk (if x = y then none else dt)
  | e => e

/-- `x.p` may be used with mode `m` now: `x` is there, allows it, and nothing borrowed through `x` is in the way -/
def Ok (S : Tbl) (x : Var) (p : Path) (m : Mode) : Prop :=
  (∃ kd al lk dt, .nam x kd al lk dt ∈ S ∧ Cov al (p, m)) ∧
  ∀ e ∈ S, ∀ l ∈ e.lks, l.1 = x → ¬ Clash (p, m) l.2

/-- all arguments of one call, borrowed together -/
def OkArgs (S : Tbl) : List Arg → Prop
  | [] => True
  | a :: as => Ok S a.y a.p a.m ∧ (∀ b ∈ as, a.y = b.y → ¬ Clash (a.p, a.m) (b.p, b.m)) ∧ OkArgs S as

/-- what a clause says about the parameter `a` -/
def ral (cl : List Lk) (a : Var) : List Rt := cl.filterMap fun c => if c.1 = a then some c.2 else none
def argLk (args : List Arg) : List Lk := args.map fun A => (A.y, (A.p, A.m))
/-- a clause, seen from the caller -/
def clLk (cl : List Lk) (args : List Arg) : List Lk :=
  args.flatMap fun A => (ral cl A.a).map fun r => (A.y, (A.p ++ r.1, r.2))

def parE (a : Var) (m : Mode) : SEnt := .nam a .par [([], m)] [] none
def ownE (a : Var) (dt : Option Nat) : SEnt := .nam a .own [([], .mut)] [] dt
def owL : Option (Var × Option Nat) → Tbl
  | some (a, dt) => [ownE a dt]
  | none => []
/-- the table a function or a task starts with -/
def entry (ow : Option (Var × Option Nat)) (ps : List (Var × Mode)) : Tbl := owL ow ++ ps.map fun q => parE q.1 q.2

/-- what is left after a `loan`. The parameters shrink to what the clause lists, those it doesn't list are
    gone, so everything that waits is held to the clause. -/
def parkE (cl : List Lk) : SEnt → Option SEnt
  | .nam x kd al lk dt =>
    if kd = .par then (if ral cl x = [] then none else some (.nam x kd (ral cl x) lk dt)) else some (.nam x kd al lk dt)
  | .dfr d => some (.dfr d)
  | _ => none
/-- no `loan` out of a `scope` or a cleanup body -/
def Parkable (S : Tbl) : Prop := ∀ e ∈ S, match e with | .scp _ => False | .dm _ => False | _ => True
/-- every borrow still open is of something its source may lend -/
def Wf (S : Tbl) : Prop := ∀ e ∈ S, ∀ l ∈ e.lks, ∃ kd al lk dt, .nam l.1 kd al lk dt ∈ S ∧ Cov al l.2

def addl (l lk : List Lk) : List Lk := l ++ lk.filter fun q => !(l.contains q)
/-- the nearest `scope` takes the captures of a new task; a cleanup body needs its own `scope` -/
def sadd (lk : List Lk) : Tbl → Option Tbl
  | [] => none
  | .scp l :: S => some (.scp (addl l lk) :: S)
  | .dm _ :: _ => none
  | e :: S => (sadd lk S).map (e :: ·)

/-- giving `y` away: it is an owner here and nothing borrows it. Result: its class, and the table without it. -/
inductive SGive : Tbl → Option (Var × Var) → Tbl → Option (Var × Option Nat) → Prop
  | no {S} : SGive S none S none
  | yes {S a y al lk dt} : .nam y .own al lk dt ∈ S → NoLock y S → SGive S (some (a, y)) (rm y S) (some (a, dt))

/-- `fn`: a function body, must end in `loan` or `throw`. `top`: main, a task, or cleanup that waited. -/
inductive Ctx | fn (cl : List Lk) (rm : Mode) | top

inductive SCur | run (s : Stmt) | sg (σ : SSig)

def SRet.out : SRet → SCur
  | .sig σ => .sg σ
  | .run k => .run k
def SRet.bad : SRet → SCur
  | .sig σ => .sg σ.cmb
  | .run _ => .sg .err

/-- assumptions made at the head of a loop -/
abbrev Hyp := Ctx → Stmt → Tbl → Prop

inductive J (P : Prog) : Hyp → Ctx → SCur → Tbl → Prop
  | hyp {H cx s S} : H cx s S → J P H cx (.run s) S
  | done {H cx S} : J P H cx (.sg .go) S → J P H cx (.run .done) S
  | acc {H cx m x p k S} : Ok S x p m → J P H cx (.run k) S → J P H cx (.run (.acc m x p k)) S
  | own {H cx x dt k S} : Fresh x S → J P H cx (.run k) (ownE x dt :: S) → J P H cx (.run (.own x dt k)) S
  | mv {H cx y x a k S S' dt} : SGive S (some (a, x)) S' (some (a, dt)) → Fresh y S' →
      J P H cx (.run k) (ownE y dt :: S') → J P H cx (.run (.mv y x k)) S
  | bor {H cx x m y p dt k S} : Fresh x S → Ok S y p m →
      J P H cx (.run k) (.nam x .bor [([], m)] [(y, (p, m))] dt :: S) → J P H cx (.run (.bor x m y p dt k)) S
  /-- the caller sees only the signature. It locks what the clause says, may be left by an error, and
      isn't told whether cleanup waits. -/
  | call {H cx x f args gv k S S' G} : P.sg f = some G → SGive S gv S' G.ow → Fresh x S' → OkArgs S' args →
      args.map (fun A => (A.a, A.m)) = G.ps →
      J P H cx (.run k) (.nam x .call [([], G.rm)] (clLk G.cl args) none :: S') →
      J P H cx (.sg .err) S' → J P H cx (.sg .can) S' → J P H cx (.run (.call x f args gv k)) S
  | drop {H cx x k S kd al lk} : .nam x kd al lk none ∈ S → kd ≠ .par → NoLock x S →
      J P H cx (.run k) (rm x S) → (kd = .call → J P H cx (.sg .err) (rm x S)) → J P H cx (.run (.drop x k)) S
  | dropB {H cx x k S kd al lk c} : .nam x kd al lk (some c) ∈ S → kd ≠ .par → NoLock x S →
      J P H cx (.run (P.dtor c x)) (.dm (.run (.drop x k)) :: S.map (SEnt.dis x)) → J P H cx (.run (.drop x k)) S
  | dfr {H cx d k S} : J P H cx (.run k) (.dfr d :: S) → J P H cx (.run (.dfr d k)) S
  | block {H cx b k S} : J P H cx (.run b) (.blk k :: S) → J P H cx (.run (.block b k)) S
  | tr {H cx b h k S} : J P H cx (.run b) (.tr h k :: S) → J P H cx (.run (.tr b h k)) S
  | throw {H cx e S} : J P H cx (.sg .err) S → J P H cx (.run (.throw e)) S
  | br {H cx a b k S} : J P H cx (.run a) (.blk k :: S) → J P H cx (.run b) (.blk k :: S) → J P H cx (.run (.br a b k)) S
  /-- a pass that comes back to the head with the table it started from needs no second look -/
  | loop {H cx b k S} : J P (fun c s T => H c s T ∨ (c = cx ∧ s = .loop b k ∧ T = S)) cx (.run k) S →
      J P (fun c s T => H c s T ∨ (c = cx ∧ s = .loop b k ∧ T = S)) cx (.run b) (.blk (.loop b k) :: S) →
      J P H cx (.run (.loop b k)) S
  | loan {H cl m y p S} : Ok S y p m → Parkable S → Wf (S.filterMap (parkE cl)) →
      (∃ kd al lk dt, .nam y kd al lk dt ∈ S.filterMap (parkE cl) ∧ Cov al (p, m)) →
      J P (fun _ _ _ => False) .top (.sg .go) (S.filterMap (parkE cl)) → J P H (.fn cl m) (.run (.loan y p)) S
  | scope {H cx b k S} : J P H cx (.run b) (.scp [] :: .blk k :: S) → J P H cx (.run (.scope b k)) S
  | spawn {H cx args gv b k S S' S'' ow} : SGive S gv S' ow → OkArgs S' args → sadd (argLk args) S' = some S'' →
      (entry ow (args.map fun A => (A.a, A.m))).Pairwise (fun a b => ∀ x, a.isNam x = true → b.isNam x = false) →
      J P H cx (.run k) S'' →
      J P (fun _ _ _ => False) .top (.run b) (entry ow (args.map fun A => (A.a, A.m))) → J P H cx (.run (.spawn args gv b k)) S
  | detach {H cx gv b k S S' ow} : SGive S gv S' ow → J P H cx (.run k) S' →
      J P (fun _ _ _ => False) .top (.run b) (entry ow []) → J P H cx (.run (.detach gv b k)) S
  | chk {H cx k S} : J P H cx (.run k) S → J P H cx (.sg .err) S → J P H cx (.sg .can) S → J P H cx (.run (.chk k)) S
  -- the way out: names end and cleanup runs, newest first
  | nil {H cx σ} : (∀ cl m, cx = .fn cl m → σ ≠ .go) → J P H cx (.sg σ) []
  | nam {H cx σ x kd al lk S} : NoLock x (.nam x kd al lk none :: S) → J P H cx (.sg σ) S → (kd = .call → J P H cx (.sg σ.cmb) S) →
      J P H cx (.sg σ) (.nam x kd al lk none :: S)
  | namB {H cx σ x kd al lk c S} : NoLock x (.nam x kd al lk (some c) :: S) → J P H cx (.run (P.dtor c x)) (.dm (.sig σ) :: .nam x kd al lk none :: S) →
      J P H cx (.sg σ) (.nam x kd al lk (some c) :: S)
  | dfrR {H cx σ d S} : J P H cx (.run d) (.dm (.sig σ) :: S) → J P H cx (.sg σ) (.dfr d :: S)
  | scp {H cx σ lk S} : J P H cx (.sg σ) S → (σ = .go → J P H cx (.sg .err) S) → (σ = .go → J P H cx (.sg .can) S) →
      J P H cx (.sg σ) (.scp lk :: S)
  | blkGo {H cx k S} : J P H cx (.run k) S → J P H cx (.sg .go) (.blk k :: S)
  | blkUp {H cx σ k S} : σ ≠ .go → J P H cx (.sg σ) S → J P H cx (.sg σ) (.blk k :: S)
  | trGo {H cx h k S} : J P H cx (.run k) S → J P H cx (.sg .go) (.tr h k :: S)
  | trErr {H cx h k S} : J P H cx (.run h) (.blk k :: S) → J P H cx (.sg .err) (.tr h k :: S)
  | trCan {H cx h k S} : J P H cx (.sg .can) S → J P H cx (.sg .can) (.tr h k :: S)
  | dmGo {H cx r S} : J P H cx r.out S → J P H cx (.sg .go) (.dm r :: S)
  | dmErr {H cx r S} : J P H cx r.bad S → J P H cx (.sg .err) (.dm r :: S)
  /-- a cleanup body isn't cancelled (proved: `cleanup_not_cancelled`) -/
  | dmCan {H cx r S} : J P H cx (.sg .can) (.dm r :: S)

/-- no assumptions left -/
abbrev J0 (P : Prog) := J P (fun _ _ _ => False)

/-- a function is checked once, against its own signature -/
structure WfFn (P : Prog) (f : Nat) (G : Sig) : Prop where
  names  : (entry G.ow G.ps).Pairwise (fun a b => ∀ x, a.isNam x = true → b.isNam x = false)
  /-- the clause promises no more than the parameters allow -/
  clause : ∀ c ∈ G.cl, ∀ q ∈ G.ps, q.1 = c.1 → MLe c.2.2 q.2
  body   : J0 P (.fn G.cl G.rm) (.run (P.body f)) (entry G.ow G.ps)

/-- the whole program is accepted -/
structure WfProg (P : Prog) (main : Stmt) : Prop where
  fns  : ∀ f G, P.sg f = some G → WfFn P f G
  main : J0 P .top (.run main) []

/-! ## 4. The machine

  All frames of all tasks live in one table. Any frame that is not waiting may take the next step, so a run
  covers every order in which any number of workers can run the tasks. -/

/-- cleanup under way, with the errors it carries -/
inductive RSig | go | err (l : List Nat) | can (l : List Nat)
deriving DecidableEq, Repr

inductive RRet
  | sig (σ : RSig)
  | run (k : Stmt)
  /-- a call: on `loan`, declare `x`, holding `lk` -/
  | bind (x : Var) (m : Mode) (lk : List Lk) (k : Stmt)

inductive REnt
  /-- `id` is the borrow or owner at run time. `pk` is the frame whose cleanup waits for this name to end. -/
  | nam (x : Var) (kd : Kind) (al : List Rt) (lk : List Lk) (dt : Option (Nat × Nat)) (id : Nat) (pk : Option Nat)
  | dfr (id : Nat) (d : Stmt)
  | scp (s : Nat) (lk : List Lk) (ids : List Nat) (cn : Bool)
  | blk (k : Stmt)
  | tr (h k : Stmt)
  | dm (r : RRet)

inductive RCur
  | run (s : Stmt)
  | sg (σ : RSig)
  /-- waits for the frame `h`. `lk`: what it lent to `h`. -/
  | wait (h : Nat) (ret : RRet) (lk : List Lk)
  /-- has loaned, its cleanup waits for the caller. `lk`: what it loaned. -/
  | parked (lk : List Lk)

inductive Up
  | root
  | call (g : Nat)
  | task (g s : Nat)
deriving DecidableEq

structure Frame where
  cur  : RCur
  ents : List REnt
  cx   : Ctx
  up   : Up
  /-- frames and scopes this one is inside of -/
  anc  : List Nat
  /-- first frame of this task -/
  tid  : Nat
  /-- (first frame only) the task has been cancelled -/
  cf   : Bool
  /-- called from a cleanup body -/
  sh   : Bool
  /-- the parameters, which end with the frame -/
  pids : List Nat

/-- An owner or a borrow at run time. `rt`, `bp` say where it really points: the owner's id, and the path.
    `al` is what may be done below there. `ch` lists what it was borrowed through, up to the owner. -/
structure Node where
  ch : List Nat
  rt : Nat
  bp : Path
  al : List Rt
  hm : Nat
  nm : Var
  fs : List Nat

structure State where
  fr   : Nat → Option Frame
  tab  : Nat → Option Node
  nx   : Nat
  /-- every `defer` reached so far, and the frame that reached it -/
  reg  : List (Nat × Nat)
  /-- every `defer` started so far -/
  ran  : List Nat
  /-- every value made so far whose class has a drop body -/
  made : List Nat
  /-- every value whose drop body was started -/
  dead : List Nat

def upd {α} (f : Nat → Option α) (i : Nat) (v : Option α) : Nat → Option α := fun j => if j = i then v else f j

def look (es : List REnt) (x : Var) : Option Nat :=
  es.findSome? fun e => match e with | .nam y _ _ _ _ id _ => if x = y then some id else none | _ => none
def REnt.isNam (x : Var) : REnt → Bool
  | .nam y .. => x == y
  | _ => false
def rrm (x : Var) (es : List REnt) : List REnt := es.filter fun e => !e.isNam x
def REnt.dis (x : Var) : REnt → REnt
  | .nam y kd al lk dt id pk => .nam y kd al lk (if x = y then none else dt) id pk
  | e => e
def rparkE (cl : List Lk) : REnt → Option REnt
  | .nam x kd al lk dt id pk =>
    if kd = .par then (if ral cl x = [] then none else some (.nam x kd (ral cl x) lk dt id pk)) else some (.nam x kd al lk dt id pk)
  | .dfr i d => some (.dfr i d)
  | _ => none
/-- result: the scope's id, and the new entries -/
def radd (lk : List Lk) (is : List Nat) : List REnt → Option (Nat × List REnt)
  | [] => none
  | .scp s l ids cn :: es => some (s, .scp s (addl l lk) (ids ++ is) cn :: es)
  | .dm _ :: _ => none
  | e :: es => (radd lk is es).map fun q => (q.1, e :: q.2)

/-- `pol old new`: which errors go on when a second one is thrown during cleanup. All theorems hold for
    every `pol`. `newestGoesOn` (section 17) is the design's. -/
abbrev Pol := List Nat → List Nat → List Nat

def RSig.cmb (pol : Pol) : RSig → List Nat → RSig
  | .go, l => .err l
  | .err l₀, l => .err (pol l₀ l)
  | .can l₀, l => .can (pol l₀ l)
def RRet.out : RRet → Option RCur
  | .sig σ => some (.sg σ)
  | .run k => some (.run k)
  | .bind .. => none
/-- the cleanup body failed with `l` -/
def RRet.bad (pol : Pol) : RRet → List Nat → RCur
  | .sig σ, l => .sg (σ.cmb pol l)
  | _, l => .sg (.err l)
/-- a frame we waited for ended with `σ` -/
def resume (pol : Pol) (r : RRet) : RSig → Option RCur
  | .go => r.out
  | .err l => some (r.bad pol l)
  | .can l => match r with | .bind .. => some (.sg (.can l)) | _ => none

def REnt.isDm : REnt → Bool | .dm _ => true | _ => false
def NoDm (es : List REnt) : Prop := ∀ e ∈ es, e.isDm = false

/-- the frame's task is cancelled, and it is not in a cleanup body -/
def Canc (st : State) (F : Frame) : Prop :=
  F.sh = false ∧ NoDm F.ents ∧ ∃ R, st.fr F.tid = some R ∧ R.cf = true

/-- steps that change nothing but the frame's own place in the code -/
inductive LStep (pol : Pol) (cz : Prop) : RCur → List REnt → RCur → List REnt → Prop
  | done {es} : LStep pol cz (.run .done) es (.sg .go) es
  | acc {m x p k es} : LStep pol cz (.run (.acc m x p k)) es (.run k) es
  | block {b k es} : LStep pol cz (.run (.block b k)) es (.run b) (.blk k :: es)
  | tr {b h k es} : LStep pol cz (.run (.tr b h k)) es (.run b) (.tr h k :: es)
  | throw {e es} : LStep pol cz (.run (.throw e)) es (.sg (.err [e])) es
  | brl {a b k es} : LStep pol cz (.run (.br a b k)) es (.run a) (.blk k :: es)
  | brr {a b k es} : LStep pol cz (.run (.br a b k)) es (.run b) (.blk k :: es)
  | loopx {b k es} : LStep pol cz (.run (.loop b k)) es (.run k) es
  | loopi {b k es} : LStep pol cz (.run (.loop b k)) es (.run b) (.blk (.loop b k) :: es)
  | chkOk {k es} : ¬ cz → LStep pol cz (.run (.chk k)) es (.run k) es
  /-- the IO failed, or the awaited task did -/
  | chkErr {k es} (e : Nat) : ¬ cz → LStep pol cz (.run (.chk k)) es (.sg (.err [e])) es
  | chkCan {k es} : cz → LStep pol cz (.run (.chk k)) es (.sg (.can [])) es
  /-- waiting at the end of a `scope` is an `await` -/
  | scpCan {s lk ids cn es} : cz → LStep pol cz (.sg .go) (.scp s lk ids cn :: es) (.sg (.can [])) (.scp s lk ids cn :: es)
  | blkGo {k es} : LStep pol cz (.sg .go) (.blk k :: es) (.run k) es
  | blkUp {σ k es} : σ ≠ .go → LStep pol cz (.sg σ) (.blk k :: es) (.sg σ) es
  | trGo {h k es} : LStep pol cz (.sg .go) (.tr h k :: es) (.run k) es
  | trErr {l h k es} : LStep pol cz (.sg (.err l)) (.tr h k :: es) (.run h) (.blk k :: es)
  /-- a cancellation can't be caught -/
  | trCan {l h k es} : LStep pol cz (.sg (.can l)) (.tr h k :: es) (.sg (.can l)) es
  | dmGo {r c es} : r.out = some c → LStep pol cz (.sg .go) (.dm r :: es) c es
  /-- a cleanup body threw: the rest of the cleanup still runs -/
  | dmErr {r l es} : LStep pol cz (.sg (.err l)) (.dm r :: es) (r.bad pol l) es

/-- where a drop body goes on: the name `x` still has to end -/
def RRet.again (x : Var) : RRet → RRet
  | .run k => .run (.drop x k)
  | r => r

/-- the name `x` is about to end: at the end of its block, or by `drop`. Last: where to go on. -/
inductive Ends : RCur → List REnt → Var → RRet → Prop
  | pop {σ x kd al lk dt id pk es} : kd ≠ .par → Ends (.sg σ) (.nam x kd al lk dt id pk :: es) x (.sig σ)
  | drop {x k es} : Ends (.run (.drop x k)) es x (.run k)

def setF (st : State) (f : Nat) (F : Frame) : State := { st with fr := upd st.fr f (some F) }

/-- `x`, with id `id`, is gone -/
def relF (st : State) (f : Nat) (F : Frame) (x : Var) (id : Nat) (c : RCur) : State :=
  { st with fr := upd st.fr f (some { F with cur := c, ents := rrm x F.ents }), tab := upd st.tab id none }

def ownN (f : Nat) (F : Frame) (n : Nat) (x : Var) : Node :=
  { ch := [], rt := n, bp := [], al := [([], .mut)], hm := f, nm := x, fs := f :: F.anc }
/-- a new owner `x` -/
def ownF (st : State) (f : Nat) (F : Frame) (x : Var) (dt : Option (Nat × Nat)) (c : RCur) : State :=
  { st with fr := upd st.fr f (some { F with cur := c, ents := .nam x .own [([], .mut)] [] dt st.nx none :: F.ents }),
            tab := upd st.tab st.nx (some (ownN f F st.nx x)), nx := st.nx + 1 }

def kid (y : Nat) (ny : Node) (p : Path) (m : Mode) (hm : Nat) (nm : Var) (fs : List Nat) : Node :=
  { ch := y :: ny.ch, rt := ny.rt, bp := ny.bp ++ p, al := [([], m)], hm := hm, nm := nm, fs := fs }

inductive RGive (st : State) (f : Nat) (F : Frame) : Option (Var × Var) → State → Frame → Option (Var × Option (Nat × Nat)) → Prop
  | no : RGive st f F none st F none
  | yes {a y al lk dt id pk} : .nam y .own al lk dt id pk ∈ F.ents →
      RGive st f F (some (a, y)) (relF st f F y id F.cur) { F with ents := rrm y F.ents } (some (a, dt))

def rpents (n : Nat) (args : List Arg) : List REnt :=
  (args.zipIdx n).map fun q => .nam q.1.a .par [([], q.1.m)] [] none q.2 none
def pidsOf (n : Nat) (args : List Arg) : List Nat := (args.zipIdx n).map (·.2)
/-- the borrows of a call or a task. `hm`: the new frame. -/
def addArgs (st : State) (es : List REnt) (hm : Nat) (fs : List Nat) (args : List Arg) : Nat → Option Node := fun z =>
  if st.nx < z ∧ z ≤ st.nx + args.length then
    (args[z - (st.nx + 1)]?).bind fun A => (look es A.y).bind fun y => (st.tab y).map fun ny => kid y ny A.p A.m hm A.a fs
  else st.tab z

/-- start the frame `st.nx` with borrowed names `args`; `F'` is the parent from now on -/
def launch (st : State) (f : Nat) (es : List REnt) (F' : Frame) (args : List Arg) (fs : List Nat) (H : Frame) : State :=
  { st with fr := upd (upd st.fr f (some F')) st.nx (some H), tab := addArgs st es st.nx fs args, nx := st.nx + args.length + 1 }
/-- and give it its `own` parameter -/
def hand (st : State) (h : Nat) (H : Frame) : Option (Var × Option (Nat × Nat)) → State
  | none => st
  | some (a, dt) => ownF st h H a dt H.cur

/-- at a `loan`: the parameters keep only what the clause lists -/
def shrink (st : State) (ps : List Nat) (cl : List Lk) : Nat → Option Node := fun z =>
  (st.tab z).bind fun n => if z ∈ ps then (if ral cl n.nm = [] then none else some { n with al := ral cl n.nm }) else some n

def cancelKids (st : State) (f s : Nat) : Nat → Option Frame := fun h =>
  (st.fr h).map fun H => if H.up = .task f s then { H with cf := true } else H

inductive Step (P : Prog) (pol : Pol) : State → State → Prop
  | loc {st f F c es} : st.fr f = some F → LStep pol (Canc st F) F.cur F.ents c es →
      Step P pol st (setF st f { F with cur := c, ents := es })
  | own {st f F x k} : st.fr f = some F → F.cur = .run (.own x none k) → Step P pol st (ownF st f F x none (.run k))
  | ownB {st f F x c k} : st.fr f = some F → F.cur = .run (.own x (some c) k) →
      Step P pol st { ownF st f F x (some (st.nx, c)) (.run k) with made := st.nx :: st.made }
  | mv {st f F y x k st₁ F₁ a dt} : st.fr f = some F → F.cur = .run (.mv y x k) → RGive st f F (some (a, x)) st₁ F₁ (some (a, dt)) →
      Step P pol st (ownF st₁ f F₁ y dt (.run k))
  | bor {st f F x m y p dt k iy ny} : st.fr f = some F → F.cur = .run (.bor x m y p dt k) → look F.ents y = some iy →
      st.tab iy = some ny →
      Step P pol st { st with
        fr := upd st.fr f (some { F with cur := .run k, ents := .nam x .bor [([], m)] [(y, (p, m))] (dt.map (st.nx, ·)) st.nx none :: F.ents })
        tab := upd st.tab st.nx (some (kid iy ny p m f x (f :: F.anc))), nx := st.nx + 1
        made := if dt.isSome then st.nx :: st.made else st.made }
  /-- the new frame is the only one that runs in this task until it loans or fails -/
  | call {st f F x φ args gv k G st₁ F₁ og H} : st.fr f = some F → F.cur = .run (.call x φ args gv k) → P.sg φ = some G →
      RGive st f F gv st₁ F₁ og →
      H = { cur := .run (P.body φ), ents := rpents (st₁.nx + 1) args, cx := .fn G.cl G.rm, up := .call f, anc := f :: F.anc, tid := F.tid, cf := false,
            sh := F.sh || F.ents.any REnt.isDm, pids := pidsOf (st₁.nx + 1) args } →
      Step P pol st (hand (launch st₁ f F₁.ents { F₁ with cur := .wait st₁.nx (.bind x G.rm (clLk G.cl args) k) (argLk args) } args
        (st₁.nx :: f :: F.anc) H) st₁.nx H og)
  /-- the function is over, its names and cleanup wait; the caller gets `x` -/
  | loan {st f F y p cl m g G x lk' k lk iy ny} : st.fr f = some F → F.cur = .run (.loan y p) → F.cx = .fn cl m → F.up = .call g →
      st.fr g = some G → G.cur = .wait f (.bind x m lk' k) lk → look F.ents y = some iy → st.tab iy = some ny →
      Step P pol st { st with
        fr := upd (upd st.fr f (some { F with cur := .parked [(y, (p, m))], ents := F.ents.filterMap (rparkE cl), cx := .top, sh := true }))
                g (some { G with cur := .run k, ents := .nam x .call [([], m)] lk' none st.nx (some f) :: G.ents })
        tab := upd (shrink st F.pids cl)
                 st.nx (some (kid iy ny p m g x (g :: G.anc)))
        nx := st.nx + 1 }
  | dfr {st f F d k} : st.fr f = some F → F.cur = .run (.dfr d k) →
      Step P pol st { st with fr := upd st.fr f (some { F with cur := .run k, ents := .dfr st.nx d :: F.ents }), nx := st.nx + 1
                              reg := (st.nx, f) :: st.reg }
  | dfrR {st f F σ i d es} : st.fr f = some F → F.cur = .sg σ → F.ents = .dfr i d :: es →
      Step P pol st { st with fr := upd st.fr f (some { F with cur := .run d, ents := .dm (.sig σ) :: es }), ran := i :: st.ran }
  /-- a name ends whose value has a drop body: that runs first, once -/
  | endB {st f F x r kd al lk v c id pk} : st.fr f = some F → Ends F.cur F.ents x r → .nam x kd al lk (some (v, c)) id pk ∈ F.ents →
      Step P pol st { st with
        fr := upd st.fr f (some { F with cur := .run (P.dtor c x)
                                         ents := .dm (r.again x) :: F.ents.map (REnt.dis x) })
        dead := v :: st.dead }
  | endN {st f F x r c kd al lk id} : st.fr f = some F → Ends F.cur F.ents x r → .nam x kd al lk none id none ∈ F.ents → kd ≠ .par →
      r.out = some c → Step P pol st (relF st f F x id c)
  /-- a loan ends: what its function left behind runs now -/
  | endC {st f F x r kd al lk id h H lk'} : st.fr f = some F → Ends F.cur F.ents x r → .nam x kd al lk none id (some h) ∈ F.ents →
      st.fr h = some H → H.cur = .parked lk' →
      Step P pol st (setF (relF st f F x id (.wait h r lk)) h { H with cur := .sg .go })
  | endP {st f F σ x al lk dt id pk es} : st.fr f = some F → F.cur = .sg σ → F.ents = .nam x .par al lk dt id pk :: es →
      Step P pol st (setF st f { F with ents := es })
  | scope {st f F b k} : st.fr f = some F → F.cur = .run (.scope b k) →
      Step P pol st { st with fr := upd st.fr f (some { F with cur := .run b, ents := .scp st.nx [] [] false :: .blk k :: F.ents }), nx := st.nx + 1 }
  | spawn {st f F args gv b k st₁ F₁ og s es H} : st.fr f = some F → F.cur = .run (.spawn args gv b k) → RGive st f F gv st₁ F₁ og →
      radd (argLk args) (pidsOf (st₁.nx + 1) args) F₁.ents = some (s, es) →
      H = { cur := .run b, ents := rpents (st₁.nx + 1) args, cx := .top, up := .task f s, anc := s :: f :: F.anc, tid := st₁.nx, cf := false,
            sh := false, pids := [] } →
      Step P pol st (hand (launch st₁ f F₁.ents { F₁ with cur := .run k, ents := es } args (s :: f :: F.anc) H) st₁.nx H og)
  | detach {st f F gv b k st₁ F₁ og H} : st.fr f = some F → F.cur = .run (.detach gv b k) → RGive st f F gv st₁ F₁ og →
      H = { cur := .run b, ents := [], cx := .top, up := .root, anc := [], tid := st₁.nx, cf := false, sh := false, pids := [] } →
      Step P pol st (hand (launch st₁ f F₁.ents { F₁ with cur := .run k } [] [] H) st₁.nx H og)
  /-- an error or a cancellation leaves a `scope`: first its tasks are told to stop -/
  | cancel {st f F σ s lk ids es} : st.fr f = some F → F.cur = .sg σ → σ ≠ .go → F.ents = .scp s lk ids false :: es →
      Step P pol st { st with fr := upd (cancelKids st f s) f (some { F with ents := .scp s lk ids true :: es }) }
  /-- the `scope` ends once no task of it is left, and only then are the borrows given back.
      A normal end may turn into an error: a task nobody awaited had failed. -/
  | scpEnd {st f F σ τ s lk ids cn es} : st.fr f = some F → F.cur = .sg σ → F.ents = .scp s lk ids cn :: es →
      (∀ h H g, st.fr h = some H → H.up ≠ .task g s) → (σ ≠ .go → cn = true) → (τ = σ ∨ (σ = .go ∧ ∃ l, τ = .err l)) →
      Step P pol st { st with fr := upd st.fr f (some { F with cur := .sg τ, ents := es })
                              tab := fun z => if z ∈ ids then none else st.tab z }
  /-- a call failed, or cleanup after a loan is over: back to the frame that waits -/
  | ret {st f F σ g G r lk c} : st.fr f = some F → F.cur = .sg σ → F.ents = [] → F.up = .call g → st.fr g = some G →
      G.cur = .wait f r lk → resume pol r σ = some c →
      Step P pol st { st with fr := upd (upd st.fr f none) g (some { G with cur := c })
                              tab := fun z => if z ∈ F.pids then none else st.tab z }
  /-- a task, or main, is over -/
  | fin {st f F σ} : st.fr f = some F → F.cur = .sg σ → F.ents = [] → (∀ g, F.up ≠ .call g) →
      Step P pol st { st with fr := upd st.fr f none }

inductive Steps (P : Prog) (pol : Pol) : State → State → Prop
  | refl {a} : Steps P pol a a
  | head {a b c} : Step P pol a b → Steps P pol b c → Steps P pol a c

def init (main : Stmt) : State :=
  { fr := upd (fun _ => none) 0 (some { cur := .run main, ents := [], cx := .top, up := .root, anc := [], tid := 0, cf := false, sh := false, pids := [] })
    tab := fun _ => none, nx := 1, reg := [], ran := [], made := [], dead := [] }

def Reach (P : Prog) (pol : Pol) (main : Stmt) (st : State) : Prop := Steps P pol (init main) st

/-! ## 5. The invariant -/

/-- the two nodes have no conflicting rights -/
def NC (n z : Node) : Prop :=
  n.rt = z.rt → ∀ a ∈ n.al, ∀ b ∈ z.al, ¬ Clash (n.bp ++ a.1, a.2) (z.bp ++ b.1, b.2)
/-- everything `n` may do, `p` may do -/
def Sub (n p : Node) : Prop :=
  n.rt = p.rt ∧ ∀ a ∈ n.al, ∃ b ∈ p.al, (p.bp ++ b.1) <+: (n.bp ++ a.1) ∧ MLe a.2 b.2

theorem Sub.refl (n : Node) : Sub n n :=
  ⟨rfl, fun a h => ⟨a, h, List.prefix_rfl, by unfold MLe; cases a.2 <;> simp⟩⟩
theorem MLe.trans {a b c} (h : MLe a b) (h' : MLe b c) : MLe a c := by
  unfold MLe at *; grind
theorem Sub.trans {a b c} (h : Sub a b) (h' : Sub b c) : Sub a c := by
  refine ⟨h.1.trans h'.1, fun r hr => ?_⟩
  obtain ⟨s, hs, h1, h2⟩ := h.2 r hr
  obtain ⟨t, ht, h3, h4⟩ := h'.2 s hs
  exact ⟨t, ht, h3.trans h1, h2.trans h4⟩
theorem Clash.symm {a b} (h : Clash a b) : Clash b a := by unfold Clash at *; grind
theorem NC.symm {a b} (h : NC a b) : NC b a := fun e r hr s hs c => h e.symm s hs r hr c.symm
theorem Clash.up {a b c : Rt} (h : Clash a c) (hp : b.1 <+: a.1) (hm : MLe a.2 b.2) : Clash b c := by
  obtain ⟨h1, h2⟩ := h
  refine ⟨by unfold MLe at hm; grind, ?_⟩
  rcases h2 with h2 | h2
  · exact .inl (hp.trans h2)
  · exact List.prefix_or_prefix_of_prefix hp h2
theorem NC.sub {n p z} (hs : Sub n p) (h : NC p z) : NC n z := by
  intro e a ha b hb c
  obtain ⟨t, ht, h1, h2⟩ := hs.2 a ha
  exact h (hs.1 ▸ e) t ht b hb (c.up h1 h2)

/-- `n` was borrowed through a name of the frame `f`, and the locks `lk` say so -/
def Link (st : State) (f : Nat) (lk : List Lk) (n : Node) : Prop :=
  ∃ y ch ny pre, n.ch = y :: ch ∧ st.tab y = some ny ∧ ny.hm = f ∧ n.bp = ny.bp ++ pre ∧
    ∀ a ∈ n.al, (ny.nm, (pre ++ a.1, a.2)) ∈ lk

def REnt.lks : REnt → List Lk
  | .nam _ _ _ lk _ _ _ => lk
  | .scp _ lk _ _ => lk
  | _ => []
/-- ids that must stay in order -/
def REnt.eid : REnt → Option Nat
  | .nam _ _ _ _ _ _ pk => pk
  | .dfr i _ => some i
  | .scp s _ _ _ => some s
  | _ => none
def RCur.isParked : RCur → Bool | .parked _ => true | _ => false
def RCur.act : RCur → Bool | .run _ => true | .sg _ => true | _ => false

/-- what must hold for a name in the frame `f` -/
def NamOk (st : State) (f : Nat) (F : Frame) (x : Var) (kd : Kind) (al : List Rt) (lk : List Lk) (id : Nat) (pk : Option Nat) : Prop :=
  ∃ n, st.tab id = some n ∧ n.hm = f ∧ n.nm = x ∧ n.al = al ∧
  match kd with
  | .own => n.ch = [] ∧ lk = [] ∧ pk = none ∧ n.fs = f :: F.anc
  | .bor => pk = none ∧ Link st f lk n ∧ n.fs = f :: F.anc
  | .call => n.fs = f :: F.anc ∧ ∃ h H lk', pk = some h ∧ st.fr h = some H ∧ H.up = .call f ∧ H.cur = .parked lk' ∧ Link st h lk' n
  | .par => lk = [] ∧ pk = none ∧ ((∃ g, F.up = .call g) → id ∈ F.pids) ∧
      ∀ g s, F.up = .task g s → n.fs = F.anc ∧ ∃ G lk' ids cn, st.fr g = some G ∧ .scp s lk' ids cn ∈ G.ents ∧ id ∈ ids

def UpOk (st : State) (f : Nat) (F : Frame) : Prop :=
  match F.up with
  | .root => F.anc = [] ∧ F.pids = [] ∧ F.cur.isParked = false
  | .call g => ∃ G, st.fr g = some G ∧ F.anc = g :: G.anc ∧ g < f ∧
      (∀ P ∈ F.pids, f < P ∧ P < st.nx ∧ ∀ n, st.tab P = some n → n.hm = f ∧ n.fs = f :: F.anc) ∧
      ((F.cur.isParked = false ∧ ∃ r lk, G.cur = .wait f r lk ∧ ∀ P ∈ F.pids, ∀ n, st.tab P = some n → Link st g lk n) ∨
       (F.cur.isParked = true ∧ ∃ x al lk dt id, .nam x .call al lk dt id (some f) ∈ G.ents ∧ ∀ P ∈ F.pids, ∀ n, st.tab P = some n → Link st g lk n))
  | .task g s => ∃ G lk ids cn, st.fr g = some G ∧ .scp s lk ids cn ∈ G.ents ∧ F.anc = s :: g :: G.anc ∧ g < f ∧ F.pids = [] ∧ F.cur.isParked = false

def Held (F : Frame) (z : Nat) : Prop :=
  z ∈ F.pids ∨ (∃ x kd al lk dt pk, .nam x kd al lk dt z pk ∈ F.ents ∧ kd ≠ .par) ∨ (∃ s lk ids cn, .scp s lk ids cn ∈ F.ents ∧ z ∈ ids)

def NmDist (a b : REnt) : Prop := ∀ x, a.isNam x = true → b.isNam x = false
def IdGt (a b : REnt) : Prop := ∀ i, a.eid = some i → ∀ j, b.eid = some j → j < i

/-- the shape of the machine: who holds what, who waits for whom -/
structure SInv (st : State) : Prop where
  frN  : ∀ f F, st.fr f = some F → f < st.nx
  tabN : ∀ z n, st.tab z = some n → z < st.nx
  par  : ∀ z n, st.tab z = some n → (n.ch = [] ∧ n.rt = z) ∨
           ∃ y ny, n.ch = y :: ny.ch ∧ y < z ∧ st.tab y = some ny ∧ Sub n ny
  sep  : ∀ a n b z, st.tab a = some n → st.tab b = some z → a ≠ b → b ∉ n.ch → a ∉ z.ch → NC n z
  nmd  : ∀ f F, st.fr f = some F → ∀ x kd al lk dt id pk, .nam x kd al lk dt id pk ∈ F.ents → NamOk st f F x kd al lk id pk
  up   : ∀ f F, st.fr f = some F → UpOk st f F
  wait : ∀ f F, st.fr f = some F → ∀ h r lk, F.cur = .wait h r lk →
           ∃ H, st.fr h = some H ∧ H.up = .call f ∧ H.cur.isParked = false ∧ ∀ e ∈ F.ents, e.eid ≠ some h
  scp  : ∀ f F, st.fr f = some F → ∀ s lk ids cn, .scp s lk ids cn ∈ F.ents → st.fr s = none ∧
           ∀ P ∈ ids, ∃ n, st.tab P = some n ∧ Link st f lk n ∧ n.fs = s :: f :: F.anc ∧ ∀ H, st.fr n.hm = some H → H.up = .task f s
  hmN  : ∀ z n, st.tab z = some n → n.hm < st.nx
  alne : ∀ z n, st.tab z = some n → n.al ≠ []
  hold : ∀ z n, st.tab z = some n → ∃ f F, st.fr f = some F ∧ Held F z
  nms  : ∀ f F, st.fr f = some F → F.ents.Pairwise NmDist
  ord  : ∀ f F, st.fr f = some F → F.ents.Pairwise IdGt
  eidN : ∀ f F, st.fr f = some F → ∀ e ∈ F.ents, ∀ i, e.eid = some i → i < st.nx

/-! ### Consequences: what a table entry says about real places -/

theorem SInv.chain {st} (h : SInv st) : ∀ z n, st.tab z = some n → ∀ y ∈ n.ch,
    y < z ∧ ∃ ny, st.tab y = some ny ∧ Sub n ny ∧ (∀ w ∈ ny.ch, w ∈ n.ch) ∧
      ∃ c nc, (c = z ∨ c ∈ n.ch) ∧ st.tab c = some nc ∧ nc.ch = y :: ny.ch ∧ Sub n nc := by
  intro z
  induction z using Nat.strongRecOn with
  | ind z ih =>
    intro n hn y hy
    rcases h.par z n hn with h1 | ⟨p, np, h1, h2, h3, h4⟩
    · grind
    · rw [h1] at hy
      rcases List.mem_cons.1 hy with e | hy
      · subst e
        exact ⟨h2, np, h3, h4, by grind, z, n, .inl rfl, hn, h1, Sub.refl n⟩
      · obtain ⟨a, ny, b, c, d, c', nc, e1, e2, e3, e4⟩ := ih p h2 np h3 y hy
        refine ⟨by omega, ny, b, h4.trans c, by grind, c', nc, ?_, e2, e3, h4.trans e4⟩
        rw [h1]; grind

theorem mem_dis {S : List REnt} {a b : REnt} (h : S.Pairwise NmDist) (ha : a ∈ S) (hb : b ∈ S) (x : Var)
    (hx : a.isNam x = true) (hy : b.isNam x = true) : a = b := by
  induction S with
  | nil => simp at ha
  | cons e S ih =>
    rw [List.pairwise_cons] at h
    simp only [List.mem_cons] at ha hb
    unfold NmDist at h
    grind

/-- in a frame that runs, everything borrowed through one of its names is in its table -/
theorem SInv.child {st} (h : SInv st) {g G} (hG : st.fr g = some G) (ha : G.cur.act = true) {y ny c n}
    (hy : st.tab y = some ny) (hm : ny.hm = g) (hc : st.tab c = some n) (hch : n.ch = y :: ny.ch) :
    ∃ e ∈ G.ents, ∃ pre, n.bp = ny.bp ++ pre ∧ ∀ a ∈ n.al, (ny.nm, (pre ++ a.1, a.2)) ∈ e.lks := by
  have key : ∀ f lk, Link st f lk n → f = g ∧ ∃ pre, n.bp = ny.bp ++ pre ∧ ∀ a ∈ n.al, (ny.nm, (pre ++ a.1, a.2)) ∈ lk := by
    rintro f lk ⟨y', ch, ny', pre, h1, h2, h3, h4, h5⟩
    grind
  obtain ⟨f, F, hF, hh⟩ := h.hold c n hc
  rcases hh with hh | ⟨x, kd, al, lk, dt, pk, he, hk⟩ | ⟨s, lk, ids, cn, he, hi⟩
  · have hu := h.up f F hF
    unfold UpOk at hu
    split at hu
    · grind
    · obtain ⟨G', h1, -, -, -, h2 | ⟨-, x, al, lk, dt, id, h2, h3⟩⟩ := hu
      · obtain ⟨-, r, lk, h2, h3⟩ := h2
        have := key _ _ (h3 c hh n hc)
        obtain ⟨rfl, -⟩ := this
        rw [hG] at h1; cases h1
        rw [h2] at ha; simp [RCur.act] at ha
      · obtain ⟨rfl, pre, h4, h5⟩ := key _ _ (h3 c hh n hc)
        rw [hG] at h1; cases h1
        exact ⟨_, h2, pre, h4, h5⟩
    · grind
  · obtain ⟨n', h1, h2, h3, h4, h5⟩ := h.nmd f F hF _ _ _ _ _ _ _ he
    rw [hc] at h1; cases h1
    cases kd
    · simp [hch] at h5
    · obtain ⟨rfl, pre, h6, h7⟩ := key _ _ h5.2.1
      rw [hG] at hF; cases hF
      exact ⟨_, he, pre, h6, h7⟩
    · obtain ⟨-, k, K, lk', -, h6, h7, h8, h9⟩ := h5
      obtain ⟨rfl, -⟩ := key _ _ h9
      rw [hG] at h6; cases h6
      rw [h8] at ha; simp [RCur.act] at ha
    · exact absurd rfl hk
  · obtain ⟨-, h1⟩ := h.scp f F hF s lk ids cn he
    obtain ⟨n', h1, h2, -⟩ := h1 c hi
    rw [hc] at h1; cases h1
    obtain ⟨rfl, pre, h6, h7⟩ := key _ _ h2
    rw [hG] at hF; cases hF
    exact ⟨_, he, pre, h6, h7⟩

/-- run-time reading of `NoLock`: nothing alive was borrowed through this name -/
theorem SInv.childless {st} (h : SInv st) {g G} (hG : st.fr g = some G) (ha : G.cur.act = true) {y ny}
    (hy : st.tab y = some ny) (hm : ny.hm = g) (hl : ∀ e ∈ G.ents, ∀ l ∈ e.lks, l.1 ≠ ny.nm) :
    ∀ z n, st.tab z = some n → y ∉ n.ch := by
  intro z n hz hy'
  obtain ⟨-, ny', h1, -, -, c, nc, -, h2, h3, -⟩ := h.chain z n hz y hy'
  rw [hy] at h1; cases h1
  obtain ⟨e, he, pre, -, h4⟩ := h.child hG ha hy hm h2 h3
  obtain ⟨a, l, h5⟩ := List.exists_cons_of_ne_nil (h.alne c nc h2)
  exact hl e he _ (h4 a (by simp [h5])) rfl

/-- run-time reading of `Ok`: whatever is borrowed below `y.p` now gets in the way of nobody -/
theorem SInv.newright {st} (h : SInv st) {g G} (hG : st.fr g = some G) (ha : G.cur.act = true) {y ny p m}
    (hy : st.tab y = some ny) (hm : ny.hm = g) (hc : Cov ny.al (p, m))
    (hl : ∀ e ∈ G.ents, ∀ l ∈ e.lks, l.1 = ny.nm → ¬ Clash (p, m) l.2) {hm' nm' fs'} :
    Sub (kid y ny p m hm' nm' fs') ny ∧
    ∀ z n, st.tab z = some n → z ≠ y → z ∉ ny.ch → NC (kid y ny p m hm' nm' fs') n := by
  have hs : Sub (kid y ny p m hm' nm' fs') ny := by
    refine ⟨rfl, ?_⟩
    simp only [kid, List.mem_singleton, forall_eq, List.append_nil]
    obtain ⟨a, h1, h2, h3⟩ := hc
    exact ⟨a, h1, (List.prefix_append_right_inj _).2 h2, h3⟩
  refine ⟨hs, fun z n hz hne hnc => ?_⟩
  by_cases hyz : y ∈ n.ch
  · obtain ⟨-, ny', h1, -, -, c, nc, -, h2, h3, h4⟩ := h.chain z n hz y hyz
    rw [hy] at h1; cases h1
    obtain ⟨e, he, pre, h5, h6⟩ := h.child hG ha hy hm h2 h3
    refine NC.symm (NC.sub h4 ?_)
    intro _ a ha b hb hcl
    simp only [kid, List.mem_singleton] at hb
    subst hb
    refine hl e he _ (h6 a ha) rfl ?_
    unfold Clash at *
    simp only [kid, h5, List.append_assoc, List.append_nil, List.prefix_append_right_inj] at hcl
    grind
  · exact NC.sub hs (h.sep y ny z n hy hz (by grind) hnc hyz)

/-! ### Each kind of step keeps the shape -/

@[simp] theorem upd_same {α} (f : Nat → Option α) (i v) : upd f i v i = v := by simp [upd]
theorem upd_ne {α} (f : Nat → Option α) (i v) {j} (h : j ≠ i) : upd f i v j = f j := by simp [upd, h]

/-- the table changed only in marks, `defer`s, spent drop bodies and parameters that ended -/
structure Same (es es' : List REnt) : Prop where
  a : ∀ x kd al lk dt id pk, .nam x kd al lk dt id pk ∈ es' → ∃ dt', .nam x kd al lk dt' id pk ∈ es
  b : ∀ x kd al lk dt id pk, .nam x kd al lk dt id pk ∈ es → kd ≠ .par → ∃ dt', .nam x kd al lk dt' id pk ∈ es'
  c : ∀ s lk ids cn, .scp s lk ids cn ∈ es' → ∃ cn', .scp s lk ids cn' ∈ es
  d : ∀ s lk ids cn, .scp s lk ids cn ∈ es → ∃ cn', .scp s lk ids cn' ∈ es'

theorem eid_nam {x kd al lk dt id pk} : (REnt.nam x kd al lk dt id pk).eid = pk := rfl

/-- moving `Link` and `NamOk` between states -/
theorem Link.mono {st st' : State} {f lk n} (h : Link st f lk n)
    (ht : ∀ y ny, y ∈ n.ch → st.tab y = some ny → st'.tab y = some ny) : Link st' f lk n := by
  obtain ⟨y, ch, ny, pre, h1, h2, h3⟩ := h
  exact ⟨y, ch, ny, pre, h1, ht y ny (by simp [h1]) h2, h3⟩

structure Sim (F F' : Frame) : Prop where
  up : F'.up = F.up
  anc : F'.anc = F.anc
  pids : F'.pids = F.pids
  ents : Same F.ents F'.ents
  cur : (F.cur.act = true ∧ F'.cur.act = true) ∨ (F'.cur = F.cur ∧ F'.ents = F.ents)

theorem Same.refl (es) : Same es es := ⟨by grind, by grind, by grind, by grind⟩
theorem Sim.refl (F) : Sim F F := ⟨rfl, rfl, rfl, .refl _, .inr ⟨rfl, rfl⟩⟩

theorem act_parked {c : RCur} (h : c.act = true) : c.isParked = false := by cases c <;> simp_all [RCur.act, RCur.isParked]
theorem Sim.parked {F F'} (h : Sim F F') : F'.cur.isParked = F.cur.isParked := by
  rcases h.cur with ⟨h1, h2⟩ | h1
  · rw [act_parked h1, act_parked h2]
  · rw [h1.1]
theorem Sim.fix {F F'} (h : Sim F F') (ha : F.cur.act = false) : F'.cur = F.cur ∧ F'.ents = F.ents := by
  rcases h.cur with ⟨h1, h2⟩ | h1
  · simp_all
  · exact h1

theorem SInv.sim {st st'} (h : SInv st) (ht : st'.tab = st.tab) (hn : st.nx ≤ st'.nx)
    (hL : ∀ g G, st.fr g = some G → ∃ G', st'.fr g = some G' ∧ Sim G G')
    (hR : ∀ g G', st'.fr g = some G' → ∃ G, st.fr g = some G ∧ Sim G G')
    (h1 : ∀ g G, st'.fr g = some G → G.ents.Pairwise NmDist) (h2 : ∀ g G, st'.fr g = some G → G.ents.Pairwise IdGt)
    (h3 : ∀ g G, st'.fr g = some G → ∀ e ∈ G.ents, ∀ i, e.eid = some i → i < st'.nx)
    (h4 : ∀ g G, st'.fr g = some G → ∀ s lk ids cn, .scp s lk ids cn ∈ G.ents → st'.fr s = none) : SInv st' := by
  have hl : ∀ {g : Nat} {lk} {n : Node}, Link st g lk n → Link st' g lk n := fun hl => hl.mono (fun _ _ _ h => ht ▸ h)
  constructor
  · intro f F hF; obtain ⟨G, hG, -⟩ := hR f F hF; exact Nat.lt_of_lt_of_le (h.frN f G hG) hn
  · intro z n hz; rw [ht] at hz; exact Nat.lt_of_lt_of_le (h.tabN z n hz) hn
  · rw [ht]; exact h.par
  · rw [ht]; exact h.sep
  · intro f F' hF' x kd al lk dt id pk he
    obtain ⟨F, hF, s⟩ := hR f F' hF'
    obtain ⟨dt', he'⟩ := s.ents.a _ _ _ _ _ _ _ he
    obtain ⟨n, a, b, c, d, e⟩ := h.nmd f F hF _ _ _ _ _ _ _ he'
    refine ⟨n, by rw [ht]; exact a, b, c, d, ?_⟩
    cases kd
    · simpa [s.anc] using e
    · exact ⟨e.1, hl e.2.1, by simpa [s.anc] using e.2.2⟩
    · obtain ⟨e0, k, K, lk', e1, e2, e3, e4, e5⟩ := e
      obtain ⟨K', hK', sK⟩ := hL k K e2
      exact ⟨by simpa [s.anc] using e0, k, K', lk', e1, hK', by rw [sK.up, e3], by rw [(sK.fix (by simp [e4, RCur.act])).1, e4], hl e5⟩
    · obtain ⟨e1, e2, e3, e4⟩ := e
      refine ⟨e1, e2, by simpa [s.up, s.pids] using e3, fun g sc hu => ?_⟩
      obtain ⟨e5, G, lk', ids, cn, e6, e7, e8⟩ := e4 g sc (by rw [← s.up]; exact hu)
      obtain ⟨G', hG', sG⟩ := hL g G e6
      obtain ⟨cn', e9⟩ := sG.ents.d _ _ _ _ e7
      exact ⟨by simpa [s.anc] using e5, G', lk', ids, cn', hG', e9, e8⟩
  · intro f F' hF'
    obtain ⟨F, hF, s⟩ := hR f F' hF'
    have hu := h.up f F hF
    unfold UpOk at hu ⊢
    rw [s.up, s.anc, s.pids, s.parked]
    split at hu
    · exact hu
    · obtain ⟨G, e1, e2, e3, e4, e5⟩ := hu
      obtain ⟨G', hG', sG⟩ := hL _ G e1
      refine ⟨G', hG', by rw [sG.anc]; exact e2, e3, ?_, ?_⟩
      · intro P hP; obtain ⟨a, b, c⟩ := e4 P hP; exact ⟨a, by omega, by rw [ht]; exact c⟩
      · rw [ht]
        rcases e5 with ⟨a, r, lk, b, c⟩ | ⟨a, x, al, lk, dt, id, b, c⟩
        · exact .inl ⟨a, r, lk, by rw [(sG.fix (by simp [b, RCur.act])).1, b], fun P hP n hn => hl (c P hP n hn)⟩
        · obtain ⟨dt', b'⟩ := sG.ents.b _ _ _ _ _ _ _ b (by simp)
          exact .inr ⟨a, x, al, lk, dt', id, b', fun P hP n hn => hl (c P hP n hn)⟩
    · obtain ⟨G, lk, ids, cn, e1, e2, e3, e4⟩ := hu
      obtain ⟨G', hG', sG⟩ := hL _ G e1
      obtain ⟨cn', e9⟩ := sG.ents.d _ _ _ _ e2
      exact ⟨G', lk, ids, cn', hG', e9, by rw [sG.anc]; exact e3, e4⟩
  · intro f F' hF' k r lk hw
    obtain ⟨F, hF, s⟩ := hR f F' hF'
    have hna : F.cur.act = false := by
      rcases s.cur with ⟨a, b⟩ | a
      · rw [hw] at b; simp [RCur.act] at b
      · rw [← a.1, hw]; rfl
    obtain ⟨a, b⟩ := s.fix hna
    obtain ⟨H, e1, e2, e3, e4⟩ := h.wait f F hF k r lk (by rw [← a, hw])
    obtain ⟨H', hH', sH⟩ := hL k H e1
    exact ⟨H', hH', by rw [sH.up, e2], by rw [sH.parked, e3], by rw [b]; exact e4⟩
  · intro f F' hF' s lk ids cn he
    refine ⟨h4 f F' hF' _ _ _ _ he, fun P hP => ?_⟩
    obtain ⟨F, hF, sF⟩ := hR f F' hF'
    obtain ⟨cn', he'⟩ := sF.ents.c _ _ _ _ he
    obtain ⟨n, a, b, c, d⟩ := (h.scp f F hF _ _ _ _ he').2 P hP
    refine ⟨n, by rw [ht]; exact a, hl b, by rw [sF.anc]; exact c, fun H' hH' => ?_⟩
    obtain ⟨H, hH, sH⟩ := hR _ H' hH'
    rw [sH.up]; exact d H hH
  · rw [ht]; exact fun z n hz => Nat.lt_of_lt_of_le (h.hmN z n hz) hn
  · rw [ht]; exact h.alne
  · rw [ht]; intro z n hz
    obtain ⟨f, F, hF, hh⟩ := h.hold z n hz
    obtain ⟨F', hF', s⟩ := hL f F hF
    refine ⟨f, F', hF', ?_⟩
    rcases hh with a | ⟨x, kd, al, lk, dt, pk, a, b⟩ | ⟨sc, lk, ids, cn, a, b⟩
    · exact .inl (by rw [s.pids]; exact a)
    · obtain ⟨dt', a'⟩ := s.ents.b _ _ _ _ _ _ _ a b
      exact .inr (.inl ⟨x, kd, al, lk, dt', pk, a', b⟩)
    · obtain ⟨cn', a'⟩ := s.ents.d _ _ _ _ a
      exact .inr (.inr ⟨sc, lk, ids, cn', a', b⟩)
  · exact h1
  · exact h2
  · exact h3

theorem SInv.edit {st} (h : SInv st) {f F c es nx' reg ran made dead} (hF : st.fr f = some F) (ha : F.cur.act = true) (hc : c.act = true)
    (hs : Same F.ents es) (h1 : es.Pairwise NmDist) (h2 : es.Pairwise IdGt) (hn : st.nx ≤ nx')
    (h3 : ∀ e ∈ es, ∀ i, e.eid = some i → i < nx') :
    SInv { fr := upd st.fr f (some { F with cur := c, ents := es }), tab := st.tab, nx := nx', reg := reg, ran := ran, made := made, dead := dead } := by
  have cases' : ∀ {P : Nat → Frame → Prop}, P f { F with cur := c, ents := es } → (∀ g G, g ≠ f → st.fr g = some G → P g G) →
      ∀ g G, upd st.fr f (some { F with cur := c, ents := es }) g = some G → P g G := by
    intro P a b g G hG
    by_cases e : g = f
    · subst e; rw [upd_same] at hG; cases hG; exact a
    · rw [upd_ne _ _ _ e] at hG; exact b g G e hG
  have sF : Sim F { F with cur := c, ents := es } := ⟨rfl, rfl, rfl, hs, .inl ⟨ha, hc⟩⟩
  have none' : ∀ s, st.fr s = none → upd st.fr f (some { F with cur := c, ents := es }) s = none := by
    intro s hs; rw [upd_ne]; exact hs; rintro rfl; rw [hF] at hs; cases hs
  refine h.sim rfl hn ?_ (cases' ⟨F, hF, sF⟩ fun g G _ hG => ⟨G, hG, .refl G⟩) (cases' h1 fun g G _ hG => h.nms g G hG)
    (cases' h2 fun g G _ hG => h.ord g G hG) (cases' h3 fun g G _ hG e he i hi => Nat.lt_of_lt_of_le (h.eidN g G hG e he i hi) hn) (cases' ?_ ?_)
  · intro g G hG
    by_cases e : g = f
    · subst e; rw [hF] at hG; cases hG; exact ⟨_, upd_same _ _ _, sF⟩
    · exact ⟨G, by rw [← hG]; exact upd_ne _ _ _ e, .refl G⟩
  · intro s lk ids cn he
    obtain ⟨cn', he'⟩ := hs.c _ _ _ _ he
    exact none' s (h.scp f F hF _ _ _ _ he').1
  · intro g G _ hG s lk ids cn he
    exact none' s (h.scp g G hG _ _ _ _ he).1

theorem SInv.cancelKids {st} (h : SInv st) (f s : Nat) : SInv { st with fr := Cleanup.cancelKids st f s } := by
  have hs : ∀ G : Frame, Sim G (if G.up = .task f s then { G with cf := true } else G) := by
    intro G; split
    · exact ⟨rfl, rfl, rfl, .refl _, .inr ⟨rfl, rfl⟩⟩
    · exact .refl G
  have hR : ∀ g G', Cleanup.cancelKids st f s g = some G' → ∃ G, st.fr g = some G ∧ G' = (if G.up = .task f s then { G with cf := true } else G) := by
    intro g G' hG
    simp only [Cleanup.cancelKids, Option.map_eq_some_iff] at hG
    obtain ⟨G, a, b⟩ := hG
    exact ⟨G, a, b.symm⟩
  have he : ∀ g G', Cleanup.cancelKids st f s g = some G' → ∃ G, st.fr g = some G ∧ G'.ents = G.ents := by
    intro g G' hG; obtain ⟨G, a, b⟩ := hR g G' hG; refine ⟨G, a, ?_⟩; rw [b]; split <;> rfl
  refine h.sim rfl (Nat.le_refl _) (fun g G hG => ⟨_, by simp [Cleanup.cancelKids, hG], hs G⟩) ?_ ?_ ?_ ?_ ?_
  · intro g G' hG; obtain ⟨G, a, b⟩ := hR g G' hG; exact ⟨G, a, b ▸ hs G⟩
  · intro g G' hG; obtain ⟨G, a, b⟩ := he g G' hG; rw [b]; exact h.nms g G a
  · intro g G' hG; obtain ⟨G, a, b⟩ := he g G' hG; rw [b]; exact h.ord g G a
  · intro g G' hG; obtain ⟨G, a, b⟩ := he g G' hG; rw [b]; exact h.eidN g G a
  · intro g G' hG; obtain ⟨G, a, b⟩ := he g G' hG; rw [b]
    intro s' lk ids cn hm; simp [Cleanup.cancelKids, (h.scp g G a _ _ _ _ hm).1]

theorem fr_cases {fr : Nat → Option Frame} {f : Nat} {F' : Frame} {P : Nat → Frame → Prop} (a : P f F') (b : ∀ g G, g ≠ f → fr g = some G → P g G) :
    ∀ g G, upd fr f (some F') g = some G → P g G := by
  intro g G hG
  by_cases e : g = f
  · subst e; rw [upd_same] at hG; cases hG; exact a
  · rw [upd_ne _ _ _ e] at hG; exact b g G e hG
theorem tab_cases {tab : Nat → Option Node} {i : Nat} {n' : Node} {P : Nat → Node → Prop} (a : P i n') (b : ∀ z n, z ≠ i → tab z = some n → P z n) :
    ∀ z n, upd tab i (some n') z = some n → P z n := by
  intro z n hz
  by_cases e : z = i
  · subst e; rw [upd_same] at hz; cases hz; exact a
  · rw [upd_ne _ _ _ e] at hz; exact b z n e hz

/-- `st'` still has the things `n` was borrowed through -/
def ChK (st st' : State) (n : Node) : Prop :=
  ∀ y ∈ n.ch, ∀ ny, st.tab y = some ny → ∃ ny', st'.tab y = some ny' ∧ ny'.hm = ny.hm ∧ ny'.nm = ny.nm ∧ ny'.bp = ny.bp

theorem Link.keep {st st' : State} {f lk n} (h : Link st f lk n) (hk : ChK st st' n) : Link st' f lk n := by
  obtain ⟨y, ch, ny, pre, h1, h2, h3, h4, h5⟩ := h
  obtain ⟨ny', a, b, c, d⟩ := hk y (by simp [h1]) ny h2
  exact ⟨y, ch, ny', pre, h1, a, by rw [b, h3], by rw [d, h4], by rw [c]; exact h5⟩

structure SameF (G G' : Frame) : Prop where
  up : G'.up = G.up
  anc : G'.anc = G.anc
  pids : G'.pids = G.pids
theorem SameF.refl (G) : SameF G G := ⟨rfl, rfl, rfl⟩

theorem NamOk.keep {st st' : State} {g G G' x kd al lk id pk} (h : NamOk st g G x kd al lk id pk) (u : SameF G G')
    (hid : ∀ n, st.tab id = some n → st'.tab id = some n ∧ ChK st st' n)
    (hc : ∀ k K lk, pk = some k → st.fr k = some K → K.cur = .parked lk → ∃ K', st'.fr k = some K' ∧ K'.up = K.up ∧ K'.cur = K.cur)
    (ht : ∀ k s K lk ids cn, G.up = .task k s → st.fr k = some K → .scp s lk ids cn ∈ K.ents → id ∈ ids →
      ∃ K' lk' ids' cn', st'.fr k = some K' ∧ .scp s lk' ids' cn' ∈ K'.ents ∧ id ∈ ids') : NamOk st' g G' x kd al lk id pk := by
  obtain ⟨n', a1, a2, a3, a4, e⟩ := h
  obtain ⟨b1, b2⟩ := hid n' a1
  refine ⟨n', b1, a2, a3, a4, ?_⟩
  cases kd
  · simpa [u.anc] using e
  · exact ⟨e.1, e.2.1.keep b2, by simpa [u.anc] using e.2.2⟩
  · obtain ⟨e0, k, K, lk', e1, e2, e3, e4, e5⟩ := e
    obtain ⟨K', hK', v1, v2⟩ := hc k K lk' e1 e2 e4
    exact ⟨by simpa [u.anc] using e0, k, K', lk', e1, hK', by rw [v1, e3], by rw [v2, e4], e5.keep b2⟩
  · obtain ⟨e1, e2, e3, e4⟩ := e
    refine ⟨e1, e2, by simpa [u.up, u.pids] using e3, fun g sc hu => ?_⟩
    obtain ⟨e5, K, lk', ids, cn, e6, e7, e8⟩ := e4 g sc (by rw [← u.up]; exact hu)
    obtain ⟨K', lk', ids', cn', q1, q2, q3⟩ := ht g sc K lk' ids cn (by rw [← u.up]; exact hu) e6 e7 e8
    exact ⟨by simpa [u.anc] using e5, K', lk', ids', cn', q1, q2, q3⟩

theorem UpOk.keep {st st' : State} {g G G'} (h : UpOk st g G) (u : SameF G G') (hq : G'.cur.isParked = G.cur.isParked) (hnx : st.nx ≤ st'.nx)
    (hP : ∀ P ∈ G.pids, ∀ n, st'.tab P = some n → st.tab P = some n ∧ ChK st st' n)
    (hc : ∀ k K, G.up = .call k → st.fr k = some K → ∃ K', st'.fr k = some K' ∧ K'.anc = K.anc ∧ (∀ r lk, K.cur = .wait g r lk → K'.cur = .wait g r lk) ∧
      ∀ x al lk dt id, .nam x .call al lk dt id (some g) ∈ K.ents → ∃ dt', .nam x .call al lk dt' id (some g) ∈ K'.ents)
    (ht : ∀ k s K lk ids cn, G.up = .task k s → st.fr k = some K → .scp s lk ids cn ∈ K.ents →
      ∃ K' lk' ids' cn', st'.fr k = some K' ∧ K'.anc = K.anc ∧ .scp s lk' ids' cn' ∈ K'.ents) : UpOk st' g G' := by
  unfold UpOk at *
  rw [u.up, u.anc, u.pids, hq]
  split at h
  · exact h
  · rename_i k hk
    obtain ⟨K, e1, e2, e3, e4, e5⟩ := h
    obtain ⟨K', hK', v1, v2, v3⟩ := hc k K hk e1
    refine ⟨K', hK', by rw [v1]; exact e2, e3, ?_, ?_⟩
    · intro P hp; obtain ⟨a, b, c⟩ := e4 P hp; exact ⟨a, by omega, fun m hm => c m (hP P hp m hm).1⟩
    · rcases e5 with ⟨a, r, lk, b, c⟩ | ⟨a, x, al, lk, dt, id, b, c⟩
      · exact .inl ⟨a, r, lk, v2 _ _ b, fun P hp n hn => (c P hp n (hP P hp n hn).1).keep (hP P hp n hn).2⟩
      · obtain ⟨dt', b'⟩ := v3 _ _ _ _ _ b
        exact .inr ⟨a, x, al, lk, dt', id, b', fun P hp n hn => (c P hp n (hP P hp n hn).1).keep (hP P hp n hn).2⟩
  · rename_i k s hk
    obtain ⟨K, lk, ids, cn, e1, e2, e3, e4⟩ := h
    obtain ⟨K', lk', ids', cn', q1, q2, q3⟩ := ht k s K lk ids cn hk e1 e2
    exact ⟨K', lk', ids', cn', q1, q3, by rw [q2]; exact e3, e4⟩

def ScpOk (st : State) (f : Nat) (F : Frame) (s : Nat) (lk : List Lk) (ids : List Nat) : Prop :=
  st.fr s = none ∧ ∀ P ∈ ids, ∃ n, st.tab P = some n ∧ Link st f lk n ∧ n.fs = s :: f :: F.anc ∧ ∀ H, st.fr n.hm = some H → H.up = .task f s
theorem ScpOk.keep {st st' : State} {g G G' s lk ids} (h : ScpOk st g G s lk ids) (u : SameF G G') (hs : st'.fr s = none)
    (hP : ∀ P ∈ ids, ∀ n, st.tab P = some n → st'.tab P = some n ∧ ChK st st' n)
    (hf : ∀ P ∈ ids, ∀ n, st.tab P = some n → ∀ H', st'.fr n.hm = some H' → ∃ H, st.fr n.hm = some H ∧ H'.up = H.up) : ScpOk st' g G' s lk ids := by
  refine ⟨hs, fun P hp => ?_⟩
  obtain ⟨m, b1, b2, b3, b4⟩ := h.2 P hp
  obtain ⟨c1, c2⟩ := hP P hp m b1
  refine ⟨m, c1, b2.keep c2, by rw [u.anc]; exact b3, fun H' hH' => ?_⟩
  obtain ⟨H, d1, d2⟩ := hf P hp m b1 H' hH'
  rw [d2]; exact b4 H d1

/-- old frames, possibly with a longer table -/
structure Grow (G G' : Frame) : Prop where
  s : SameF G G'
  pk : G'.cur.isParked = G.cur.isParked
  cur : G.cur.act = false → G'.cur = G.cur
  nam : ∀ x kd al lk dt id pk, .nam x kd al lk dt id pk ∈ G.ents → .nam x kd al lk dt id pk ∈ G'.ents
  scp : ∀ s lk ids cn, .scp s lk ids cn ∈ G.ents → ∃ lk' ids' cn', .scp s lk' ids' cn' ∈ G'.ents ∧ ∀ i ∈ ids, i ∈ ids'
theorem Grow.of {G G' : Frame} (s : SameF G G') (pk : G'.cur.isParked = G.cur.isParked) (cur : G.cur.act = false → G'.cur = G.cur)
    (h : ∀ e ∈ G.ents, e ∈ G'.ents) : Grow G G' :=
  ⟨s, pk, cur, fun _ _ _ _ _ _ _ he => h _ he, fun _ lk ids cn he => ⟨lk, ids, cn, h _ he, fun _ h => h⟩⟩
theorem Grow.refl (G) : Grow G G := .of (.refl G) rfl (fun _ => rfl) (fun _ h => h)
theorem Grow.held {G G' : Frame} {z} (v : Grow G G') (h : Held G z) : Held G' z := by
  rcases h with a | ⟨x, kd, al, lk, dt, pk, a, b⟩ | ⟨s, lk, ids, cn, a, b⟩
  · exact .inl (by rw [v.s.pids]; exact a)
  · exact .inr (.inl ⟨x, kd, al, lk, dt, pk, v.nam _ _ _ _ _ _ _ a, b⟩)
  · obtain ⟨lk', ids', cn', p, q⟩ := v.scp _ _ _ _ a
    exact .inr (.inr ⟨s, lk', ids', cn', p, q z b⟩)

/-- everything an old frame needs survives when the machine only grows -/
theorem SInv.old {st st'} (h : SInv st) (hnx : st.nx ≤ st'.nx) (ht : ∀ z, z < st.nx → st'.tab z = st.tab z)
    (hR : ∀ g G, st.fr g = some G → ∃ G', st'.fr g = some G' ∧ Grow G G')
    (hb : ∀ g G', st'.fr g = some G' → g < st.nx → ∃ G, st.fr g = some G ∧ G'.up = G.up) {g G G'} (hG : st.fr g = some G) (gr : Grow G G') :
    (∀ x kd al lk dt id pk, .nam x kd al lk dt id pk ∈ G.ents → NamOk st' g G' x kd al lk id pk) ∧ UpOk st' g G' ∧
    ∀ s lk ids cn, .scp s lk ids cn ∈ G.ents → ScpOk st' g G' s lk ids := by
  have ck : ∀ z n, st.tab z = some n → st'.tab z = some n ∧ ChK st st' n := by
    intro z n hz
    refine ⟨by rw [ht z (h.tabN z n hz)]; exact hz, fun y hy ny hny => ⟨ny, by rw [ht y (h.tabN y ny hny)]; exact hny, rfl, rfl, rfl⟩⟩
  refine ⟨fun x kd al lk dt id pk he => ?_, ?_, fun s lk ids cn he => ?_⟩
  · refine (h.nmd g G hG _ _ _ _ _ _ _ he).keep gr.s (ck id) ?_ ?_
    · intro k K lk _ hK hq
      obtain ⟨K', a, b⟩ := hR k K hK
      exact ⟨K', a, b.s.up, b.cur (by simp [hq, RCur.act])⟩
    · intro k s K lk ids cn _ hK hs hi
      obtain ⟨K', a, b⟩ := hR k K hK
      obtain ⟨lk', ids', cn', p, q⟩ := b.scp _ _ _ _ hs
      exact ⟨K', _, _, _, a, p, q _ hi⟩
  · have hu := h.up g G hG
    refine hu.keep gr.s gr.pk hnx ?_ ?_ ?_
    · intro P hP n hn
      have : P < st.nx := by
        unfold UpOk at hu
        split at hu
        · simp [hu.2.1] at hP
        · obtain ⟨_, _, _, _, e, _⟩ := hu; exact (e P hP).2.1
        · obtain ⟨_, _, _, _, _, _, _, _, e, _⟩ := hu; simp [e] at hP
      rw [ht P this] at hn
      exact ⟨hn, (ck P n hn).2⟩
    · intro k K _ hK
      obtain ⟨K', a, b⟩ := hR k K hK
      exact ⟨K', a, b.s.anc, fun r lk e => by rw [b.cur (by simp [e, RCur.act]), e], fun x al lk dt id e => ⟨dt, b.nam _ _ _ _ _ _ _ e⟩⟩
    · intro k s K lk ids cn _ hK hs
      obtain ⟨K', a, b⟩ := hR k K hK
      obtain ⟨lk', ids', cn', p, q⟩ := b.scp _ _ _ _ hs
      exact ⟨K', _, _, _, a, b.s.anc, p⟩
  · have hs := h.scp g G hG _ _ _ _ he
    refine (show ScpOk st g G s lk ids from hs).keep gr.s ?_ (fun P _ => ck P) ?_
    · cases e : st'.fr s with
      | none => rfl
      | some G' =>
        obtain ⟨G, a, -⟩ := hb s G' e (h.eidN g G hG _ he s rfl)
        rw [hs.1] at a; cases a
    · intro P _ n hn H' hH'
      exact hb _ H' hH' (h.hmN P n hn)

/-- a new owner, or a new borrow made inside the frame -/
theorem SInv.push {st st'} (h : SInv st) {f F c x kd al lk dt n} (hF : st.fr f = some F) (ha : F.cur.act = true) (hc : c.act = true)
    (hfr : st'.fr = upd st.fr f (some { F with cur := c, ents := .nam x kd al lk dt st.nx none :: F.ents }))
    (htab : st'.tab = upd st.tab st.nx (some n)) (hnx : st'.nx = st.nx + 1)
    (hx : ∀ e ∈ F.ents, e.isNam x = false)
    (hn : n.hm = f ∧ n.nm = x ∧ n.al = al ∧ n.fs = f :: F.anc) (hal : al ≠ [])
    (hk : (kd = .own ∧ n.ch = [] ∧ lk = []) ∨ (kd = .bor ∧ Link st f lk n))
    (hp : (n.ch = [] ∧ n.rt = st.nx) ∨ ∃ y ny, n.ch = y :: ny.ch ∧ st.tab y = some ny ∧ Sub n ny)
    (hs : ∀ z nz, st.tab z = some nz → z ∉ n.ch → NC n nz) : SInv st' := by
  have ht : ∀ z, z < st.nx → st'.tab z = st.tab z := fun z hz => by rw [htab, upd_ne _ _ _ (by omega)]
  have ext : ∀ z m, st.tab z = some m → st'.tab z = some m := fun z m hz => by rw [ht z (h.tabN z m hz)]; exact hz
  have gF : Grow F { F with cur := c, ents := .nam x kd al lk dt st.nx none :: F.ents } :=
    Grow.of ⟨rfl, rfl, rfl⟩ (by rw [act_parked ha, act_parked hc]) (by simp [ha]) (fun e he => List.mem_cons_of_mem _ he)
  have hR : ∀ g G, st.fr g = some G → ∃ G', st'.fr g = some G' ∧ Grow G G' := by
    intro g G hG; rw [hfr]
    by_cases e : g = f
    · subst e; rw [hF] at hG; cases hG; exact ⟨_, upd_same _ _ _, gF⟩
    · exact ⟨G, by rw [upd_ne _ _ _ e]; exact hG, .refl G⟩
  have hb : ∀ g G', st'.fr g = some G' → g < st.nx → ∃ G, st.fr g = some G ∧ G'.up = G.up := by
    rw [hfr]; exact fr_cases (fun _ => ⟨F, hF, rfl⟩) fun g G _ hG _ => ⟨G, hG, rfl⟩
  have old := fun {g G G'} => h.old (by omega) ht hR hb (g := g) (G := G) (G' := G')
  have ln : ∀ g lk, Link st g lk n → Link st' g lk n := fun g lk hl => hl.keep fun y _ ny hy => ⟨ny, ext _ _ hy, rfl, rfl, rfl⟩
  constructor
  · rw [hfr, hnx]; exact fr_cases (Nat.lt_succ_of_lt (h.frN f F hF)) fun g G _ hG => Nat.lt_succ_of_lt (h.frN g G hG)
  · rw [htab, hnx]; exact tab_cases (Nat.lt_succ_self _) fun g G _ hG => Nat.lt_succ_of_lt (h.tabN g G hG)
  · intro z m hz; rw [htab] at hz; revert z m hz
    refine tab_cases ?_ ?_
    · rcases hp with a | ⟨y, ny, a, b, c⟩
      · exact .inl a
      · exact .inr ⟨y, ny, a, h.tabN y ny b, ext _ _ b, c⟩
    · intro z nz _ hz
      rcases h.par z nz hz with a | ⟨y, ny, a, b, c, d⟩
      · exact .inl a
      · exact .inr ⟨y, ny, a, b, ext _ _ c, d⟩
  · intro a na b nb hna hnb hab h1 h2
    rw [htab] at hna hnb
    by_cases ea : a = st.nx
    · subst ea; rw [upd_same] at hna; cases hna
      rw [upd_ne _ _ _ (Ne.symm hab)] at hnb
      exact hs b nb hnb h1
    · rw [upd_ne _ _ _ ea] at hna
      by_cases eb : b = st.nx
      · subst eb; rw [upd_same] at hnb; cases hnb; exact (hs a na hna h2).symm
      · rw [upd_ne _ _ _ eb] at hnb; exact h.sep a na b nb hna hnb hab h1 h2
  · intro g G' hG'; rw [hfr] at hG'; revert g G' hG'
    refine fr_cases ?_ fun g G _ hG => (old hG (.refl G)).1
    intro x' kd' al' lk' dt' id' pk' he
    rcases List.mem_cons.1 he with e | he
    · cases e
      refine ⟨n, by rw [htab, upd_same], hn.1, hn.2.1, hn.2.2.1, ?_⟩
      rcases hk with ⟨rfl, a, b⟩ | ⟨rfl, a⟩
      · exact ⟨a, b, rfl, hn.2.2.2⟩
      · exact ⟨rfl, ln _ _ a, hn.2.2.2⟩
    · exact (old hF gF).1 _ _ _ _ _ _ _ he
  · intro g G' hG'; rw [hfr] at hG'; revert g G' hG'
    exact fr_cases (old hF gF).2.1 fun g G _ hG => (old hG (.refl G)).2.1
  · intro g G' hG'; rw [hfr] at hG'; revert g G' hG'
    refine fr_cases ?_ ?_
    · intro k r lk e; simp only at e; rw [e] at hc; simp [RCur.act] at hc
    · intro g G _ hG k r lk e
      obtain ⟨H, a, b, c, d⟩ := h.wait g G hG k r lk e
      obtain ⟨H', hH', v⟩ := hR _ H a
      exact ⟨H', hH', by rw [v.s.up, b], by rw [v.pk, c], d⟩
  · intro g G' hG'; rw [hfr] at hG'; revert g G' hG'
    refine fr_cases ?_ fun g G _ hG => (old hG (.refl G)).2.2
    intro s lk ids cn he
    exact (old hF gF).2.2 s lk ids cn (by simpa using he)
  · rw [htab, hnx]; exact tab_cases (by rw [hn.1]; exact Nat.lt_succ_of_lt (h.frN f F hF)) fun g G _ hG => Nat.lt_succ_of_lt (h.hmN g G hG)
  · rw [htab]; exact tab_cases (by rw [hn.2.2.1]; exact hal) fun z m _ hz => h.alne z m hz
  · intro z m hz; rw [htab] at hz; revert z m hz
    refine tab_cases ?_ ?_
    · refine ⟨f, _, by rw [hfr]; exact upd_same _ _ _, .inr (.inl ⟨x, kd, al, lk, dt, none, by simp, ?_⟩)⟩
      rcases hk with ⟨rfl, _⟩ | ⟨rfl, _⟩ <;> simp
    · intro z m _ hz
      obtain ⟨g, G, hG, hh⟩ := h.hold z m hz
      obtain ⟨G', hG', v⟩ := hR _ G hG
      exact ⟨g, G', hG', v.held hh⟩
  · rw [hfr]; refine fr_cases ?_ fun g G _ hG => h.nms g G hG
    refine List.pairwise_cons.2 ⟨fun e he x' hx' => ?_, h.nms f F hF⟩
    simp only [REnt.isNam, beq_iff_eq] at hx'
    subst hx'; exact hx e he
  · rw [hfr]; refine fr_cases ?_ fun g G _ hG => h.ord g G hG
    exact List.pairwise_cons.2 ⟨fun e he i hi => by simp [REnt.eid] at hi, h.ord f F hF⟩
  · rw [hfr, hnx]; refine fr_cases ?_ fun g G _ hG e he i hi => Nat.lt_succ_of_lt (h.eidN g G hG e he i hi)
    intro e he i hi
    rcases List.mem_cons.1 he with e' | he
    · subst e'; simp [REnt.eid] at hi
    · exact Nat.lt_succ_of_lt (h.eidN f F hF e he i hi)

/-- entering a `scope` -/
theorem SInv.scope {st st'} (h : SInv st) {f F c} (hF : st.fr f = some F) (ha : F.cur.act = true) (hc : c.act = true)
    (hfr : st'.fr = upd st.fr f (some { F with cur := c, ents := .scp st.nx [] [] false :: F.ents }))
    (htab : st'.tab = st.tab) (hnx : st'.nx = st.nx + 1) : SInv st' := by
  have gF : Grow F { F with cur := c, ents := .scp st.nx [] [] false :: F.ents } :=
    Grow.of ⟨rfl, rfl, rfl⟩ (by rw [act_parked ha, act_parked hc]) (by simp [ha]) (fun e he => List.mem_cons_of_mem _ he)
  have hR : ∀ g G, st.fr g = some G → ∃ G', st'.fr g = some G' ∧ Grow G G' := by
    intro g G hG; rw [hfr]
    by_cases e : g = f
    · subst e; rw [hF] at hG; cases hG; exact ⟨_, upd_same _ _ _, gF⟩
    · exact ⟨G, by rw [upd_ne _ _ _ e]; exact hG, .refl G⟩
  have hb : ∀ g G', st'.fr g = some G' → g < st.nx → ∃ G, st.fr g = some G ∧ G'.up = G.up := by
    rw [hfr]; exact fr_cases (fun _ => ⟨F, hF, rfl⟩) fun g G _ hG _ => ⟨G, hG, rfl⟩
  have old := fun {g G G'} => h.old (by omega) (fun z _ => by rw [htab]) hR hb (g := g) (G := G) (G' := G')
  constructor
  · rw [hfr, hnx]; exact fr_cases (Nat.lt_succ_of_lt (h.frN f F hF)) fun g G _ hG => Nat.lt_succ_of_lt (h.frN g G hG)
  · rw [htab, hnx]; exact fun g G hG => Nat.lt_succ_of_lt (h.tabN g G hG)
  · rw [htab]; exact h.par
  · rw [htab]; exact h.sep
  · intro g G' hG'; rw [hfr] at hG'; revert g G' hG'
    refine fr_cases ?_ fun g G _ hG => (old hG (.refl G)).1
    intro x' kd' al' lk' dt' id' pk' he
    exact (old hF gF).1 _ _ _ _ _ _ _ (by simpa using he)
  · intro g G' hG'; rw [hfr] at hG'; revert g G' hG'
    exact fr_cases (old hF gF).2.1 fun g G _ hG => (old hG (.refl G)).2.1
  · intro g G' hG'; rw [hfr] at hG'; revert g G' hG'
    refine fr_cases ?_ ?_
    · intro k r lk e; simp only at e; rw [e] at hc; simp [RCur.act] at hc
    · intro g G _ hG k r lk e
      obtain ⟨H, a, b, c, d⟩ := h.wait g G hG k r lk e
      obtain ⟨H', hH', v⟩ := hR _ H a
      exact ⟨H', hH', by rw [v.s.up, b], by rw [v.pk, c], d⟩
  · intro g G' hG'; rw [hfr] at hG'; revert g G' hG'
    refine fr_cases ?_ fun g G _ hG => (old hG (.refl G)).2.2
    intro s lk ids cn he
    rcases List.mem_cons.1 he with e | he
    · cases e
      refine ⟨?_, by simp⟩
      cases e : st'.fr st.nx with
      | none => rfl
      | some K =>
        rw [hfr, upd_ne _ _ _ (Nat.ne_of_gt (h.frN f F hF))] at e
        exact absurd (h.frN _ _ e) (Nat.lt_irrefl _)
    · exact (old hF gF).2.2 s lk ids cn he
  · rw [htab, hnx]; exact fun g G hG => Nat.lt_succ_of_lt (h.hmN g G hG)
  · rw [htab]; exact h.alne
  · intro z m hz; rw [htab] at hz
    obtain ⟨g, G, hG, hh⟩ := h.hold z m hz
    obtain ⟨G', hG', v⟩ := hR _ G hG
    exact ⟨g, G', hG', v.held hh⟩
  · rw [hfr]; refine fr_cases ?_ fun g G _ hG => h.nms g G hG
    exact List.pairwise_cons.2 ⟨fun e he x' hx' => by simp [REnt.isNam] at hx', h.nms f F hF⟩
  · rw [hfr]; refine fr_cases ?_ fun g G _ hG => h.ord g G hG
    refine List.pairwise_cons.2 ⟨fun e he i hi j hj => ?_, h.ord f F hF⟩
    simp only [REnt.eid, Option.some.injEq] at hi
    subst hi; exact h.eidN f F hF e he j hj
  · rw [hfr, hnx]; refine fr_cases ?_ fun g G _ hG e he i hi => Nat.lt_succ_of_lt (h.eidN g G hG e he i hi)
    intro e he i hi
    rcases List.mem_cons.1 he with e' | he
    · subst e'; simp only [REnt.eid, Option.some.injEq] at hi; omega
    · exact Nat.lt_succ_of_lt (h.eidN f F hF e he i hi)

theorem mem_rrm {x es e} : e ∈ rrm x es ↔ e ∈ es ∧ e.isNam x = false := by simp [rrm]

/-- the parts of the invariant that survive when the childless nodes `D` go away -/
theorem SInv.killT {st st' : State} (h : SInv st) (D : Nat → Prop)
    (ht : ∀ z n, st'.tab z = some n → st.tab z = some n ∧ ¬ D z) (hk : ∀ z n, st.tab z = some n → ¬ D z → st'.tab z = some n)
    (hD : ∀ z n, st.tab z = some n → ∀ y ∈ n.ch, ¬ D y) :
    (∀ n : Node, (∃ z, st.tab z = some n) → ChK st st' n) ∧
    (∀ z n, st'.tab z = some n → (n.ch = [] ∧ n.rt = z) ∨ ∃ y ny, n.ch = y :: ny.ch ∧ y < z ∧ st'.tab y = some ny ∧ Sub n ny) ∧
    (∀ a n b z, st'.tab a = some n → st'.tab b = some z → a ≠ b → b ∉ n.ch → a ∉ z.ch → NC n z) := by
  refine ⟨fun n ⟨z, hz⟩ y hy ny hny => ⟨ny, hk y ny hny (hD z n hz y hy), rfl, rfl, rfl⟩, fun z n hz => ?_, ?_⟩
  · rcases h.par z n (ht z n hz).1 with a | ⟨y, ny, a, b, c, d⟩
    · exact .inl a
    · exact .inr ⟨y, ny, a, b, hk y ny c (hD z n (ht z n hz).1 y (by simp [a])), d⟩
  · intro a n b z ha hb; exact h.sep a n b z (ht a n ha).1 (ht b z hb).1

theorem SInv.pidN {st} (h : SInv st) {g G} (hG : st.fr g = some G) {P} (hP : P ∈ G.pids) : P < st.nx ∧ ∀ n, st.tab P = some n → n.hm = g ∧ n.fs = g :: G.anc ∧ ∃ k, G.up = .call k := by
  have hu := h.up g G hG
  unfold UpOk at hu
  split at hu
  · simp [hu.2.1] at hP
  · rename_i k hk
    obtain ⟨_, _, _, _, e, _⟩ := hu; exact ⟨(e P hP).2.1, fun n hn => ⟨((e P hP).2.2 n hn).1, ((e P hP).2.2 n hn).2, k, hk⟩⟩
  · obtain ⟨_, _, _, _, _, _, _, _, e, _⟩ := hu; simp [e] at hP

/-- a name that is an owner or a borrow ends -/
theorem SInv.rel {st st'} (h : SInv st) {f F c x kd al lk dt id} (hF : st.fr f = some F) (ha : F.cur.act = true) (hc : c.act = true)
    (he : .nam x kd al lk dt id none ∈ F.ents) (hkd : kd ≠ .par) (hl : ∀ e ∈ F.ents, ∀ l ∈ e.lks, l.1 ≠ x)
    (hfr : st'.fr = upd st.fr f (some { F with cur := c, ents := rrm x F.ents }))
    (htab : st'.tab = upd st.tab id none) (hnx : st'.nx = st.nx) : SInv st' := by
  obtain ⟨n, n1, n2, n3, n4, n5⟩ := h.nmd f F hF _ _ _ _ _ _ _ he
  have nfs : n.fs = f :: F.anc := by
    cases kd
    · exact n5.2.2.2
    · exact n5.2.2
    · exact n5.1
    · exact absurd rfl hkd
  have hD := h.childless hF ha n1 n2 (by rw [n3]; exact hl)
  have ht : ∀ z m, st'.tab z = some m → st.tab z = some m ∧ z ≠ id := by
    intro z m hz; rw [htab] at hz; unfold upd at hz; grind
  have hk : ∀ z m, st.tab z = some m → z ≠ id → st'.tab z = some m := by
    intro z m hz hne; rw [htab, upd_ne _ _ _ hne]; exact hz
  obtain ⟨ck, kp, ks⟩ := h.killT (· = id) ht hk (fun z m hz y hy e => hD z m hz (e ▸ hy))
  have sF : SameF F { F with cur := c, ents := rrm x F.ents } := ⟨rfl, rfl, rfl⟩
  have fro : ∀ g G, g ≠ f → st.fr g = some G → st'.fr g = some G := fun g G e hG => by rw [hfr, upd_ne _ _ _ e]; exact hG
  have frf : st'.fr f = some { F with cur := c, ents := rrm x F.ents } := by rw [hfr, upd_same]
  have nid : ∀ g G G', st.fr g = some G → (∀ e ∈ G'.ents, e ∈ G.ents) → (g = f → G' = { F with cur := c, ents := rrm x F.ents }) →
      ∀ x' kd' al' lk' dt' id' pk', .nam x' kd' al' lk' dt' id' pk' ∈ G'.ents → id' ≠ id := by
    intro g G G' hG hs hq x' kd' al' lk' dt' id' pk' he' e
    subst e
    obtain ⟨m, m1, m2, m3, -⟩ := h.nmd g G hG _ _ _ _ _ _ _ (hs _ he')
    rw [n1] at m1; cases m1
    have := hq (m2.symm.trans n2)
    subst this
    simp only [mem_rrm, REnt.isNam] at he'
    grind
  have keepN : ∀ g G G', st.fr g = some G → SameF G G' → (∀ e ∈ G'.ents, e ∈ G.ents) → (g = f → G' = { F with cur := c, ents := rrm x F.ents }) →
      ∀ x' kd' al' lk' dt' id' pk', .nam x' kd' al' lk' dt' id' pk' ∈ G'.ents → NamOk st' g G' x' kd' al' lk' id' pk' := by
    intro g G G' hG u hs hq x' kd' al' lk' dt' id' pk' he'
    refine (h.nmd g G hG _ _ _ _ _ _ _ (hs _ he')).keep u ?_ ?_ ?_
    · intro m hm; exact ⟨hk _ m hm (nid g G G' hG hs hq _ _ _ _ _ _ _ he'), ck m ⟨_, hm⟩⟩
    · intro k K lk _ hK hp
      by_cases e : k = f
      · subst e; rw [hF] at hK; cases hK; rw [hp] at ha; simp [RCur.act] at ha
      · exact ⟨K, fro k K e hK, rfl, rfl⟩
    · intro k s K lk ids cn _ hK hs hi
      by_cases e : k = f
      · subst e; rw [hF] at hK; cases hK
        exact ⟨_, lk, ids, cn, frf, by simp only [mem_rrm]; exact ⟨hs, rfl⟩, hi⟩
      · exact ⟨K, lk, ids, cn, fro k K e hK, hs, hi⟩
  have keepU : ∀ g G G', st.fr g = some G → SameF G G' → G'.cur.isParked = G.cur.isParked → UpOk st' g G' := by
    intro g G G' hG u hq
    refine (h.up g G hG).keep u hq (by omega) ?_ ?_ ?_
    · intro P _ m hm; exact ⟨(ht P m hm).1, ck m ⟨P, (ht P m hm).1⟩⟩
    · intro k K _ hK
      by_cases e : k = f
      · subst e; rw [hF] at hK; cases hK
        refine ⟨_, frf, rfl, ?_, ?_⟩
        · intro r lk e; rw [e] at ha; simp [RCur.act] at ha
        · intro x' al' lk' dt' id' he'
          refine ⟨dt', ?_⟩
          simp only [mem_rrm]
          refine ⟨he', ?_⟩
          simp only [REnt.isNam, beq_eq_false_iff_ne]
          intro e; subst e
          have := mem_dis (h.nms k F hF) he he' x (by simp [REnt.isNam]) (by simp [REnt.isNam])
          simp at this
      · exact ⟨K, fro k K e hK, rfl, fun _ _ e => e, fun _ _ _ dt _ e => ⟨dt, e⟩⟩
    · intro k s K lk ids cn _ hK hs
      by_cases e : k = f
      · subst e; rw [hF] at hK; cases hK
        exact ⟨_, lk, ids, cn, frf, rfl, by simp only [mem_rrm]; exact ⟨hs, rfl⟩⟩
      · exact ⟨K, lk, ids, cn, fro k K e hK, rfl, hs⟩
  have none' : ∀ s, st.fr s = none → st'.fr s = none := by
    intro s hs; rw [hfr, upd_ne]; exact hs; rintro rfl; rw [hF] at hs; cases hs
  have keepS : ∀ g G G', st.fr g = some G → SameF G G' → (∀ e ∈ G'.ents, e ∈ G.ents) → ∀ s lk ids cn, .scp s lk ids cn ∈ G'.ents → ScpOk st' g G' s lk ids := by
    intro g G G' hG u hs s lk ids cn he'
    have hso := h.scp g G hG _ _ _ _ (hs _ he')
    refine (show ScpOk st g G s lk ids from hso).keep u (none' s hso.1) ?_ ?_
    · intro P hP m hm
      refine ⟨hk P m hm ?_, ck m ⟨P, hm⟩⟩
      rintro rfl
      obtain ⟨m', m1, _, m3, _⟩ := hso.2 P hP
      rw [n1] at m1; cases m1
      rw [nfs] at m3; injection m3 with m3 _
      rw [← m3, hF] at hso; cases hso.1
    · intro P _ m _ H'
      rw [hfr]; revert H'
      have : ∀ k K, upd st.fr f (some { F with cur := c, ents := rrm x F.ents }) k = some K → ∃ H, st.fr k = some H ∧ K.up = H.up :=
        fr_cases ⟨F, hF, rfl⟩ fun g G _ hG => ⟨G, hG, rfl⟩
      exact this _
  constructor
  · rw [hfr, hnx]; exact fr_cases (h.frN f F hF) fun g G _ hG => h.frN g G hG
  · rw [hnx]; exact fun z m hz => h.tabN z m (ht z m hz).1
  · exact kp
  · exact ks
  · intro g G' hG'; rw [hfr] at hG'; revert g G' hG'
    exact fr_cases (keepN f F _ hF sF (fun e he => (mem_rrm.1 he).1) (fun _ => rfl)) fun g G hne hG => keepN g G G hG (.refl G) (fun _ h => h) (fun e => absurd e hne)
  · intro g G' hG'; rw [hfr] at hG'; revert g G' hG'
    exact fr_cases (keepU f F _ hF sF (by simp only; rw [act_parked ha, act_parked hc])) fun g G _ hG => keepU g G G hG (.refl G) rfl
  · intro g G' hG'; rw [hfr] at hG'; revert g G' hG'
    refine fr_cases ?_ ?_
    · intro k r lk e; simp only at e; rw [e] at hc; simp [RCur.act] at hc
    · intro g G hne hG k r lk e
      obtain ⟨H, a, b, c', d⟩ := h.wait g G hG k r lk e
      by_cases e : k = f
      · subst e; rw [hF] at a; cases a; exact ⟨_, frf, b, act_parked hc, d⟩
      · exact ⟨H, fro k H e a, b, c', d⟩
  · intro g G' hG'; rw [hfr] at hG'; revert g G' hG'
    exact fr_cases (keepS f F _ hF sF (fun e he => (mem_rrm.1 he).1)) fun g G hne hG => keepS g G G hG (.refl G) (fun _ h => h)
  · rw [hnx]; exact fun z m hz => h.hmN z m (ht z m hz).1
  · exact fun z m hz => h.alne z m (ht z m hz).1
  · intro z m hz
    obtain ⟨hz, hne⟩ := ht z m hz
    obtain ⟨g, G, hG, hh⟩ := h.hold z m hz
    by_cases e : g = f
    · subst e; rw [hF] at hG; cases hG
      refine ⟨g, _, frf, ?_⟩
      rcases hh with a | ⟨x', kd', al', lk', dt', pk', a, b⟩ | ⟨s, lk', ids, cn, a, b⟩
      · exact .inl a
      · refine .inr (.inl ⟨x', kd', al', lk', dt', pk', ?_, b⟩)
        simp only [mem_rrm]
        refine ⟨a, ?_⟩
        simp only [REnt.isNam, beq_eq_false_iff_ne]
        intro e; subst e
        have := mem_dis (h.nms g F hF) he a x (by simp [REnt.isNam]) (by simp [REnt.isNam])
        simp only [REnt.nam.injEq] at this; exact hne this.2.2.2.2.2.1.symm
      · exact .inr (.inr ⟨s, lk', ids, cn, by simp only [mem_rrm]; exact ⟨a, rfl⟩, b⟩)
    · exact ⟨g, G, fro g G e hG, hh⟩
  · rw [hfr]; exact fr_cases ((h.nms f F hF).sublist List.filter_sublist) fun g G _ hG => h.nms g G hG
  · rw [hfr]; exact fr_cases ((h.ord f F hF).sublist List.filter_sublist) fun g G _ hG => h.ord g G hG
  · rw [hfr, hnx]; exact fr_cases (fun e he => h.eidN f F hF e (mem_rrm.1 he).1) fun g G _ hG => h.eidN g G hG

theorem eid_uniq {S : List REnt} {a b : REnt} (h : S.Pairwise IdGt) (ha : a ∈ S) (hb : b ∈ S) {i} (h1 : a.eid = some i) (h2 : b.eid = some i) : a = b := by
  induction S with
  | nil => simp at ha
  | cons e S ih =>
    rw [List.pairwise_cons] at h
    simp only [List.mem_cons] at ha hb
    rcases ha with rfl | ha <;> rcases hb with rfl | hb
    · rfl
    · exact absurd (h.1 b hb i h1 i h2) (Nat.lt_irrefl _)
    · exact absurd (h.1 a ha i h2 i h1) (Nat.lt_irrefl _)
    · exact ih h.2 ha hb

/-- a loan ends: its borrow goes, the frame that made it starts its cleanup, and we wait for that -/
theorem SInv.relC {st st'} (h : SInv st) {f F x kd al lk dt id k H lk' r} (hF : st.fr f = some F) (ha : F.cur.act = true)
    (he : .nam x kd al lk dt id (some k) ∈ F.ents) (hl : ∀ e ∈ F.ents, ∀ l ∈ e.lks, l.1 ≠ x)
    (hH : st.fr k = some H) (hpk : H.cur = .parked lk')
    (hfr : st'.fr = upd (upd st.fr f (some { F with cur := .wait k r lk, ents := rrm x F.ents })) k (some { H with cur := .sg .go }))
    (htab : st'.tab = upd st.tab id none) (hnx : st'.nx = st.nx) : SInv st' := by
  have hkd : kd = .call := by
    obtain ⟨n, n1, n2, n3, n4, n5⟩ := h.nmd f F hF _ _ _ _ _ _ _ he
    cases kd <;> simp at n5 ⊢
  subst hkd
  obtain ⟨n, n1, n2, n3, n4, nfs, k', H', lk'', q1, q2, q3, q4, q5⟩ := h.nmd f F hF _ _ _ _ _ _ _ he
  cases q1
  rw [hH] at q2; cases q2
  have hkf : k ≠ f := by rintro rfl; rw [hF] at hH; cases hH; rw [hpk] at ha; simp [RCur.act] at ha
  have hD := h.childless hF ha n1 n2 (by rw [n3]; exact hl)
  have ht : ∀ z m, st'.tab z = some m → st.tab z = some m ∧ z ≠ id := by
    intro z m hz; rw [htab] at hz; unfold upd at hz; grind
  have hk : ∀ z m, st.tab z = some m → z ≠ id → st'.tab z = some m := by
    intro z m hz hne; rw [htab, upd_ne _ _ _ hne]; exact hz
  obtain ⟨ck, kp, ks⟩ := h.killT (· = id) ht hk (fun z m hz y hy e => hD z m hz (e ▸ hy))
  have sF : SameF F { F with cur := .wait k r lk, ents := rrm x F.ents } := ⟨rfl, rfl, rfl⟩
  have sH : SameF H { H with cur := .sg .go } := ⟨rfl, rfl, rfl⟩
  have fro : ∀ g G, g ≠ f → g ≠ k → st.fr g = some G → st'.fr g = some G := fun g G e e' hG => by rw [hfr, upd_ne _ _ _ e', upd_ne _ _ _ e]; exact hG
  have frf : st'.fr f = some { F with cur := .wait k r lk, ents := rrm x F.ents } := by rw [hfr, upd_ne _ _ _ (Ne.symm hkf), upd_same]
  have frk : st'.fr k = some { H with cur := .sg .go } := by rw [hfr, upd_same]
  have cs : ∀ {P : Nat → Frame → Prop}, P k { H with cur := .sg .go } → P f { F with cur := .wait k r lk, ents := rrm x F.ents } →
      (∀ g G, g ≠ f → g ≠ k → st.fr g = some G → P g G) → ∀ g G, st'.fr g = some G → P g G := by
    intro P a b c; rw [hfr]
    refine fr_cases a fun g G hne hG => ?_
    by_cases e : g = f
    · subst e; rw [upd_same] at hG; cases hG; exact b
    · rw [upd_ne _ _ _ e] at hG; exact c g G e hne hG
  have hne' : ∀ e ∈ rrm x F.ents, e.eid ≠ some k := by
    intro e he' hc
    have := eid_uniq (h.ord f F hF) he (mem_rrm.1 he').1 (i := k) rfl hc
    subst this; have := (mem_rrm.1 he').2; simp [REnt.isNam] at this
  have nid : ∀ g G (es : List REnt), st.fr g = some G → (∀ e ∈ es, e ∈ G.ents) → (g = f → es = rrm x F.ents) →
      ∀ x' kd' al' lk' dt' id' pk', .nam x' kd' al' lk' dt' id' pk' ∈ es → id' ≠ id := by
    intro g G es hG hs hq x' kd' al' lk' dt' id' pk' he' e
    subst e
    obtain ⟨m, m1, m2, m3, -⟩ := h.nmd g G hG _ _ _ _ _ _ _ (hs _ he')
    rw [n1] at m1; cases m1
    have := hq (m2.symm.trans n2)
    subst this
    simp only [mem_rrm, REnt.isNam] at he'
    grind
  have keepN : ∀ g G G', st.fr g = some G → SameF G G' → (∀ e ∈ G'.ents, e ∈ G.ents) → (g = f → G'.ents = rrm x F.ents) →
      ∀ x' kd' al' lk' dt' id' pk', .nam x' kd' al' lk' dt' id' pk' ∈ G'.ents → NamOk st' g G' x' kd' al' lk' id' pk' := by
    intro g G G' hG u hs hq x' kd' al' lk' dt' id' pk' he'
    refine (h.nmd g G hG _ _ _ _ _ _ _ (hs _ he')).keep u ?_ ?_ ?_
    · intro m hm; exact ⟨hk _ m hm (nid g G _ hG hs hq _ _ _ _ _ _ _ he'), ck m ⟨_, hm⟩⟩
    · intro j K lk hj hK hp
      subst hj
      by_cases e : j = f
      · subst e; rw [hF] at hK; cases hK; rw [hp] at ha; simp [RCur.act] at ha
      · by_cases e' : j = k
        · subst e'
          exfalso
          obtain ⟨m, _, _, _, _, m5⟩ := h.nmd g G hG _ _ _ _ _ _ _ (hs _ he')
          have : g = f := by
            cases kd' <;> simp at m5
            obtain ⟨_, K', m6, m7, _⟩ := m5
            rw [hH] at m6; cases m6; rw [q3] at m7; cases m7; rfl
          rw [hq this] at he'
          exact hne' _ he' rfl
        · exact ⟨K, fro j K e e' hK, rfl, rfl⟩
    · intro j s K lk ids cn _ hK hs hi
      by_cases e : j = f
      · subst e; rw [hF] at hK; cases hK
        exact ⟨_, lk, ids, cn, frf, by simp only [mem_rrm]; exact ⟨hs, rfl⟩, hi⟩
      · by_cases e' : j = k
        · subst e'; rw [hH] at hK; cases hK; exact ⟨_, lk, ids, cn, frk, hs, hi⟩
        · exact ⟨K, lk, ids, cn, fro j K e e' hK, hs, hi⟩
  have keepU : ∀ g G G', g ≠ k → st.fr g = some G → SameF G G' → G'.cur.isParked = G.cur.isParked → UpOk st' g G' := by
    intro g G G' hgk hG u hq
    refine (h.up g G hG).keep u hq (by omega) ?_ ?_ ?_
    · intro P _ m hm; exact ⟨(ht P m hm).1, ck m ⟨P, (ht P m hm).1⟩⟩
    · intro j K _ hK
      by_cases e : j = f
      · subst e; rw [hF] at hK; cases hK
        refine ⟨_, frf, rfl, ?_, ?_⟩
        · intro r lk e; rw [e] at ha; simp [RCur.act] at ha
        · intro x' al' lk' dt' id' he'
          refine ⟨dt', ?_⟩
          simp only [mem_rrm]
          refine ⟨he', ?_⟩
          simp only [REnt.isNam, beq_eq_false_iff_ne]
          intro e; subst e
          have := mem_dis (h.nms j F hF) he he' x (by simp [REnt.isNam]) (by simp [REnt.isNam])
          simp only [REnt.nam.injEq, Option.some.injEq] at this; exact hgk this.2.2.2.2.2.2.symm
      · by_cases e' : j = k
        · subst e'; rw [hH] at hK; cases hK
          exact ⟨_, frk, rfl, fun r lk e => (by rw [hpk] at e; cases e), fun _ _ _ dt _ e => ⟨dt, e⟩⟩
        · exact ⟨K, fro j K e e' hK, rfl, fun _ _ e => e, fun _ _ _ dt _ e => ⟨dt, e⟩⟩
    · intro j s K lk ids cn _ hK hs
      by_cases e : j = f
      · subst e; rw [hF] at hK; cases hK
        exact ⟨_, lk, ids, cn, frf, rfl, by simp only [mem_rrm]; exact ⟨hs, rfl⟩⟩
      · by_cases e' : j = k
        · subst e'; rw [hH] at hK; cases hK; exact ⟨_, lk, ids, cn, frk, rfl, hs⟩
        · exact ⟨K, lk, ids, cn, fro j K e e' hK, rfl, hs⟩
  have keepUk : UpOk st' k { H with cur := .sg .go } := by
    have hu := h.up k H hH
    unfold UpOk at hu ⊢
    simp only [q3] at hu ⊢
    obtain ⟨G, e1, e2, e3, e4, e5⟩ := hu
    rw [hF] at e1; cases e1
    refine ⟨_, frf, e2, e3, fun P hP => ⟨(e4 P hP).1, hnx ▸ (e4 P hP).2.1, fun m hm => (e4 P hP).2.2 m (ht P m hm).1⟩, .inl ⟨rfl, r, lk, rfl, ?_⟩⟩
    rcases e5 with ⟨a, -⟩ | ⟨-, x', al', lk2, dt', id', b, c⟩
    · rw [hpk] at a; simp [RCur.isParked] at a
    · have := eid_uniq (h.ord f F hF) he b (i := k) rfl rfl
      cases this
      exact fun P hP m hm => (c P hP m (ht P m hm).1).keep (ck m ⟨P, (ht P m hm).1⟩)
  have none' : ∀ s, st.fr s = none → st'.fr s = none := by
    intro s hs
    rw [hfr, upd_ne, upd_ne]; exact hs
    · rintro rfl; rw [hF] at hs; cases hs
    · rintro rfl; rw [hH] at hs; cases hs
  have keepS : ∀ g G G', st.fr g = some G → SameF G G' → (∀ e ∈ G'.ents, e ∈ G.ents) → ∀ s lk ids cn, .scp s lk ids cn ∈ G'.ents → ScpOk st' g G' s lk ids := by
    intro g G G' hG u hs s lk ids cn he'
    have hso := h.scp g G hG _ _ _ _ (hs _ he')
    refine (show ScpOk st g G s lk ids from hso).keep u (none' s hso.1) ?_ ?_
    · intro P hP m hm
      refine ⟨hk P m hm ?_, ck m ⟨P, hm⟩⟩
      rintro rfl
      obtain ⟨m', m1, _, m3, _⟩ := hso.2 P hP
      rw [n1] at m1; cases m1
      rw [nfs] at m3; injection m3 with m3 _
      rw [← m3, hF] at hso; cases hso.1
    · intro P _ m _ H'
      have : ∀ j K, st'.fr j = some K → ∃ H, st.fr j = some H ∧ K.up = H.up :=
        cs ⟨H, hH, rfl⟩ ⟨F, hF, rfl⟩ fun g G _ _ hG => ⟨G, hG, rfl⟩
      exact this _ H'
  constructor
  · rw [hnx]; exact cs (h.frN k H hH) (h.frN f F hF) fun g G _ _ hG => h.frN g G hG
  · rw [hnx]; exact fun z m hz => h.tabN z m (ht z m hz).1
  · exact kp
  · exact ks
  · exact cs (keepN k H _ hH sH (fun _ h => h) (fun e => absurd e hkf)) (keepN f F _ hF sF (fun e he => (mem_rrm.1 he).1) (fun _ => rfl))
      fun g G hne _ hG => keepN g G G hG (.refl G) (fun _ h => h) (fun e => absurd e hne)
  · exact cs keepUk (keepU f F _ (Ne.symm hkf) hF sF (by simp only; rw [act_parked ha]; rfl)) fun g G _ hne hG => keepU g G G hne hG (.refl G) rfl
  · refine cs ?_ ?_ ?_
    · intro j r lk e; simp at e
    · intro j r' lk2 e; simp only [RCur.wait.injEq] at e
      obtain ⟨rfl, -, -⟩ := e
      exact ⟨_, frk, q3, rfl, hne'⟩
    · intro g G hne hne2 hG j r lk e
      obtain ⟨K, a, b, c', d⟩ := h.wait g G hG j r lk e
      by_cases e : j = f
      · subst e; rw [hF] at a; cases a; exact ⟨_, frf, b, rfl, d⟩
      · by_cases e' : j = k
        · subst e'; rw [hH] at a; cases a; rw [hpk] at c'; simp [RCur.isParked] at c'
        · exact ⟨K, fro j K e e' a, b, c', d⟩
  · exact cs (keepS k H _ hH sH (fun _ h => h)) (keepS f F _ hF sF (fun e he => (mem_rrm.1 he).1)) fun g G _ _ hG => keepS g G G hG (.refl G) (fun _ h => h)
  · rw [hnx]; exact fun z m hz => h.hmN z m (ht z m hz).1
  · exact fun z m hz => h.alne z m (ht z m hz).1
  · intro z m hz
    obtain ⟨hz, hne⟩ := ht z m hz
    obtain ⟨g, G, hG, hh⟩ := h.hold z m hz
    by_cases e : g = f
    · subst e; rw [hF] at hG; cases hG
      refine ⟨g, _, frf, ?_⟩
      rcases hh with a | ⟨x', kd', al', lk', dt', pk', a, b⟩ | ⟨s, lk', ids, cn, a, b⟩
      · exact .inl a
      · refine .inr (.inl ⟨x', kd', al', lk', dt', pk', ?_, b⟩)
        simp only [mem_rrm]
        refine ⟨a, ?_⟩
        simp only [REnt.isNam, beq_eq_false_iff_ne]
        intro e; subst e
        have := mem_dis (h.nms g F hF) he a x (by simp [REnt.isNam]) (by simp [REnt.isNam])
        simp only [REnt.nam.injEq] at this; exact hne this.2.2.2.2.2.1.symm
      · exact .inr (.inr ⟨s, lk', ids, cn, by simp only [mem_rrm]; exact ⟨a, rfl⟩, b⟩)
    · by_cases e' : g = k
      · subst e'; rw [hH] at hG; cases hG; exact ⟨g, _, frk, hh⟩
      · exact ⟨g, G, fro g G e e' hG, hh⟩
  · exact cs (h.nms k H hH) ((h.nms f F hF).sublist List.filter_sublist) fun g G _ _ hG => h.nms g G hG
  · exact cs (h.ord k H hH) ((h.ord f F hF).sublist List.filter_sublist) fun g G _ _ hG => h.ord g G hG
  · rw [hnx]; exact cs (h.eidN k H hH) (fun e he => h.eidN f F hF e (mem_rrm.1 he).1) fun g G _ _ hG => h.eidN g G hG

/-! frames that end -/

/-- the frame `f` is done and goes, with its parameters; if a caller waits, it goes on -/
structure After (f : Nat) (F : Frame) (g : Nat) (G G' : Frame) : Prop where
  s : SameF G G'
  e : G'.ents = G.ents
  c : (F.up ≠ .call g ∧ G'.cur = G.cur) ∨ (F.up = .call g ∧ G'.cur.act = true)

theorem SInv.done {st st'} (h : SInv st) {f F} (hF : st.fr f = some F) (ha : F.cur.act = true) (hes : F.ents = [])
    (hL : ∀ g G, g ≠ f → st.fr g = some G → ∃ G', st'.fr g = some G' ∧ After f F g G G')
    (hR : ∀ g G', st'.fr g = some G' → g ≠ f ∧ ∃ G, st.fr g = some G ∧ After f F g G G')
    (ht : ∀ z n, st'.tab z = some n ↔ st.tab z = some n ∧ z ∉ F.pids) (hnx : st'.nx = st.nx) : SInv st' := by
  have hup : ∀ g, F.up = .call g → ∃ G r lk, st.fr g = some G ∧ G.cur = .wait f r lk := by
    intro g hg
    have hu := h.up f F hF
    unfold UpOk at hu
    simp only [hg] at hu
    obtain ⟨G, e1, _, _, _, e5⟩ := hu
    rcases e5 with ⟨_, r, lk, b, _⟩ | ⟨a, _⟩
    · exact ⟨G, r, lk, e1, b⟩
    · rw [act_parked ha] at a; cases a
  have hD : ∀ z n, st.tab z = some n → ∀ y ∈ n.ch, y ∉ F.pids := by
    intro z n hz y hy hp
    obtain ⟨_, ny, hny, _⟩ := h.chain z n hz y hy
    exact h.childless hF ha hny ((h.pidN hF hp).2 ny hny).1 (by simp [hes]) z n hz hy
  obtain ⟨ck, kp, ks⟩ := h.killT (· ∈ F.pids) (fun z n => (ht z n).1) (fun z n a b => (ht z n).2 ⟨a, b⟩) hD
  have none' : ∀ s, st.fr s = none → st'.fr s = none := by
    intro s hs
    cases e : st'.fr s with
    | none => rfl
    | some G' => obtain ⟨_, G, a, _⟩ := hR s G' e; rw [hs] at a; cases a
  have nup : ∀ g G, st.fr g = some G → G.up ≠ .call f ∧ ∀ s, G.up ≠ .task f s := by
    intro g G hG
    have hu := h.up g G hG
    unfold UpOk at hu
    constructor
    · intro e; simp only [e] at hu
      obtain ⟨K, e1, _, _, _, e5⟩ := hu
      rw [hF] at e1; cases e1
      rcases e5 with ⟨_, r, lk, b, _⟩ | ⟨_, x, al, lk, dt, id, b, _⟩
      · rw [b] at ha; simp [RCur.act] at ha
      · simp [hes] at b
    · intro s e; simp only [e] at hu
      obtain ⟨K, lk, ids, cn, e1, e2, _⟩ := hu
      rw [hF] at e1; cases e1; simp [hes] at e2
  constructor
  · intro g G' hG'; obtain ⟨_, G, a, _⟩ := hR g G' hG'; rw [hnx]; exact h.frN g G a
  · rw [hnx]; exact fun z n hz => h.tabN z n ((ht z n).1 hz).1
  · exact kp
  · exact ks
  · intro g G' hG' x kd al lk dt id pk he
    obtain ⟨hgf, G, hG, A⟩ := hR g G' hG'
    rw [A.e] at he
    have hno := h.nmd g G hG _ _ _ _ _ _ _ he
    refine hno.keep A.s ?_ ?_ ?_
    · intro n hn
      refine ⟨(ht id n).2 ⟨hn, fun hp => ?_⟩, ck n ⟨_, hn⟩⟩
      obtain ⟨m, m1, m2, _⟩ := hno
      exact hgf (m2.symm.trans ((h.pidN hF hp).2 m m1).1)
    · intro k K lk _ hK hq
      have hkf : k ≠ f := by rintro rfl; rw [hF] at hK; cases hK; rw [hq] at ha; simp [RCur.act] at ha
      obtain ⟨K', hK', B⟩ := hL k K hkf hK
      refine ⟨K', hK', B.s.up, ?_⟩
      rcases B.c with ⟨_, c⟩ | ⟨c, _⟩
      · exact c
      · obtain ⟨G2, r, lk2, a1, a2⟩ := hup k c; rw [hK] at a1; cases a1; rw [hq] at a2; cases a2
    · intro k s K lk ids cn hu hK hs hi
      have hkf : k ≠ f := by rintro rfl; exact (nup g G hG).2 s hu
      obtain ⟨K', hK', B⟩ := hL k K hkf hK
      exact ⟨K', lk, ids, cn, hK', by rw [B.e]; exact hs, hi⟩
  · intro g G' hG'
    obtain ⟨hgf, G, hG, A⟩ := hR g G' hG'
    refine (h.up g G hG).keep A.s ?_ (by omega) ?_ ?_ ?_
    · rcases A.c with ⟨_, c⟩ | ⟨c, d⟩
      · rw [c]
      · obtain ⟨G2, r, lk2, a1, a2⟩ := hup g c; rw [hG] at a1; cases a1; rw [act_parked d, a2]; rfl
    · intro P _ n hn; have := (ht P n).1 hn; exact ⟨this.1, ck n ⟨P, this.1⟩⟩
    · intro k K hu hK
      have hkf : k ≠ f := by rintro rfl; exact (nup g G hG).1 hu
      obtain ⟨K', hK', B⟩ := hL k K hkf hK
      refine ⟨K', hK', B.s.anc, ?_, fun x al lk dt id e => ⟨dt, by rw [B.e]; exact e⟩⟩
      intro r lk e
      rcases B.c with ⟨_, c⟩ | ⟨c, _⟩
      · rw [c, e]
      · obtain ⟨G2, r, lk2, a1, a2⟩ := hup k c; rw [hK] at a1; cases a1; rw [a2] at e; cases e; exact absurd rfl hgf
    · intro k s K lk ids cn hu hK hs
      have hkf : k ≠ f := by rintro rfl; exact (nup g G hG).2 s hu
      obtain ⟨K', hK', B⟩ := hL k K hkf hK
      exact ⟨K', lk, ids, cn, hK', B.s.anc, by rw [B.e]; exact hs⟩
  · intro g G' hG' k r lk e
    obtain ⟨hgf, G, hG, A⟩ := hR g G' hG'
    rcases A.c with ⟨c1, c⟩ | ⟨_, c⟩
    · rw [c] at e
      obtain ⟨H, a, b, c', d⟩ := h.wait g G hG k r lk e
      have hkf : k ≠ f := by rintro rfl; rw [hF] at a; cases a; exact c1 b
      obtain ⟨K', hK', B⟩ := hL k H hkf a
      refine ⟨K', hK', by rw [B.s.up, b], ?_, by rw [A.e]; exact d⟩
      rcases B.c with ⟨_, c⟩ | ⟨_, c⟩
      · rw [c, c']
      · exact act_parked c
    · rw [e] at c; simp [RCur.act] at c
  · intro g G' hG' s lk ids cn he
    obtain ⟨hgf, G, hG, A⟩ := hR g G' hG'
    rw [A.e] at he
    have hso := h.scp g G hG _ _ _ _ he
    refine (show ScpOk st g G s lk ids from hso).keep A.s (none' s hso.1) ?_ ?_
    · intro P hP n hn
      refine ⟨(ht P n).2 ⟨hn, fun hp => ?_⟩, ck n ⟨_, hn⟩⟩
      obtain ⟨m, m1, _, m3, _⟩ := hso.2 P hP
      have := ((h.pidN hF hp).2 m m1).2.1
      rw [m3] at this; injection this with this _
      rw [this, hF] at hso; cases hso.1
    · intro P _ n _ H' hH'
      obtain ⟨_, H, a, B⟩ := hR _ H' hH'
      exact ⟨H, a, B.s.up⟩
  · rw [hnx]; exact fun z n hz => h.hmN z n ((ht z n).1 hz).1
  · exact fun z n hz => h.alne z n ((ht z n).1 hz).1
  · intro z n hz
    obtain ⟨hz, hnp⟩ := (ht z n).1 hz
    obtain ⟨g, G, hG, hh⟩ := h.hold z n hz
    have hgf : g ≠ f := by
      rintro rfl; rw [hF] at hG; cases hG
      rcases hh with a | ⟨_, _, _, _, _, _, a, _⟩ | ⟨_, _, _, _, a, _⟩
      · exact hnp a
      · simp [hes] at a
      · simp [hes] at a
    obtain ⟨G', hG', A⟩ := hL g G hgf hG
    exact ⟨g, G', hG', by unfold Held at *; rw [A.e, A.s.pids]; exact hh⟩
  · intro g G' hG'; obtain ⟨_, G, hG, A⟩ := hR g G' hG'; rw [A.e]; exact h.nms g G hG
  · intro g G' hG'; obtain ⟨_, G, hG, A⟩ := hR g G' hG'; rw [A.e]; exact h.ord g G hG
  · intro g G' hG'; obtain ⟨_, G, hG, A⟩ := hR g G' hG'; rw [A.e, hnx]; exact h.eidN g G hG

/-- a `scope` ends: no task of it is left -/
theorem SInv.endScp {st st'} (h : SInv st) {f F c s lk ids cn es} (hF : st.fr f = some F) (ha : F.cur.act = true) (hc : c.act = true)
    (hes : F.ents = .scp s lk ids cn :: es) (hno : ∀ g G k, st.fr g = some G → G.up ≠ .task k s)
    (hfr : st'.fr = upd st.fr f (some { F with cur := c, ents := es }))
    (htab : st'.tab = fun z => if z ∈ ids then none else st.tab z) (hnx : st'.nx = st.nx) : SInv st' := by
  have ht : ∀ z n, st'.tab z = some n ↔ st.tab z = some n ∧ z ∉ ids := by
    intro z n; rw [htab]; simp only; split <;> simp_all
  have hsc := h.scp f F hF s lk ids cn (by simp [hes])
  -- the frames of the captures are gone
  have hdead : ∀ P ∈ ids, ∀ n, st.tab P = some n → st.fr n.hm = none ∧ n.fs = s :: f :: F.anc := by
    intro P hP n hn
    obtain ⟨m, m1, m2, m3, m4⟩ := hsc.2 P hP
    rw [hn] at m1; cases m1
    refine ⟨?_, m3⟩
    cases e : st.fr n.hm with
    | none => rfl
    | some H => exact absurd (m4 H e) (hno _ H f e)
  have hD : ∀ z n, st.tab z = some n → ∀ y ∈ n.ch, y ∉ ids := by
    intro z n hz y hy hp
    obtain ⟨_, ny, hny, _, _, c, nc, _, h2, h3, _⟩ := h.chain z n hz y hy
    have hd := (hdead y hp ny hny).1
    -- whoever holds the child lives in a frame that is alive
    have key : ∀ g lk, Link st g lk nc → st.fr g = none := by
      rintro g lk ⟨y', ch, ny', pre, a1, a2, a3, _⟩
      rw [h3] at a1; cases a1; rw [hny] at a2; cases a2; rw [← a3]; exact hd
    obtain ⟨g, G, hG, hh⟩ := h.hold c nc h2
    rcases hh with a | ⟨x, kd, al, lk, dt, pk, a, b⟩ | ⟨s', lk, ids', cn, a, b⟩
    · have hu := h.up g G hG
      unfold UpOk at hu
      split at hu
      · simp [hu.2.1] at a
      · obtain ⟨K, e1, _, _, _, e5⟩ := hu
        rcases e5 with ⟨_, r, lk, _, q⟩ | ⟨_, x, al, lk, dt, id, _, q⟩
        · have := key _ _ (q c a nc h2); rw [e1] at this; cases this
        · have := key _ _ (q c a nc h2); rw [e1] at this; cases this
      · obtain ⟨_, _, _, _, _, _, _, _, e, _⟩ := hu; simp [e] at a
    · obtain ⟨m, m1, m2, m3, m4, m5⟩ := h.nmd g G hG _ _ _ _ _ _ _ a
      rw [h2] at m1; cases m1
      cases kd
      · simp [h3] at m5
      · have := key _ _ m5.2.1; rw [hG] at this; cases this
      · obtain ⟨_, k, K, lk', _, q2, _, _, q5⟩ := m5
        have := key _ _ q5; rw [q2] at this; cases this
      · exact b rfl
    · obtain ⟨m, m1, m2, _⟩ := (h.scp g G hG _ _ _ _ a).2 c b
      rw [h2] at m1; cases m1
      have := key _ _ m2; rw [hG] at this; cases this
  obtain ⟨ck, kp, ks⟩ := h.killT (· ∈ ids) (fun z n => (ht z n).1) (fun z n a b => (ht z n).2 ⟨a, b⟩) hD
  have sF : SameF F { F with cur := c, ents := es } := ⟨rfl, rfl, rfl⟩
  have frf : st'.fr f = some { F with cur := c, ents := es } := by rw [hfr, upd_same]
  have fro : ∀ g G, g ≠ f → st.fr g = some G → st'.fr g = some G := fun g G e hG => by rw [hfr, upd_ne _ _ _ e]; exact hG
  have none' : ∀ s, st.fr s = none → st'.fr s = none := by
    intro s hs; rw [hfr, upd_ne]; exact hs; rintro rfl; rw [hF] at hs; cases hs
  have sub : ∀ e ∈ es, e ∈ F.ents := by rw [hes]; exact fun e he => List.mem_cons_of_mem _ he
  have eg : ∀ e ∈ F.ents, (∀ i, e.eid = some i → i ≠ s) → e ∈ es := by
    intro e he hi; rw [hes] at he
    rcases List.mem_cons.1 he with e' | he
    · subst e'; exact absurd rfl (hi s rfl)
    · exact he
  have onm : ∀ x kd al lk dt id pk, .nam x kd al lk dt id pk ∈ F.ents → .nam x kd al lk dt id pk ∈ es := by
    intro x kd al lk dt id pk he; rw [hes] at he; simpa using he
  have oscp : ∀ g G s' lk' ids' cn', st.fr g = some G → (∃ k K, st.fr k = some K ∧ K.up = .task g s') → .scp s' lk' ids' cn' ∈ G.ents →
      ∃ G', st'.fr g = some G' ∧ G'.anc = G.anc ∧ .scp s' lk' ids' cn' ∈ G'.ents := by
    intro g G s' lk' ids' cn' hG ⟨k, K, hK, hu⟩ he
    by_cases e : g = f
    · subst e; rw [hF] at hG; cases hG
      refine ⟨_, frf, rfl, eg _ he ?_⟩
      intro i hi; simp only [REnt.eid, Option.some.injEq] at hi
      rintro rfl; subst hi; exact hno k K g hK hu
    · exact ⟨G, fro g G e hG, rfl, he⟩
  have keepN : ∀ g G G', st.fr g = some G → SameF G G' → (∀ e ∈ G'.ents, e ∈ G.ents) →
      ∀ x' kd' al' lk' dt' id' pk', .nam x' kd' al' lk' dt' id' pk' ∈ G'.ents → NamOk st' g G' x' kd' al' lk' id' pk' := by
    intro g G G' hG u hs x' kd' al' lk' dt' id' pk' he'
    have hno := h.nmd g G hG _ _ _ _ _ _ _ (hs _ he')
    refine hno.keep u ?_ ?_ ?_
    · intro m hm
      refine ⟨(ht _ m).2 ⟨hm, fun hp => ?_⟩, ck m ⟨_, hm⟩⟩
      obtain ⟨m', m1, m2, _⟩ := hno
      have := (hdead _ hp m' m1).1; rw [m2, hG] at this; cases this
    · intro k K lk _ hK hp
      by_cases e : k = f
      · subst e; rw [hF] at hK; cases hK; rw [hp] at ha; simp [RCur.act] at ha
      · exact ⟨K, fro k K e hK, rfl, rfl⟩
    · intro k s' K lk ids cn hu hK hs hi
      obtain ⟨K', a, _, b⟩ := oscp k K s' lk ids cn hK ⟨g, G, hG, hu⟩ hs
      exact ⟨K', lk, ids, cn, a, b, hi⟩
  have keepU : ∀ g G G', st.fr g = some G → SameF G G' → G'.cur.isParked = G.cur.isParked → UpOk st' g G' := by
    intro g G G' hG u hq
    refine (h.up g G hG).keep u hq (by omega) ?_ ?_ ?_
    · intro P _ m hm; have := (ht P m).1 hm; exact ⟨this.1, ck m ⟨P, this.1⟩⟩
    · intro k K _ hK
      by_cases e : k = f
      · subst e; rw [hF] at hK; cases hK
        exact ⟨_, frf, rfl, fun r lk e => (by rw [e] at ha; simp [RCur.act] at ha), fun x' al' lk' dt' id' he' => ⟨dt', onm _ _ _ _ _ _ _ he'⟩⟩
      · exact ⟨K, fro k K e hK, rfl, fun _ _ e => e, fun _ _ _ dt _ e => ⟨dt, e⟩⟩
    · intro k s' K lk ids cn hu hK hs
      obtain ⟨K', a, b, c⟩ := oscp k K s' lk ids cn hK ⟨g, G, hG, hu⟩ hs
      exact ⟨K', lk, ids, cn, a, b, c⟩
  have keepS : ∀ g G G', st.fr g = some G → SameF G G' → (∀ e ∈ G'.ents, e ∈ G.ents) → (g = f → G'.ents = es) →
      ∀ s lk ids cn, .scp s lk ids cn ∈ G'.ents → ScpOk st' g G' s lk ids := by
    intro g G G' hG u hs hq s2 lk2 ids2 cn2 he'
    have hso := h.scp g G hG _ _ _ _ (hs _ he')
    refine (show ScpOk st g G s2 lk2 ids2 from hso).keep u (none' s2 hso.1) ?_ ?_
    · intro P hP m hm
      refine ⟨(ht P m).2 ⟨hm, fun hp => ?_⟩, ck m ⟨P, hm⟩⟩
      obtain ⟨m', m1, _, m3, _⟩ := hso.2 P hP
      rw [hm] at m1; cases m1
      have := (hdead P hp m hm).2
      rw [m3] at this; injection this with t1 t2; injection t2 with t2 _
      subst t1; subst t2
      rw [hq rfl] at he'
      have ho := h.ord g F hF; rw [hes, List.pairwise_cons] at ho
      exact absurd (ho.1 _ he' s2 rfl s2 rfl) (Nat.lt_irrefl _)
    · intro P _ m _ H'
      rw [hfr]; revert H'
      have : ∀ k K, upd st.fr f (some { F with cur := c, ents := es }) k = some K → ∃ H, st.fr k = some H ∧ K.up = H.up :=
        fr_cases ⟨F, hF, rfl⟩ fun g G _ hG => ⟨G, hG, rfl⟩
      exact this _
  constructor
  · rw [hfr, hnx]; exact fr_cases (h.frN f F hF) fun g G _ hG => h.frN g G hG
  · rw [hnx]; exact fun z m hz => h.tabN z m ((ht z m).1 hz).1
  · exact kp
  · exact ks
  · intro g G' hG'; rw [hfr] at hG'; revert g G' hG'
    exact fr_cases (keepN f F _ hF sF sub) fun g G hne hG => keepN g G G hG (.refl G) (fun _ h => h)
  · intro g G' hG'; rw [hfr] at hG'; revert g G' hG'
    exact fr_cases (keepU f F _ hF sF (by simp only; rw [act_parked ha, act_parked hc])) fun g G _ hG => keepU g G G hG (.refl G) rfl
  · intro g G' hG'; rw [hfr] at hG'; revert g G' hG'
    refine fr_cases ?_ ?_
    · intro k r lk e; simp only at e; rw [e] at hc; simp [RCur.act] at hc
    · intro g G hne hG k r lk e
      obtain ⟨H, a, b, c', d⟩ := h.wait g G hG k r lk e
      by_cases e : k = f
      · subst e; rw [hF] at a; cases a; exact ⟨_, frf, b, act_parked hc, d⟩
      · exact ⟨H, fro k H e a, b, c', d⟩
  · intro g G' hG'; rw [hfr] at hG'; revert g G' hG'
    exact fr_cases (keepS f F _ hF sF sub (fun _ => rfl)) fun g G hne hG => keepS g G G hG (.refl G) (fun _ h => h) (fun e => absurd e hne)
  · rw [hnx]; exact fun z m hz => h.hmN z m ((ht z m).1 hz).1
  · exact fun z m hz => h.alne z m ((ht z m).1 hz).1
  · intro z m hz
    obtain ⟨hz, hne⟩ := (ht z m).1 hz
    obtain ⟨g, G, hG, hh⟩ := h.hold z m hz
    by_cases e : g = f
    · subst e; rw [hF] at hG; cases hG
      refine ⟨g, _, frf, ?_⟩
      rcases hh with a | ⟨x', kd', al', lk', dt', pk', a, b⟩ | ⟨s', lk', ids', cn', a, b⟩
      · exact .inl a
      · exact .inr (.inl ⟨x', kd', al', lk', dt', pk', onm _ _ _ _ _ _ _ a, b⟩)
      · refine .inr (.inr ⟨s', lk', ids', cn', ?_, b⟩)
        rw [hes] at a
        rcases List.mem_cons.1 a with e | a
        · cases e; exact absurd b hne
        · exact a
    · exact ⟨g, G, fro g G e hG, hh⟩
  · rw [hfr]; refine fr_cases ?_ fun g G _ hG => h.nms g G hG
    have := h.nms f F hF; rw [hes] at this; exact (List.pairwise_cons.1 this).2
  · rw [hfr]; refine fr_cases ?_ fun g G _ hG => h.ord g G hG
    have := h.ord f F hF; rw [hes] at this; exact (List.pairwise_cons.1 this).2
  · rw [hfr, hnx]; exact fr_cases (fun e he => h.eidN f F hF e (sub e he)) fun g G _ hG => h.eidN g G hG

theorem isNam_iff {x : Var} {e : REnt} : e.isNam x = true ↔ ∃ kd al lk dt id pk, e = .nam x kd al lk dt id pk := by
  cases e <;> simp [REnt.isNam]
  exact eq_comm

theorem look_mem {es : List REnt} {x i} (h : look es x = some i) : ∃ kd al lk dt pk, .nam x kd al lk dt i pk ∈ es := by
  obtain ⟨e, he, h1⟩ := List.exists_of_findSome?_eq_some h
  split at h1
  · split at h1
    · rename_i hx; cases h1; subst hx; exact ⟨_, _, _, _, _, he⟩
    · cases h1
  · cases h1
theorem look_of {es : List REnt} (hn : es.Pairwise NmDist) {x kd al lk dt i pk} (h : .nam x kd al lk dt i pk ∈ es) : look es x = some i := by
  cases e : look es x with
  | none =>
    have := List.findSome?_eq_none_iff.1 e _ h
    simp at this
  | some j =>
    obtain ⟨kd', al', lk', dt', pk', h'⟩ := look_mem e
    have := mem_dis hn h h' x (by simp [REnt.isNam]) (by simp [REnt.isNam])
    simp only [REnt.nam.injEq] at this; rw [this.2.2.2.2.2.1]

/-- the run-time reading of `OkArgs` -/
structure RArgs (st : State) (f : Nat) (F : Frame) (args : List Arg) : Prop where
  ok : ∀ A ∈ args, ∃ y ny, look F.ents A.y = some y ∧ st.tab y = some ny ∧ ny.hm = f ∧ ny.nm = A.y ∧ Cov ny.al (A.p, A.m) ∧
      ∀ e ∈ F.ents, ∀ l ∈ e.lks, l.1 = ny.nm → ¬ Clash (A.p, A.m) l.2
  dis : args.Pairwise fun a b => a.y = b.y → ¬ Clash (a.p, a.m) (b.p, b.m)

theorem addArgs_old {st es hm fs args z} (h : z < st.nx) : addArgs st es hm fs args z = st.tab z := by
  unfold addArgs; rw [if_neg (by omega)]

theorem addArgs_new {st f F hm fs args} (h : SInv st) (hr : RArgs st f F args) {z n} (hz : addArgs st F.ents hm fs args z = some n) :
    (z < st.nx ∧ st.tab z = some n) ∨ ∃ i A y ny, z = st.nx + 1 + i ∧ args[i]? = some A ∧ A ∈ args ∧ st.tab y = some ny ∧ ny.hm = f ∧ ny.nm = A.y ∧
      Cov ny.al (A.p, A.m) ∧ (∀ e ∈ F.ents, ∀ l ∈ e.lks, l.1 = ny.nm → ¬ Clash (A.p, A.m) l.2) ∧ n = kid y ny A.p A.m hm A.a fs := by
  unfold addArgs at hz
  split at hz
  · rename_i hr'
    right
    cases e : args[z - (st.nx + 1)]? with
    | none => simp [e] at hz
    | some A =>
      have hA := List.mem_of_getElem? e
      obtain ⟨y, ny, a, b, c, d, e1, e2⟩ := hr.ok A hA
      simp [e, a, b] at hz
      exact ⟨z - (st.nx + 1), A, y, ny, by omega, e, hA, b, c, d, e1, e2, hz.symm⟩
  · exact .inl ⟨h.tabN z n hz, hz⟩

theorem addArgs_get {st f F hm fs args} (hr : RArgs st f F args) {i A} (hi : args[i]? = some A) :
    ∃ y ny, st.tab y = some ny ∧ ny.hm = f ∧ ny.nm = A.y ∧ addArgs st F.ents hm fs args (st.nx + 1 + i) = some (kid y ny A.p A.m hm A.a fs) := by
  have hA := List.mem_of_getElem? hi
  obtain ⟨y, ny, a, b, c, d, _, _⟩ := hr.ok A hA
  have hl : i < args.length := by
    rw [List.getElem?_eq_some_iff] at hi; exact hi.1
  refine ⟨y, ny, b, c, d, ?_⟩
  unfold addArgs
  rw [if_pos (by omega), show st.nx + 1 + i - (st.nx + 1) = i by omega]
  simp [hi, a, b]

theorem mem_pidsOf {n args P} : P ∈ pidsOf n args ↔ ∃ i A, P = n + i ∧ args[i]? = some A := by
  simp only [pidsOf, List.mem_map, Prod.exists]
  constructor
  · rintro ⟨A, j, h, rfl⟩
    obtain ⟨h1, h2⟩ := List.mk_mem_zipIdx_iff_le_and_getElem?_sub.1 h
    exact ⟨j - n, A, by omega, h2⟩
  · rintro ⟨i, A, rfl, h⟩
    exact ⟨A, n + i, List.mk_mem_zipIdx_iff_le_and_getElem?_sub.2 ⟨by omega, by rw [show n + i - n = i by omega]; exact h⟩, rfl⟩
theorem mem_rpents {n args x kd al lk dt id pk} (h : REnt.nam x kd al lk dt id pk ∈ rpents n args) :
    ∃ i A, id = n + i ∧ args[i]? = some A ∧ x = A.a ∧ kd = .par ∧ al = [([], A.m)] ∧ lk = [] ∧ dt = none ∧ pk = none := by
  simp only [rpents, List.mem_map, Prod.exists] at h
  obtain ⟨A, j, h, e⟩ := h
  obtain ⟨h1, h2⟩ := List.mk_mem_zipIdx_iff_le_and_getElem?_sub.1 h
  simp only [REnt.nam.injEq] at e
  obtain ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩ := e
  exact ⟨j - n, A, by omega, h2, rfl, rfl, rfl, rfl, rfl, rfl⟩
theorem rpents_nam {n args e} (h : e ∈ rpents n args) : ∃ x kd al lk dt id, e = .nam x kd al lk dt id none := by
  simp only [rpents, List.mem_map, Prod.exists] at h
  obtain ⟨A, j, h, e⟩ := h; exact ⟨_, _, _, _, _, _, e.symm⟩

theorem rpents_nodup {args : List Arg} (h : args.Pairwise fun a b => a.a ≠ b.a) : ∀ n, (rpents n args).Pairwise NmDist := by
  induction args with
  | nil => intro n; simp [rpents]
  | cons A as ih =>
    intro n
    rw [List.pairwise_cons] at h
    simp only [rpents, List.zipIdx_cons, List.map_cons, List.pairwise_cons]
    refine ⟨?_, ih h.2 (n + 1)⟩
    intro e he
    obtain ⟨x, kd, al, lk, dt, id, rfl⟩ := rpents_nam he
    obtain ⟨i, B, _, hB, rfl, _⟩ := mem_rpents he
    have := h.1 B (List.mem_of_getElem? hB)
    intro x hx; simp only [REnt.isNam, beq_iff_eq] at hx ⊢; subst hx; simpa using this

/-- a new frame: a call, a task, a detached task -/
theorem SInv.launch {st st'} (h : SInv st) {f F F' args fs H} (hF : st.fr f = some F) (ha : F.cur.act = true)
    (hr : RArgs st f F args) (hnm : args.Pairwise fun a b => a.a ≠ b.a)
    (hfr : st'.fr = upd (upd st.fr f (some F')) st.nx (some H)) (htab : st'.tab = addArgs st F.ents st.nx fs args)
    (hnx : st'.nx = st.nx + args.length + 1)
    (hs : SameF F F') (hq : F'.cur.isParked = false)
    (hnam : ∀ x kd al lk dt id pk, .nam x kd al lk dt id pk ∈ F'.ents ↔ .nam x kd al lk dt id pk ∈ F.ents)
    (hord : F'.ents.Pairwise NmDist ∧ F'.ents.Pairwise IdGt ∧ ∀ e ∈ F'.ents, ∀ i, e.eid = some i → ∃ e' ∈ F.ents, e'.eid = some i)
    (hH : H.ents = rpents (st.nx + 1) args) (hHc : H.cur.act = true)
    (hsc : ∀ s lk ids cn, .scp s lk ids cn ∈ F.ents → ∃ lk' ids' cn', .scp s lk' ids' cn' ∈ F'.ents ∧ ∀ i ∈ ids, i ∈ ids')
    (hcase :
      (H.up = .call f ∧ H.anc = f :: F.anc ∧ fs = st.nx :: f :: F.anc ∧ H.pids = pidsOf (st.nx + 1) args ∧ F'.ents = F.ents ∧
        ∃ r, F'.cur = .wait st.nx r (argLk args)) ∨
      (∃ s lk ids cn l' , H.up = .task f s ∧ H.anc = s :: f :: F.anc ∧ fs = s :: f :: F.anc ∧ H.pids = [] ∧ F'.cur.act = true ∧
        .scp s lk ids cn ∈ F.ents ∧ .scp s l' (ids ++ pidsOf (st.nx + 1) args) cn ∈ F'.ents ∧ (∀ l ∈ lk, l ∈ l') ∧ (∀ l ∈ argLk args, l ∈ l') ∧
        ∀ s₂ lk₂ ids₂ cn₂, .scp s₂ lk₂ ids₂ cn₂ ∈ F'.ents → .scp s₂ lk₂ ids₂ cn₂ ∈ F.ents ∨ (s₂ = s ∧ lk₂ = l' ∧ ids₂ = ids ++ pidsOf (st.nx + 1) args)) ∨
      (H.up = .root ∧ H.anc = [] ∧ args = [] ∧ H.pids = [] ∧ F'.cur.act = true ∧ F'.ents = F.ents)) : SInv st' := by
  have hlt := h.frN f F hF
  have hnf : ∀ g G, st.fr g = some G → g ≠ st.nx := fun g G hG => Nat.ne_of_lt (h.frN g G hG)
  have ht : ∀ z, z < st.nx → st'.tab z = st.tab z := fun z hz => by rw [htab]; exact addArgs_old hz
  have ext : ∀ z m, st.tab z = some m → st'.tab z = some m := fun z m hz => by rw [ht z (h.tabN z m hz)]; exact hz
  have new := fun {z n} (hz : st'.tab z = some n) => addArgs_new h hr (htab ▸ hz)
  have gF : Grow F F' := ⟨hs, by rw [hq, act_parked ha], by simp [ha], fun x kd al lk dt id pk he => (hnam ..).2 he, hsc⟩
  have frf : st'.fr f = some F' := by rw [hfr, upd_ne _ _ _ (Nat.ne_of_lt hlt), upd_same]
  have frn : st'.fr st.nx = some H := by rw [hfr, upd_same]
  have fro : ∀ g G, g ≠ f → st.fr g = some G → st'.fr g = some G := fun g G e hG => by rw [hfr, upd_ne _ _ _ (hnf g G hG), upd_ne _ _ _ e]; exact hG
  have cs : ∀ {P : Nat → Frame → Prop}, P st.nx H → P f F' → (∀ g G, g ≠ f → st.fr g = some G → P g G) → ∀ g G, st'.fr g = some G → P g G := by
    intro P a b c; rw [hfr]
    refine fr_cases a fun g G hne hG => ?_
    by_cases e : g = f
    · subst e; rw [upd_same] at hG; cases hG; exact b
    · rw [upd_ne _ _ _ e] at hG; exact c g G e hG
  have hR : ∀ g G, st.fr g = some G → ∃ G', st'.fr g = some G' ∧ Grow G G' := by
    intro g G hG
    by_cases e : g = f
    · subst e; rw [hF] at hG; cases hG; exact ⟨F', frf, gF⟩
    · exact ⟨G, fro g G e hG, .refl G⟩
  have hb : ∀ g G', st'.fr g = some G' → g < st.nx → ∃ G, st.fr g = some G ∧ G'.up = G.up :=
    cs (fun e => absurd e (Nat.lt_irrefl _)) (fun _ => ⟨F, hF, hs.up⟩) fun g G _ hG _ => ⟨G, hG, rfl⟩
  have old := fun {g G G'} => h.old (by omega) ht hR hb (g := g) (G := G) (G' := G')
  have none' : ∀ s, st.fr s = none → s < st.nx → st'.fr s = none := by
    intro s hs hl; rw [hfr, upd_ne _ _ _ (Nat.ne_of_lt hl), upd_ne]; exact hs; rintro rfl; rw [hF] at hs; cases hs
  -- the borrow for one argument
  have kl : ∀ A ∈ args, ∀ y ny, st.tab y = some ny → ny.hm = f → ny.nm = A.y → ∀ lk, (∀ l ∈ argLk args, l ∈ lk) → Link st' f lk (kid y ny A.p A.m st.nx A.a fs) := by
    intro A hA y ny h1 h2 h3 lk h4
    refine ⟨y, ny.ch, ny, A.p, rfl, ext _ _ h1, h2, rfl, ?_⟩
    simp only [kid, List.mem_singleton, forall_eq, List.append_nil]
    exact h4 _ (by simp only [argLk, List.mem_map]; exact ⟨A, hA, by rw [h3]⟩)
  have pid : ∀ P ∈ pidsOf (st.nx + 1) args, st.nx < P ∧ P < st.nx + args.length + 1 ∧ ∃ A ∈ args, ∃ y ny, st.tab y = some ny ∧ ny.hm = f ∧ ny.nm = A.y ∧
      st'.tab P = some (kid y ny A.p A.m st.nx A.a fs) := by
    intro P hP
    obtain ⟨i, A, rfl, hi⟩ := mem_pidsOf.1 hP
    obtain ⟨y, ny, a, b, c, d⟩ := addArgs_get (hm := st.nx) (fs := fs) hr hi
    have hl : i < args.length := by rw [List.getElem?_eq_some_iff] at hi; exact hi.1
    exact ⟨by omega, by omega, A, List.mem_of_getElem? hi, y, ny, a, b, c, by rw [htab]; exact d⟩
  constructor
  · rw [hnx]; exact cs (by omega) (by omega) fun g G _ hG => by have := h.frN g G hG; omega
  · intro z n hz; rw [hnx]
    rcases new hz with ⟨a, _⟩ | ⟨i, A, y, ny, rfl, hi, _⟩
    · omega
    · have hl : i < args.length := by rw [List.getElem?_eq_some_iff] at hi; exact hi.1
      omega
  · intro z n hz
    rcases new hz with ⟨a, b⟩ | ⟨i, A, y, ny, rfl, hi, hA, h1, h2, h3, h4, h5, rfl⟩
    · rcases h.par z n b with a | ⟨y, ny, a, b, c, d⟩
      · exact .inl a
      · exact .inr ⟨y, ny, a, b, ext _ _ c, d⟩
    · exact .inr ⟨y, ny, rfl, by have := h.tabN y ny h1; omega, ext _ _ h1, (h.newright hF ha h1 h2 h4 h5).1⟩
  · intro a na b nb hna hnb hab h1 h2
    rcases new hna with ⟨a1, a2⟩ | ⟨i, A, y, ny, rfl, hi, hA, p1, p2, p3, p4, p5, rfl⟩ <;>
      rcases new hnb with ⟨b1, b2⟩ | ⟨j, B, y', ny', rfl, hj, hB, q1, q2, q3, q4, q5, rfl⟩
    · exact h.sep a na b nb a2 b2 hab h1 h2
    · simp only [kid, List.mem_cons, not_or] at h2
      exact ((h.newright hF ha q1 q2 q4 q5).2 a na a2 h2.1 h2.2).symm
    · simp only [kid, List.mem_cons, not_or] at h1
      exact (h.newright hF ha p1 p2 p4 p5).2 b nb b2 h1.1 h1.2
    · have hij : i ≠ j := by omega
      by_cases e : y = y'
      · subst e
        rw [p1] at q1; cases q1
        have hcl : ¬ Clash (A.p, A.m) (B.p, B.m) := by
          have hd := List.pairwise_iff_getElem.1 hr.dis
          obtain ⟨li, ei⟩ := List.getElem?_eq_some_iff.1 hi
          obtain ⟨lj, ej⟩ := List.getElem?_eq_some_iff.1 hj
          rcases Nat.lt_or_gt_of_ne hij with hl | hl
          · have := hd i j li lj hl; rw [ei, ej] at this; exact this (by rw [← p3, q3])
          · have := hd j i lj li hl; rw [ei, ej] at this; exact fun c => this (by rw [← p3, q3]) c.symm
        intro _ r hr' s hs' c
        simp only [kid, List.mem_singleton] at hr' hs'
        subst hr'; subst hs'
        apply hcl
        unfold Clash at *
        simp only [kid, List.append_nil, List.prefix_append_right_inj] at c
        exact c
      · by_cases e' : y' ∈ ny.ch
        · have h6 := (h.chain y ny p1 y' e').1
          have h7 : y ∉ ny'.ch := fun h7 => by have := (h.chain y' ny' q1 y h7).1; omega
          exact (NC.sub (h.newright hF ha p1 p2 p4 p5 (hm' := st.nx) (nm' := A.a) (fs' := fs)).1
            ((h.newright hF ha q1 q2 q4 q5).2 y ny p1 e h7).symm)
        · exact (NC.sub (h.newright hF ha q1 q2 q4 q5 (hm' := st.nx) (nm' := B.a) (fs' := fs)).1
            ((h.newright hF ha p1 p2 p4 p5).2 y' ny' q1 (Ne.symm e) e').symm).symm
  · refine cs ?_ ?_ fun g G _ hG => (old hG (.refl G)).1
    · intro x kd al lk dt id pk he
      rw [hH] at he
      obtain ⟨i, A, rfl, hi, rfl, rfl, rfl, rfl, rfl, rfl⟩ := mem_rpents he
      have hP : st.nx + 1 + i ∈ pidsOf (st.nx + 1) args := mem_pidsOf.2 ⟨i, A, rfl, hi⟩
      obtain ⟨y, ny, a, b, c, d⟩ := addArgs_get (hm := st.nx) (fs := fs) hr hi
      refine ⟨_, by rw [htab]; exact d, rfl, rfl, rfl, rfl, rfl, ?_, ?_⟩
      · rintro ⟨g, hg⟩
        rcases hcase with ⟨_, _, _, e, _⟩ | ⟨s, _, _, _, _, e, _⟩ | ⟨e, _⟩
        · rw [e]; exact hP
        · rw [e] at hg; cases hg
        · rw [e] at hg; cases hg
      · intro g s hg
        rcases hcase with ⟨e, _⟩ | ⟨s', lk, ids, cn, l', e, e1, e2, e3, e4, e5, e6, _⟩ | ⟨e, _⟩
        · rw [e] at hg; cases hg
        · rw [e] at hg; cases hg
          exact ⟨by rw [e1]; exact e2, F', _, _, _, frf, e6, by simp [hP]⟩
        · rw [e] at hg; cases hg
    · intro x kd al lk dt id pk he
      exact (old hF gF).1 x kd al lk dt id pk ((hnam ..).1 he)
  · refine cs ?_ (old hF gF).2.1 fun g G _ hG => (old hG (.refl G)).2.1
    unfold UpOk
    rcases hcase with ⟨e, e1, e2, e3, e4, r, e5⟩ | ⟨s', lk, ids, cn, l', e, e1, e2, e3, e4, e5, e6, _⟩ | ⟨e, e1, e2, e3, _⟩
    · rw [e]; simp only [e1, e3]
      refine ⟨F', frf, by rw [hs.anc], hlt, ?_, .inl ⟨act_parked hHc, r, _, e5, ?_⟩⟩
      · intro P hP
        obtain ⟨a, b, A, hA, y, ny, c1, c2, c3, c4⟩ := pid P hP
        refine ⟨a, by omega, fun n hn => ?_⟩
        rw [c4] at hn; cases hn
        exact ⟨rfl, e2⟩
      · intro P hP n hn
        obtain ⟨a, b, A, hA, y, ny, c1, c2, c3, c4⟩ := pid P hP
        rw [c4] at hn; cases hn
        exact kl A hA y ny c1 c2 c3 _ fun _ h => h
    · rw [e]; simp only [e1, e3]
      exact ⟨F', _, _, _, frf, e6, by rw [hs.anc], hlt, trivial, act_parked hHc⟩
    · rw [e]; simp only [e1, e3]; exact ⟨trivial, trivial, act_parked hHc⟩
  · refine cs ?_ ?_ ?_
    · intro k r lk e; rw [e] at hHc; simp [RCur.act] at hHc
    · intro k r lk e
      rcases hcase with ⟨e1, _, _, _, e4, r', e5⟩ | ⟨_, _, _, _, _, _, _, _, _, e4, _⟩ | ⟨_, _, _, _, e4, _⟩
      · rw [e5] at e; cases e
        refine ⟨H, frn, e1, act_parked hHc, fun e he hc => ?_⟩
        rw [e4] at he
        exact absurd (h.eidN f F hF e he _ hc) (Nat.lt_irrefl _)
      · rw [e] at e4; simp [RCur.act] at e4
      · rw [e] at e4; simp [RCur.act] at e4
    · intro g G _ hG k r lk e
      obtain ⟨K, a, b, c, d⟩ := h.wait g G hG k r lk e
      obtain ⟨K', hK', v⟩ := hR _ K a
      exact ⟨K', hK', by rw [v.s.up, b], by rw [v.pk, c], d⟩
  · refine cs ?_ ?_ fun g G _ hG => (old hG (.refl G)).2.2
    · intro s lk ids cn he; rw [hH] at he
      obtain ⟨_, _, _, _, _, _, e⟩ := rpents_nam he; cases e
    · intro s lk ids cn he
      rcases hcase with ⟨_, _, _, _, e4, _⟩ | ⟨s', lk', ids', cn', l', e, e1, e2, e3, e4, e5, e6, e7, e8, e9⟩ | ⟨_, _, _, _, _, e4⟩
      · rw [e4] at he; exact (old hF gF).2.2 s lk ids cn he
      · rcases e9 _ _ _ _ he with he | ⟨rfl, rfl, rfl⟩
        · exact (old hF gF).2.2 s lk ids cn he
        · obtain ⟨o1, o2⟩ := (old hF gF).2.2 _ _ _ _ e5
          refine ⟨o1, fun P hP => ?_⟩
          rcases List.mem_append.1 hP with hP | hP
          · obtain ⟨n, a, ⟨y, ch, ny, pre, b1, b2, b3, b4, b5⟩, c⟩ := o2 P hP
            exact ⟨n, a, ⟨y, ch, ny, pre, b1, b2, b3, b4, fun a ha => e7 _ (b5 a ha)⟩, c⟩
          · obtain ⟨a, b, A, hA, y, ny, c1, c2, c3, c4⟩ := pid P hP
            refine ⟨_, c4, kl A hA y ny c1 c2 c3 _ e8, by rw [hs.anc]; exact e2, ?_⟩
            intro K hK; simp only [kid] at hK; rw [frn] at hK; cases hK; exact e
      · rw [e4] at he; exact (old hF gF).2.2 s lk ids cn he
  · intro z n hz; rw [hnx]
    rcases new hz with ⟨a, b⟩ | ⟨i, A, y, ny, rfl, hi, hA, h1, h2, h3, h4, h5, rfl⟩
    · have := h.hmN z n b; omega
    · simp only [kid]; omega
  · intro z n hz
    rcases new hz with ⟨a, b⟩ | ⟨i, A, y, ny, rfl, hi, hA, h1, h2, h3, h4, h5, rfl⟩
    · exact h.alne z n b
    · simp [kid]
  · intro z n hz
    rcases new hz with ⟨a, b⟩ | ⟨i, A, y, ny, rfl, hi, _⟩
    · obtain ⟨g, G, hG, hh⟩ := h.hold z n b
      obtain ⟨G', hG', v⟩ := hR g G hG
      exact ⟨g, G', hG', v.held hh⟩
    · have hP : st.nx + 1 + i ∈ pidsOf (st.nx + 1) args := mem_pidsOf.2 ⟨i, A, rfl, hi⟩
      rcases hcase with ⟨_, _, _, e, _⟩ | ⟨s', lk', ids', cn', l', e, e1, e2, e3, e4, e5, e6, _⟩ | ⟨_, _, e, _⟩
      · exact ⟨_, H, frn, .inl (by rw [e]; exact hP)⟩
      · exact ⟨f, F', frf, .inr (.inr ⟨_, _, _, _, e6, by simp [hP]⟩)⟩
      · subst e; simp at hi
  · exact cs (by rw [hH]; exact rpents_nodup hnm _) hord.1 fun g G _ hG => h.nms g G hG
  · refine cs ?_ hord.2.1 fun g G _ hG => h.ord g G hG
    rw [hH]; refine List.pairwise_of_forall_mem_list ?_
    intro a ha b _ i hi
    obtain ⟨_, _, _, _, _, _, rfl⟩ := rpents_nam ha; cases hi
  · rw [hnx]; refine cs ?_ ?_ fun g G _ hG e he i hi => by have := h.eidN g G hG e he i hi; omega
    · intro e he i hi; rw [hH] at he
      obtain ⟨_, _, _, _, _, _, rfl⟩ := rpents_nam he; cases hi
    · intro e he i hi
      obtain ⟨e', a, b⟩ := hord.2.2 e he i hi
      have := h.eidN f F hF e' a i b; omega

theorem Cov.trans {al al' : List Rt} {r} (h : Cov al r) (h' : ∀ a ∈ al, Cov al' a) : Cov al' r := by
  obtain ⟨a, h1, h2, h3⟩ := h
  obtain ⟨b, g1, g2, g3⟩ := h' a h1
  exact ⟨b, g1, g2.trans h2, h3.trans g3⟩

theorem park_nam {cl x kd al lk dt id pk} {es : List REnt} (h : .nam x kd al lk dt id pk ∈ es.filterMap (rparkE cl)) :
    ∃ al', .nam x kd al' lk dt id pk ∈ es ∧ ((kd ≠ .par ∧ al = al') ∨ (kd = .par ∧ al = ral cl x ∧ al ≠ [])) := by
  obtain ⟨e, he, h1⟩ := List.mem_filterMap.1 h
  cases e <;> simp only [rparkE] at h1 <;> grind
theorem park_nam' {cl x kd al lk dt id pk} {es : List REnt} (h : .nam x kd al lk dt id pk ∈ es) (hk : kd ≠ .par) :
    .nam x kd al lk dt id pk ∈ es.filterMap (rparkE cl) :=
  List.mem_filterMap.2 ⟨_, h, by simp [rparkE, hk]⟩
theorem park_scp {cl s lk ids cn} {es : List REnt} (h : .scp s lk ids cn ∈ es.filterMap (rparkE cl)) : False := by
  obtain ⟨e, he, h1⟩ := List.mem_filterMap.1 h
  cases e <;> simp only [rparkE] at h1 <;> grind
theorem park_eid {cl} {e e' : REnt} (h : rparkE cl e = some e') : e'.eid = e.eid ∧ ∀ x, e'.isNam x = e.isNam x := by
  cases e <;> simp only [rparkE] at h <;> grind [REnt.eid, REnt.isNam]

/-- `loan`: the frame parks, the caller gets its borrow -/
theorem SInv.loan {st st'} (h : SInv st) {f F y p cl m g G x lk' k lk iy ny c' cx' sh'} (hF : st.fr f = some F) (ha : F.cur.act = true)
    (hup : F.up = .call g) (hG : st.fr g = some G) (hw : ∃ r, G.cur = .wait f r lk)
    (hy : look F.ents y = some iy) (hny : st.tab iy = some ny) (hc' : c' = [(y, (p, m))])
    (hcov : Cov ny.al (p, m)) (hcl : ∀ e ∈ F.ents, ∀ l ∈ e.lks, l.1 = ny.nm → ¬ Clash (p, m) l.2)
    (hns : ∀ s lk ids cn, .scp s lk ids cn ∉ F.ents)
    (hwf : ∀ e ∈ F.ents, ∀ l ∈ e.lks, ∃ kd al lk dt id pk, .nam l.1 kd al lk dt id pk ∈ F.ents.filterMap (rparkE cl) ∧ Cov al l.2)
    (hyc : ∃ kd al lk dt id pk, .nam y kd al lk dt id pk ∈ F.ents.filterMap (rparkE cl) ∧ Cov al (p, m))
    (hpar : ∀ P ∈ F.pids, ∀ n, st.tab P = some n → ∃ al lk dt, .nam n.nm .par al lk dt P none ∈ F.ents)
    (hb : ∀ P ∈ F.pids, ∀ n, st.tab P = some n → (∀ a ∈ ral cl n.nm, Cov n.al a) ∧ Link st g lk' { n with al := ral cl n.nm })
    (hx : ∀ e ∈ G.ents, e.isNam x = false) (hid : ∀ e ∈ G.ents, ∀ i, e.eid = some i → i < f)
    (hfr : st'.fr = upd (upd st.fr f (some { F with cur := .parked c', ents := F.ents.filterMap (rparkE cl), cx := cx', sh := sh' }))
      g (some { G with cur := .run k, ents := .nam x .call [([], m)] lk' none st.nx (some f) :: G.ents }))
    (htab : st'.tab = upd (shrink st F.pids cl) st.nx (some (kid iy ny p m g x (g :: G.anc)))) (hnx : st'.nx = st.nx + 1) : SInv st' := by
  subst hc'
  have hu := h.up f F hF
  unfold UpOk at hu
  simp only [hup] at hu
  obtain ⟨G₁, u1, u2, u3, u4, u5⟩ := hu
  rw [hG] at u1; cases u1
  obtain ⟨r, hw⟩ := hw
  have hgf : g ≠ f := Nat.ne_of_lt u3
  obtain ⟨kd₀, al₀, lk₀, dt₀, pk₀, hy₀⟩ := look_mem hy
  obtain ⟨n₀, n1, n2, n3, n4, -⟩ := h.nmd f F hF _ _ _ _ _ _ _ hy₀
  rw [hny] at n1; cases n1
  -- old nodes, before and after
  have old1 : ∀ z n', st'.tab z = some n' → z ≠ st.nx → ∃ n, st.tab z = some n ∧ n' = { n with al := n'.al } ∧ Sub n' n ∧ (z ∉ F.pids → n' = n) ∧
      (z ∈ F.pids → n'.al = ral cl n.nm ∧ n'.al ≠ []) := by
    intro z n' hz hne
    rw [htab, upd_ne _ _ _ hne] at hz
    simp only [shrink, Option.bind_eq_some_iff] at hz
    obtain ⟨n, a, b⟩ := hz
    by_cases hp : z ∈ F.pids
    · simp only [hp, if_true] at b
      split at b
      · cases b
      · rename_i hne'; cases b
        refine ⟨_, a, rfl, ⟨rfl, fun a' ha' => ?_⟩, fun h => absurd hp h, fun _ => ⟨rfl, hne'⟩⟩
        obtain ⟨b, b1, b2, b3⟩ := (hb z hp _ a).1 a' ha'
        exact ⟨b, b1, (List.prefix_append_right_inj _).2 b2, b3⟩
    · simp only [hp, if_false] at b; cases b
      exact ⟨_, a, rfl, .refl _, fun _ => rfl, fun h => absurd h hp⟩
  have old2 : ∀ z n, st.tab z = some n → z ∉ F.pids → st'.tab z = some n := by
    intro z n hz hp
    rw [htab, upd_ne _ _ _ (Nat.ne_of_lt (h.tabN z n hz))]
    simp [shrink, hz, hp]
  -- anything borrowed through a parameter keeps it alive, and within the clause
  have keep : ∀ z n, st.tab z = some n → ∀ c ch ny, n.ch = c :: ch → st.tab c = some ny → ∃ ny', st'.tab c = some ny' ∧ ny' = { ny with al := ny'.al } ∧ (ny.ch = ch → Sub n ny') := by
    intro z n hz c ch nc hch hc
    by_cases hp : c ∈ F.pids
    · obtain ⟨al, lk, dt, hpe⟩ := hpar c hp nc hc
      have hhm := ((h.pidN hF hp).2 nc hc).1
      have hch' : n.ch = c :: nc.ch := by
        obtain ⟨_, nc', a, _⟩ := h.chain z n hz c (by simp [hch])
        rcases h.par z n hz with a | ⟨y', ny', a, _, b, _⟩
        · simp [hch] at a
        · rw [hch] at a; injection a with a1 a2; subst a1; rw [hc] at b; cases b; rw [hch, a2]
      obtain ⟨e, he, pre, h5, h6⟩ := h.child hF ha hc hhm hz hch'
      have hal : ∀ a ∈ n.al, Cov (ral cl nc.nm) (pre ++ a.1, a.2) ∧ ral cl nc.nm ≠ [] := by
        intro a ha'
        obtain ⟨kd, al1, lk1, dt1, id1, pk1, w1, w2⟩ := hwf e he _ (h6 a ha')
        obtain ⟨al2, w3, w4⟩ := park_nam w1
        have := mem_dis (h.nms f F hF) hpe w3 nc.nm (by simp [REnt.isNam]) (by simp [REnt.isNam])
        simp only [REnt.nam.injEq] at this
        obtain ⟨_, rfl, _⟩ := this
        rcases w4 with ⟨w4, _⟩ | ⟨_, rfl, w5⟩
        · exact absurd rfl w4
        · exact ⟨w2, w5⟩
      have hne : ral cl nc.nm ≠ [] := by
        obtain ⟨a, l, h7⟩ := List.exists_cons_of_ne_nil (h.alne z n hz)
        exact (hal a (by simp [h7])).2
      refine ⟨{ nc with al := ral cl nc.nm }, ?_, rfl, fun _ => ⟨?_, fun a ha' => ?_⟩⟩
      · rw [htab, upd_ne _ _ _ (Nat.ne_of_lt (h.tabN c nc hc))]
        simp [shrink, hc, hp, hne]
      · rcases h.par z n hz with a | ⟨y', ny', a, _, b, q⟩
        · simp [hch] at a
        · rw [hch] at a; injection a with a1 a2; subst a1; rw [hc] at b; cases b; exact q.1
      · obtain ⟨b, b1, b2, b3⟩ := (hal a ha').1
        refine ⟨b, b1, ?_, b3⟩
        simp only [h5, List.append_assoc, List.prefix_append_right_inj]; exact b2
    · refine ⟨nc, old2 c nc hc hp, rfl, fun e => ?_⟩
      rcases h.par z n hz with a | ⟨y', ny', a, _, b, q⟩
      · simp [hch] at a
      · rw [hch] at a; injection a with a1 a2; subst a1; rw [hc] at b; cases b; exact q
  have live : ∀ z n, st.tab z = some n → ∀ y ∈ n.ch, ∀ ny, st.tab y = some ny → ∃ ny', st'.tab y = some ny' ∧ ny' = { ny with al := ny'.al } := by
    intro z n hz y hy ny hny
    obtain ⟨_, ny1, a, _, _, c, nc, _, b1, b2, _⟩ := h.chain z n hz y hy
    rw [hny] at a; cases a
    obtain ⟨ny', q1, q2, _⟩ := keep c nc b1 y ny.ch ny b2 hny
    exact ⟨ny', q1, q2⟩
  have ck : ∀ z n, st.tab z = some n → ∀ n' : Node, n'.ch = n.ch → ChK st st' n' := by
    intro z n hz n' e y hy ny hny
    obtain ⟨ny', a, b⟩ := live z n hz y (e ▸ hy) ny hny
    exact ⟨ny', a, by rw [b], by rw [b], by rw [b]⟩
  -- the place that is loaned
  obtain ⟨ny', y1, y2, y3⟩ : ∃ ny', st'.tab iy = some ny' ∧ ny' = { ny with al := ny'.al } ∧ Sub (kid iy ny p m g x (g :: G.anc)) ny' := by
    obtain ⟨kd, al1, lk1, dt1, id1, pk1, w1, w2⟩ := hyc
    obtain ⟨al2, w3, w4⟩ := park_nam w1
    have := mem_dis (h.nms f F hF) hy₀ w3 y (by simp [REnt.isNam]) (by simp [REnt.isNam])
    simp only [REnt.nam.injEq] at this
    obtain ⟨_, rfl, rfl, rfl, rfl, rfl, rfl⟩ := this
    have sb : ∀ al, Cov al (p, m) → Sub (kid iy ny p m g x (g :: G.anc)) { ny with al := al } := by
      intro al ⟨b, b1, b2, b3⟩
      refine ⟨rfl, fun a ha' => ?_⟩
      simp only [kid, List.mem_singleton] at ha'; subst ha'
      exact ⟨b, b1, by simp only [kid, List.append_nil]; exact (List.prefix_append_right_inj _).2 b2, b3⟩
    by_cases hp : iy ∈ F.pids
    · obtain ⟨al3, lk3, dt3, hpe⟩ := hpar iy hp ny hny
      have := mem_dis (h.nms f F hF) hpe w3 y (by simp [REnt.isNam, n3]) (by simp [REnt.isNam])
      simp only [REnt.nam.injEq] at this
      obtain ⟨_, rfl, _⟩ := this
      rcases w4 with ⟨w4, _⟩ | ⟨_, rfl, w5⟩
      · exact absurd rfl w4
      · refine ⟨{ ny with al := ral cl y }, ?_, rfl, sb _ w2⟩
        rw [htab, upd_ne _ _ _ (Nat.ne_of_lt (h.tabN iy ny hny))]
        simp [shrink, hny, hp, n3, w5]
    · exact ⟨ny, old2 iy ny hny hp, rfl, sb _ hcov⟩
  have sF : SameF F { F with cur := .parked [(y, (p, m))], ents := F.ents.filterMap (rparkE cl), cx := cx', sh := sh' } := ⟨rfl, rfl, rfl⟩
  have sG : SameF G { G with cur := .run k, ents := .nam x .call [([], m)] lk' none st.nx (some f) :: G.ents } := ⟨rfl, rfl, rfl⟩
  have fro : ∀ j J, j ≠ f → j ≠ g → st.fr j = some J → st'.fr j = some J := fun j J e e' hJ => by rw [hfr, upd_ne _ _ _ e', upd_ne _ _ _ e]; exact hJ
  have frf : st'.fr f = some { F with cur := .parked [(y, (p, m))], ents := F.ents.filterMap (rparkE cl), cx := cx', sh := sh' } := by
    rw [hfr, upd_ne _ _ _ (Ne.symm hgf), upd_same]
  have frg : st'.fr g = some { G with cur := .run k, ents := .nam x .call [([], m)] lk' none st.nx (some f) :: G.ents } := by rw [hfr, upd_same]
  have cs : ∀ {P : Nat → Frame → Prop}, P g { G with cur := .run k, ents := .nam x .call [([], m)] lk' none st.nx (some f) :: G.ents } →
      P f { F with cur := .parked [(y, (p, m))], ents := F.ents.filterMap (rparkE cl), cx := cx', sh := sh' } →
      (∀ j J, j ≠ f → j ≠ g → st.fr j = some J → P j J) → ∀ j J, st'.fr j = some J → P j J := by
    intro P a b c; rw [hfr]
    refine fr_cases a fun j J hne hJ => ?_
    by_cases e : j = f
    · subst e; rw [upd_same] at hJ; cases hJ; exact b
    · rw [upd_ne _ _ _ e] at hJ; exact c j J e hne hJ
  have none' : ∀ s, st.fr s = none → st'.fr s = none := by
    intro s hs; rw [hfr, upd_ne, upd_ne]; exact hs
    · rintro rfl; rw [hF] at hs; cases hs
    · rintro rfl; rw [hG] at hs; cases hs
  have upsame : ∀ j K, st'.fr j = some K → ∃ H, st.fr j = some H ∧ K.up = H.up :=
    cs ⟨G, hG, rfl⟩ ⟨F, hF, rfl⟩ fun g G _ _ hG => ⟨G, hG, rfl⟩
  -- names of frames other than F
  have keepN : ∀ j J J', j ≠ f → st.fr j = some J → SameF J J' → ∀ x' kd al lk dt id pk, .nam x' kd al lk dt id pk ∈ J.ents → NamOk st' j J' x' kd al lk id pk := by
    intro j J J' hjf hJ u x' kd al lk2 dt id pk he
    have hno := h.nmd j J hJ _ _ _ _ _ _ _ he
    refine hno.keep u ?_ ?_ ?_
    · intro n hn
      refine ⟨old2 id n hn fun hp => ?_, ck id n hn n rfl⟩
      obtain ⟨n', a, b, _⟩ := hno
      exact hjf (b.symm.trans ((h.pidN hF hp).2 n' a).1)
    · intro k' K lk3 _ hK hq
      have e1 : k' ≠ f := by rintro rfl; rw [hF] at hK; cases hK; rw [hq] at ha; simp [RCur.act] at ha
      have e2 : k' ≠ g := by rintro rfl; rw [hG] at hK; cases hK; rw [hq] at hw; cases hw
      exact ⟨K, fro _ _ e1 e2 hK, rfl, rfl⟩
    · intro k' s K lk3 ids cn _ hK hs hi
      have e1 : k' ≠ f := by rintro rfl; rw [hF] at hK; cases hK; exact hns _ _ _ _ hs
      by_cases e2 : k' = g
      · subst e2; rw [hG] at hK; cases hK; exact ⟨_, lk3, ids, cn, frg, List.mem_cons_of_mem _ hs, hi⟩
      · exact ⟨K, lk3, ids, cn, fro _ _ e1 e2 hK, hs, hi⟩
  have keepU : ∀ j J J', j ≠ f → st.fr j = some J → SameF J J' → J'.cur.isParked = J.cur.isParked → UpOk st' j J' := by
    intro j J J' hjf hJ u hq
    refine (h.up j J hJ).keep u hq (by omega) ?_ ?_ ?_
    · intro P hP n hn
      obtain ⟨a, b⟩ := h.pidN hJ hP
      obtain ⟨n1, c1, _, _, c2, _⟩ := old1 P n hn (Nat.ne_of_lt a)
      have : P ∉ F.pids := fun hp => hjf ((b n1 c1).1.symm.trans ((h.pidN hF hp).2 n1 c1).1)
      rw [c2 this]; exact ⟨c1, ck P n1 c1 n1 rfl⟩
    · intro k' K hu hK
      by_cases e1 : k' = f
      · subst e1; rw [hF] at hK; cases hK
        refine ⟨_, frf, rfl, fun r lk e => (by rw [e] at ha; simp [RCur.act] at ha), fun _ _ _ dt _ e => ⟨dt, park_nam' e (by simp)⟩⟩
      · by_cases e2 : k' = g
        · subst e2; rw [hG] at hK; cases hK
          refine ⟨_, frg, rfl, fun r lk e => ?_, fun _ _ _ dt _ e => ⟨dt, List.mem_cons_of_mem _ e⟩⟩
          rw [hw] at e; cases e; exact absurd rfl hjf
        · exact ⟨K, fro _ _ e1 e2 hK, rfl, fun _ _ e => e, fun _ _ _ dt _ e => ⟨dt, e⟩⟩
    · intro k' s K lk3 ids cn _ hK hs
      have e1 : k' ≠ f := by rintro rfl; rw [hF] at hK; cases hK; exact hns _ _ _ _ hs
      by_cases e2 : k' = g
      · subst e2; rw [hG] at hK; cases hK; exact ⟨_, lk3, ids, cn, frg, rfl, List.mem_cons_of_mem _ hs⟩
      · exact ⟨K, lk3, ids, cn, fro _ _ e1 e2 hK, rfl, hs⟩
  have keepS : ∀ j J J', st.fr j = some J → SameF J J' → ∀ s lk ids cn, .scp s lk ids cn ∈ J.ents → ScpOk st' j J' s lk ids := by
    intro j J J' hJ u s lk2 ids cn he
    have hso := h.scp j J hJ _ _ _ _ he
    refine (show ScpOk st j J s lk2 ids from hso).keep u (none' s hso.1) ?_ (fun P _ n _ H' hH' => upsame _ H' hH')
    intro P hP n hn
    refine ⟨old2 P n hn fun hp => ?_, ck P n hn n rfl⟩
    obtain ⟨n', a, _, b, _⟩ := hso.2 P hP
    have := ((h.pidN hF hp).2 n' a).2.1
    rw [b] at this; injection this with this _
    rw [this, hF] at hso; cases hso.1
  constructor
  · rw [hnx]; exact cs (Nat.lt_succ_of_lt (h.frN g G hG)) (Nat.lt_succ_of_lt (h.frN f F hF)) fun j J _ _ hJ => Nat.lt_succ_of_lt (h.frN j J hJ)
  · intro z n hz; rw [hnx]
    by_cases e : z = st.nx
    · omega
    · obtain ⟨n1, a, _⟩ := old1 z n hz e; exact Nat.lt_succ_of_lt (h.tabN z n1 a)
  · intro z n' hz
    by_cases e : z = st.nx
    · subst e; rw [htab, upd_same] at hz; cases hz
      refine .inr ⟨iy, ny', ?_, h.tabN iy ny hny, y1, y3⟩
      rw [y2]; rfl
    · obtain ⟨n, a, b, c, _⟩ := old1 z n' hz e
      rcases h.par z n a with q | ⟨w, nw, q1, q2, q3, q4⟩
      · left; rw [b]; exact q
      · obtain ⟨nw', r1, r2, r3⟩ := keep z n a w nw.ch nw q1 q3
        refine .inr ⟨w, nw', ?_, q2, r1, c.trans (r3 rfl)⟩
        rw [b, r2]; exact q1
  · intro a na b nb hna hnb hab h1 h2
    by_cases ea : a = st.nx
    · subst ea; rw [htab, upd_same] at hna; cases hna
      obtain ⟨n, c1, c2, c3, _⟩ := old1 b nb hnb (Ne.symm hab)
      simp only [kid, List.mem_cons, not_or] at h1
      exact (NC.sub c3 ((h.newright hF ha hny n2 hcov hcl).2 b n c1 h1.1 h1.2).symm).symm
    · obtain ⟨n, c1, c2, c3, _⟩ := old1 a na hna ea
      by_cases eb : b = st.nx
      · subst eb; rw [htab, upd_same] at hnb; cases hnb
        simp only [kid, List.mem_cons, not_or] at h2
        exact NC.sub c3 ((h.newright hF ha hny n2 hcov hcl).2 a n c1 h2.1 h2.2).symm
      · obtain ⟨n', d1, d2, d3, _⟩ := old1 b nb hnb eb
        exact NC.sub c3 (NC.sub d3 (h.sep a n b n' c1 d1 hab (by rw [c2] at h1; exact h1) (by rw [d2] at h2; exact h2)).symm).symm
  · refine cs ?_ ?_ fun j J e _ hJ => keepN j J J e hJ (.refl J)
    · intro x' kd al lk2 dt id pk he
      rcases List.mem_cons.1 he with e | he
      · cases e
        refine ⟨_, by rw [htab, upd_same], rfl, rfl, rfl, rfl, f, _, _, rfl, frf, hup, rfl, iy, ny.ch, ny', p, rfl, y1, ?_, ?_, ?_⟩
        · rw [y2]; exact n2
        · rw [y2]; rfl
        · rw [y2]; simp only [kid, List.mem_singleton, forall_eq, List.append_nil]; rw [n3]
      · exact keepN g G _ hgf hG sG _ _ _ _ _ _ _ he
    · intro x' kd al lk2 dt id pk he
      obtain ⟨al', he', q⟩ := park_nam he
      have hno := h.nmd f F hF _ _ _ _ _ _ _ he'
      have hhp : kd ≠ .par → id ∉ F.pids := by
        intro hk hp
        obtain ⟨n, a, _, b, _⟩ := hno
        obtain ⟨al2, lk3, dt2, hpe⟩ := hpar id hp n a
        have := mem_dis (h.nms f F hF) hpe he' x' (by simp [REnt.isNam, b]) (by simp [REnt.isNam])
        simp only [REnt.nam.injEq] at this; exact hk this.2.1.symm
      rcases q with ⟨hk, rfl⟩ | ⟨rfl, rfl, hne⟩
      · refine hno.keep sF ?_ ?_ ?_
        · intro n hn; exact ⟨old2 id n hn (hhp hk), ck id n hn n rfl⟩
        · intro k' K lk3 _ hK hq
          have e1 : k' ≠ f := by rintro rfl; rw [hF] at hK; cases hK; rw [hq] at ha; simp [RCur.act] at ha
          have e2 : k' ≠ g := by rintro rfl; rw [hG] at hK; cases hK; rw [hq] at hw; cases hw
          exact ⟨K, fro _ _ e1 e2 hK, rfl, rfl⟩
        · intro k' s _ _ _ _ hu; rw [hup] at hu; cases hu
      · obtain ⟨n, a1, a2, a3, a4, a5, a6, a7, a8⟩ := hno
        have hp := a7 ⟨g, hup⟩
        refine ⟨{ n with al := ral cl n.nm }, ?_, a2, a3, by rw [a3], a5, a6, a7, fun g s e => ?_⟩
        · rw [htab, upd_ne _ _ _ (Nat.ne_of_lt (h.tabN id n a1))]
          simp [shrink, a1, hp, a3, hne]
        · simp only [hup] at e; cases e
  · refine cs (keepU g G _ hgf hG sG (by rw [hw]; rfl)) ?_ fun j J e _ hJ => keepU j J J e hJ (.refl J) rfl
    unfold UpOk
    simp only [hup]
    refine ⟨_, frg, u2, u3, ?_, .inr ⟨rfl, x, _, _, _, _, List.mem_cons_self, ?_⟩⟩
    · intro P hP
      obtain ⟨a, b, c⟩ := u4 P hP
      refine ⟨a, by omega, fun n hn => ?_⟩
      obtain ⟨n1, c1, c2, _⟩ := old1 P n hn (Nat.ne_of_lt b)
      rw [c2]; exact c n1 c1
    · intro P hP n hn
      obtain ⟨n1, c1, c2, _, _, c3⟩ := old1 P n hn (Nat.ne_of_lt (u4 P hP).2.1)
      have := (hb P hP n1 c1).2
      rw [c2, (c3 hP).1]
      exact this.keep (ck P n1 c1 _ rfl)
  · refine cs ?_ ?_ ?_
    · intro j r lk e; cases e
    · intro j r lk e; cases e
    · intro j J e1 e2 hJ k' r lk2 e
      obtain ⟨K, a, b, c, d⟩ := h.wait j J hJ k' r lk2 e
      have e3 : k' ≠ f := by rintro rfl; rw [hF] at a; cases a; rw [hup] at b; cases b; exact e2 rfl
      by_cases e4 : k' = g
      · subst e4; rw [hG] at a; cases a; exact ⟨_, frg, b, rfl, d⟩
      · exact ⟨K, fro _ _ e3 e4 a, b, c, d⟩
  · refine cs ?_ ?_ fun j J _ _ hJ => keepS j J J hJ (.refl J)
    · intro s lk ids cn he; exact keepS g G _ hG sG s lk ids cn (by simpa using he)
    · intro s lk ids cn he; exact (park_scp he).elim
  · intro z n' hz; rw [hnx]
    by_cases e : z = st.nx
    · subst e; rw [htab, upd_same] at hz; cases hz; exact Nat.lt_succ_of_lt (h.frN g G hG)
    · obtain ⟨n, a, b, _⟩ := old1 z n' hz e; rw [b]; exact Nat.lt_succ_of_lt (h.hmN z n a)
  · intro z n' hz
    by_cases e : z = st.nx
    · subst e; rw [htab, upd_same] at hz; cases hz; simp [kid]
    · obtain ⟨n, a, b, _, c, d⟩ := old1 z n' hz e
      by_cases hp : z ∈ F.pids
      · exact (d hp).2
      · rw [c hp]; exact h.alne z n a
  · intro z n' hz
    by_cases e : z = st.nx
    · subst e; exact ⟨g, _, frg, .inr (.inl ⟨x, _, _, _, _, _, List.mem_cons_self, by simp⟩)⟩
    · obtain ⟨n, a, _⟩ := old1 z n' hz e
      obtain ⟨j, J, hJ, hh⟩ := h.hold z n a
      by_cases e1 : j = f
      · subst e1; rw [hF] at hJ; cases hJ
        refine ⟨j, _, frf, ?_⟩
        rcases hh with q | ⟨x, kd, al, lk, dt, pk, q, w⟩ | ⟨s, lk, ids, cn, q, _⟩
        · exact .inl q
        · exact .inr (.inl ⟨x, kd, al, lk, dt, pk, park_nam' q w, w⟩)
        · exact absurd q (hns _ _ _ _)
      · by_cases e2 : j = g
        · subst e2; rw [hG] at hJ; cases hJ
          refine ⟨j, _, frg, ?_⟩
          rcases hh with q | ⟨x, kd, al, lk, dt, pk, q, w⟩ | ⟨s, lk, ids, cn, q, w⟩
          · exact .inl q
          · exact .inr (.inl ⟨x, kd, al, lk, dt, pk, List.mem_cons_of_mem _ q, w⟩)
          · exact .inr (.inr ⟨s, lk, ids, cn, List.mem_cons_of_mem _ q, w⟩)
        · exact ⟨j, J, fro _ _ e1 e2 hJ, hh⟩
  · refine cs ?_ ?_ fun j J _ _ hJ => h.nms j J hJ
    · refine List.pairwise_cons.2 ⟨fun e he x' hx' => ?_, h.nms g G hG⟩
      simp only [REnt.isNam, beq_iff_eq] at hx'; subst hx'; exact hx e he
    · refine List.pairwise_filterMap.2 ((h.nms f F hF).imp ?_)
      intro a b hab a' ha' b' hb' x hx
      rw [(park_eid hb').2]; exact hab x (by rw [← (park_eid ha').2]; exact hx)
  · refine cs ?_ ?_ fun j J _ _ hJ => h.ord j J hJ
    · refine List.pairwise_cons.2 ⟨fun e he i hi j hj => ?_, h.ord g G hG⟩
      simp only [REnt.eid, Option.some.injEq] at hi; subst hi; exact hid e he j hj
    · refine List.pairwise_filterMap.2 ((h.ord f F hF).imp ?_)
      intro a b hab a' ha' b' hb' i hi j hj
      exact hab i (by rw [← (park_eid ha').1]; exact hi) j (by rw [← (park_eid hb').1]; exact hj)
  · rw [hnx]; refine cs ?_ ?_ fun j J _ _ hJ e he i hi => Nat.lt_succ_of_lt (h.eidN j J hJ e he i hi)
    · intro e he i hi
      rcases List.mem_cons.1 he with e' | he
      · subst e'; simp only [REnt.eid, Option.some.injEq] at hi; subst hi; exact Nat.lt_succ_of_lt (h.frN f F hF)
      · exact Nat.lt_succ_of_lt (h.eidN g G hG e he i hi)
    · intro e he i hi
      obtain ⟨e', he', h1⟩ := List.mem_filterMap.1 he
      exact Nat.lt_succ_of_lt (h.eidN f F hF e' he' i (by rw [← (park_eid h1).1]; exact hi))

/-! ## 6. The static table is the run-time table without its ids -/

def RSig.s : RSig → SSig | .go => .go | .err _ => .err | .can _ => .can
def RRet.s : RRet → SRet | .sig σ => .sig σ.s | .run k => .run k | .bind .. => .run .done
def er : REnt → SEnt
  | .nam x kd al lk dt _ _ => .nam x kd al lk (dt.map (·.2))
  | .dfr _ d => .dfr d
  | .scp _ lk _ _ => .scp lk
  | .blk k => .blk k
  | .tr h k => .tr h k
  | .dm r => .dm r.s
abbrev ers (es : List REnt) : Tbl := es.map er

@[simp] theorem er_isNam (x e) : (er e).isNam x = e.isNam x := by cases e <;> rfl
@[simp] theorem er_lks (e) : (er e).lks = e.lks := by cases e <;> rfl
theorem ers_nam {es : List REnt} {x kd al lk dt} (h : .nam x kd al lk dt ∈ ers es) :
    ∃ dt' id pk, .nam x kd al lk dt' id pk ∈ es ∧ dt = dt'.map (·.2) := by
  obtain ⟨e, he, h1⟩ := List.mem_map.1 h
  cases e <;> simp only [er, SEnt.nam.injEq, reduceCtorEq] at h1
  obtain ⟨rfl, rfl, rfl, rfl, rfl⟩ := h1
  exact ⟨_, _, _, he, rfl⟩
theorem ers_fresh {es : List REnt} {x} (h : Fresh x (ers es)) : ∀ e ∈ es, e.isNam x = false := fun e he => by
  rw [← er_isNam]; exact h _ (List.mem_map_of_mem he)
theorem ers_lks {es : List REnt} {P : Lk → Prop} (h : ∀ e ∈ ers es, ∀ l ∈ e.lks, P l) : ∀ e ∈ es, ∀ l ∈ e.lks, P l := fun e he l hl =>
  h _ (List.mem_map_of_mem he) l (by rw [er_lks]; exact hl)
theorem ers_rm (es x) : ers (rrm x es) = rm x (ers es) := by
  simp only [ers, rrm, rm, List.filter_map]
  congr 1
  apply List.filter_congr
  intro e _; simp
theorem ers_dis (es : List REnt) (x) : ers (es.map (REnt.dis x)) = (ers es).map (SEnt.dis x) := by
  simp only [ers, List.map_map]
  apply List.map_congr_left
  intro e _
  cases e <;> simp only [Function.comp, REnt.dis, SEnt.dis, er]
  split <;> rfl
theorem ers_park (es cl) : ers (es.filterMap (rparkE cl)) = (ers es).filterMap (parkE cl) := by
  induction es with
  | nil => rfl
  | cons e es ih =>
    simp only [ers, List.map_cons, List.filterMap_cons] at ih ⊢
    cases e <;> simp only [rparkE, er, parkE, List.map_cons, ih]
    rename_i x kd al lk dt id pk
    by_cases h1 : kd = .par <;> by_cases h2 : ral cl x = [] <;> simp [h1, h2, er, ih]
theorem ers_radd {es lk is s es'} (h : radd lk is es = some (s, es')) : sadd lk (ers es) = some (ers es') := by
  induction es generalizing es' with
  | nil => simp [radd] at h
  | cons e es ih =>
    cases e <;> simp only [radd, Option.some.injEq, Prod.mk.injEq, Option.map_eq_some_iff, reduceCtorEq, Prod.exists] at h
    case scp => obtain ⟨rfl, rfl⟩ := h; rfl
    all_goals
      obtain ⟨a, b, h1, rfl, rfl⟩ := h
      simp [ers, er, sadd, ih h1]
theorem ers_radd' {es lk S} (is) (h : sadd lk (ers es) = some S) : ∃ s es', radd lk is es = some (s, es') := by
  induction es generalizing S with
  | nil => simp [sadd] at h
  | cons e es ih =>
    cases e <;> simp only [ers, List.map_cons, er, sadd, Option.map_eq_some_iff, reduceCtorEq] at h
    case scp => exact ⟨_, _, rfl⟩
    all_goals
      obtain ⟨a, h1, _⟩ := h
      obtain ⟨s, es', h2⟩ := ih h1
      simp only [radd, h2, Option.map_some]; exact ⟨_, _, rfl⟩
theorem ers_rpents (n args) : ers (rpents n args) = args.map fun A => parE A.a A.m := by
  simp only [rpents, ers, List.map_map]
  induction args generalizing n with
  | nil => rfl
  | cons A as ih => simp only [List.zipIdx_cons, List.map_cons, ih]; rfl
theorem ers_dm {es : List REnt} (h : ∀ e ∈ ers es, ∀ r, e ≠ .dm r) : NoDm es := by
  intro e he; cases e <;> try rfl
  exact absurd rfl (h _ (List.mem_map_of_mem he) _)

theorem radd_spec {es lk is s es'} (h : radd lk is es = some (s, es')) : ∃ pre l ids cn post, es = pre ++ .scp s l ids cn :: post ∧
    es' = pre ++ .scp s (addl l lk) (ids ++ is) cn :: post ∧ ∀ e ∈ pre, ∀ s l ids cn, e ≠ .scp s l ids cn := by
  induction es generalizing es' with
  | nil => simp [radd] at h
  | cons e es ih =>
    cases e <;> simp only [radd, Option.some.injEq, Prod.mk.injEq, Option.map_eq_some_iff, reduceCtorEq, Prod.exists] at h
    case scp => obtain ⟨rfl, rfl⟩ := h; exact ⟨[], _, _, _, _, rfl, rfl, by simp⟩
    all_goals
      obtain ⟨a, b, h1, rfl, rfl⟩ := h
      obtain ⟨pre, l, ids, cn, post, h2, h3, h4⟩ := ih h1
      exact ⟨_ :: pre, l, ids, cn, post, by rw [h2]; rfl, by rw [h3]; rfl, by simpa using h4⟩
theorem addl_l {l lk q} (h : q ∈ l) : q ∈ addl l lk := by simp [addl, h]
theorem addl_r {l lk q} (h : q ∈ lk) : q ∈ addl l lk := by
  simp only [addl, List.mem_append, List.mem_filter]; by_cases q ∈ l <;> simp_all

theorem RSig.cmb_s (pol σ l) : (RSig.cmb pol σ l).s = σ.s.cmb := by cases σ <;> rfl
theorem bad_s (pol r l) : ∃ τ, RRet.bad pol r l = .sg τ ∧ SCur.sg τ.s = r.s.bad := by
  cases r with
  | sig σ => exact ⟨_, rfl, by simp [RSig.cmb_s, RRet.s, SRet.bad]⟩
  | run k => exact ⟨_, rfl, rfl⟩
  | bind => exact ⟨_, rfl, rfl⟩

/-! ### assumptions at loop heads can be discharged -/
theorem J.weaken {P H cx c S} (h : J P H cx c S) : ∀ {H' : Hyp}, (∀ cx s S, H cx s S → H' cx s S) → J P H' cx c S := by
  induction h with
  | hyp a => intro H' w; exact .hyp (w _ _ _ a)
  | done _ a => intro H' w; exact .done (a w)
  | acc p _ a => intro H' w; exact .acc p (a w)
  | own p _ a => intro H' w; exact .own p (a w)
  | mv p q _ a => intro H' w; exact .mv p q (a w)
  | bor p q _ a => intro H' w; exact .bor p q (a w)
  | call p q r s t _ _ _ a b c => intro H' w; exact .call p q r s t (a w) (b w) (c w)
  | drop p q r _ _ a b => intro H' w; exact .drop p q r (a w) (fun e => b e w)
  | dropB p q r _ a => intro H' w; exact .dropB p q r (a w)
  | dfr _ a => intro H' w; exact .dfr (a w)
  | block _ a => intro H' w; exact .block (a w)
  | tr _ a => intro H' w; exact .tr (a w)
  | throw _ a => intro H' w; exact .throw (a w)
  | br _ _ a b => intro H' w; exact .br (a w) (b w)
  | loop _ _ a b => intro H' w; exact .loop (a fun c s S h => h.imp (w c s S) id) (b fun c s S h => h.imp (w c s S) id)
  | loan p q r s t => intro H' w; exact .loan p q r s t
  | scope _ a => intro H' w; exact .scope (a w)
  | spawn p q r s _ t a => intro H' w; exact .spawn p q r s (a w) t
  | detach p _ t a => intro H' w; exact .detach p (a w) t
  | chk _ _ _ a b c => intro H' w; exact .chk (a w) (b w) (c w)
  | nil p => intro H' w; exact .nil p
  | nam p _ _ a b => intro H' w; exact .nam p (a w) (fun e => b e w)
  | namB p _ a => intro H' w; exact .namB p (a w)
  | dfrR _ a => intro H' w; exact .dfrR (a w)
  | scp _ _ _ a b c => intro H' w; exact .scp (a w) (fun e => b e w) (fun e => c e w)
  | blkGo _ a => intro H' w; exact .blkGo (a w)
  | blkUp p _ a => intro H' w; exact .blkUp p (a w)
  | trGo _ a => intro H' w; exact .trGo (a w)
  | trErr _ a => intro H' w; exact .trErr (a w)
  | trCan _ a => intro H' w; exact .trCan (a w)
  | dmGo _ a => intro H' w; exact .dmGo (a w)
  | dmErr _ a => intro H' w; exact .dmErr (a w)
  | dmCan => intro H' w; exact .dmCan

theorem J.subst {P H cx c S} (h : J P H cx c S) : ∀ {H' : Hyp}, (∀ cx s S, H cx s S → J P H' cx (.run s) S) → J P H' cx c S := by
  have up : ∀ {H H' : Hyp} {cx₀ b k S₀}, (∀ cx s S, H cx s S → J P H' cx (.run s) S) →
      ∀ cx s S, (H cx s S ∨ (cx = cx₀ ∧ s = .loop b k ∧ S = S₀)) → J P (fun c s T => H' c s T ∨ (c = cx₀ ∧ s = .loop b k ∧ T = S₀)) cx (.run s) S := by
    intro H H' cx₀ b k S₀ w cx s S h
    rcases h with h | h
    · exact (w _ _ _ h).weaken fun _ _ _ h => .inl h
    · exact .hyp (.inr h)
  induction h with
  | hyp a => intro H' w; exact w _ _ _ a
  | done _ a => intro H' w; exact .done (a w)
  | acc p _ a => intro H' w; exact .acc p (a w)
  | own p _ a => intro H' w; exact .own p (a w)
  | mv p q _ a => intro H' w; exact .mv p q (a w)
  | bor p q _ a => intro H' w; exact .bor p q (a w)
  | call p q r s t _ _ _ a b c => intro H' w; exact .call p q r s t (a w) (b w) (c w)
  | drop p q r _ _ a b => intro H' w; exact .drop p q r (a w) (fun e => b e w)
  | dropB p q r _ a => intro H' w; exact .dropB p q r (a w)
  | dfr _ a => intro H' w; exact .dfr (a w)
  | block _ a => intro H' w; exact .block (a w)
  | tr _ a => intro H' w; exact .tr (a w)
  | throw _ a => intro H' w; exact .throw (a w)
  | br _ _ a b => intro H' w; exact .br (a w) (b w)
  | loop _ _ a b => intro H' w; exact .loop (a (up w)) (b (up w))
  | loan p q r s t => intro H' w; exact .loan p q r s t
  | scope _ a => intro H' w; exact .scope (a w)
  | spawn p q r s _ t a => intro H' w; exact .spawn p q r s (a w) t
  | detach p _ t a => intro H' w; exact .detach p (a w) t
  | chk _ _ _ a b c => intro H' w; exact .chk (a w) (b w) (c w)
  | nil p => intro H' w; exact .nil p
  | nam p _ _ a b => intro H' w; exact .nam p (a w) (fun e => b e w)
  | namB p _ a => intro H' w; exact .namB p (a w)
  | dfrR _ a => intro H' w; exact .dfrR (a w)
  | scp _ _ _ a b c => intro H' w; exact .scp (a w) (fun e => b e w) (fun e => c e w)
  | blkGo _ a => intro H' w; exact .blkGo (a w)
  | blkUp p _ a => intro H' w; exact .blkUp p (a w)
  | trGo _ a => intro H' w; exact .trGo (a w)
  | trErr _ a => intro H' w; exact .trErr (a w)
  | trCan _ a => intro H' w; exact .trCan (a w)
  | dmGo _ a => intro H' w; exact .dmGo (a w)
  | dmErr _ a => intro H' w; exact .dmErr (a w)
  | dmCan => intro H' w; exact .dmCan

/-- one accepted look at a loop is enough for every pass -/
theorem J.unroll {P cx b k S} (h : J0 P cx (.run (.loop b k)) S) : J0 P cx (.run k) S ∧ J0 P cx (.run b) (.blk (.loop b k) :: S) := by
  have w : ∀ cx' s T, (False ∨ (cx' = cx ∧ s = .loop b k ∧ T = S)) → J0 P cx' (.run s) T := by
    rintro _ _ _ (h' | ⟨rfl, rfl, rfl⟩)
    · exact h'.elim
    · exact h
  cases h with
  | hyp a => exact a.elim
  | loop a b => exact ⟨a.subst w, b.subst w⟩

/-! ## 7. The rest of the invariant: what runs is what was accepted -/

def REnt.isPar : REnt → Bool | .nam _ .par _ _ _ _ _ => true | _ => false
def REnt.isDmCan : REnt → Bool | .dm (.sig (.can _)) => true | _ => false
/-- parameters are at the bottom; no cleanup body below one that was started by a cancellation -/
def Rx (a b : REnt) : Prop := (a.isPar = true → b.isPar = true) ∧ (a.isDmCan = true → b.isDm = false)

def JRet (P : Prog) (cx : Ctx) (S : Tbl) : RRet → Prop
  | .sig σ => J0 P cx (.sg σ.s) S ∧ J0 P cx (.sg σ.s.cmb) S
  | .run k => J0 P cx (.run k) S ∧ J0 P cx (.sg .err) S
  | .bind x m lk k => Fresh x S ∧ J0 P cx (.run k) (.nam x .call [([], m)] lk none :: S) ∧ J0 P cx (.sg .err) S ∧ J0 P cx (.sg .can) S

/-- the frame's code is accepted in the frame's table -/
def FT (P : Prog) (F : Frame) : Prop :=
  match F.cur with
  | .run s => J0 P F.cx (.run s) (ers F.ents)
  | .sg σ => J0 P F.cx (.sg σ.s) (ers F.ents)
  | .wait _ r _ => JRet P F.cx (ers F.ents) r
  | .parked _ => F.cx = .top ∧ F.sh = true ∧ J0 P .top (.sg .go) (ers F.ents)

def RCur.isCan : RCur → Bool
  | .sg (.can _) => true
  | .wait _ (.sig (.can _)) _ => true
  | _ => false
structure FX (F : Frame) : Prop where
  rx  : F.ents.Pairwise Rx
  dc  : ∀ e ∈ F.ents, e.isDmCan = true → F.sh = false
  nb  : ∀ r, .dm r ∈ F.ents → r.out ≠ none
  pn  : ∀ x al lk dt id pk, .nam x .par al lk dt id pk ∈ F.ents → dt = none
  /-- a frame that is being cancelled isn't in a cleanup body -/
  can : F.cur.isCan = true → F.sh = false ∧ NoDm F.ents

structure GInv (st : State) : Prop where
  fn : ∀ f F, st.fr f = some F → ∀ cl m, F.cx = .fn cl m → ∃ g G x lk' k lk, F.up = .call g ∧ st.fr g = some G ∧ G.cur = .wait f (.bind x m lk' k) lk ∧
    (∀ P ∈ F.pids, ∀ n, st.tab P = some n → (∀ a ∈ ral cl n.nm, Cov n.al a) ∧ Link st g lk' { n with al := ral cl n.nm }) ∧ ∀ e ∈ G.ents, ∀ i, e.eid = some i → i < f
  pb : ∀ f F, st.fr f = some F → ∀ cl m, F.cx = .fn cl m → (∀ P ∈ F.pids, ∀ n, st.tab P = some n → ∃ al lk dt, .nam n.nm .par al lk dt P none ∈ F.ents) ∨
    ((∃ σ, F.cur = .sg σ) ∧ ∀ e ∈ F.ents, e.isPar = true)
  wt : ∀ f F, st.fr f = some F → ∀ h r lk, F.cur = .wait h r lk → ∀ H, st.fr h = some H →
    (∀ x m lk' k, r = .bind x m lk' k → ∃ cl, H.cx = .fn cl m) ∧ ((∀ x m lk' k, r ≠ .bind x m lk' k) → H.cx = .top ∧ H.sh = true)
  sh : ∀ f F, st.fr f = some F → F.sh = false → ∀ g, F.up = .call g → ∀ G, st.fr g = some G → G.sh = false ∧ NoDm G.ents

structure Inv (P : Prog) (st : State) : Prop where
  s : SInv st
  t : ∀ f F, st.fr f = some F → FT P F
  x : ∀ f F, st.fr f = some F → FX F
  g : GInv st

/-- if `f` runs, the frames it called are parked -/
theorem SInv.kids {st} (h : SInv st) {f F j J} (hF : st.fr f = some F) (ha : F.cur.act = true) (hJ : st.fr j = some J) (hu : J.up = .call f) :
    J.cur.isParked = true ∧ j ≠ f ∧ ∃ x al lk dt id, .nam x .call al lk dt id (some j) ∈ F.ents := by
  have := h.up j J hJ
  unfold UpOk at this
  simp only [hu] at this
  obtain ⟨G, a, _, c, _, d⟩ := this
  rw [hF] at a; cases a
  rcases d with ⟨_, r, lk, b, _⟩ | ⟨b, x, al, lk, dt, id, e, _⟩
  · rw [b] at ha; simp [RCur.act] at ha
  · exact ⟨b, Ne.symm (Nat.ne_of_lt c), x, al, lk, dt, id, e⟩

theorem parked_sh {P F} (h : FT P F) (hp : F.cur.isParked = true) : F.sh = true ∧ F.cx = .top := by
  unfold FT at h; cases e : F.cur <;> simp [e, RCur.isParked] at hp h; exact ⟨h.2.1, h.1⟩

/-- a step of one running frame leaves the relations between frames alone -/
theorem GInv.edit {P st st'} (h : GInv st) (hs : SInv st) {f F F'} (ht : ∀ g G, g ≠ f → st.fr g = some G → FT P G) (hF : st.fr f = some F)
    (ha : F.cur.act = true) (hc : F'.cur.act = true)
    (hfr : st'.fr = upd st.fr f (some F')) (hsf : SameF F F') (hcx : F'.cx = F.cx) (hsh : F'.sh = F.sh)
    (htab : ∀ z n, z < st.nx → st'.tab z = some n → st.tab z = some n ∧ ChK st st' n)
    (hpb : ∀ cl m, F.cx = .fn cl m → (∀ P ∈ F.pids, ∀ n, st'.tab P = some n → ∃ al lk dt, .nam n.nm .par al lk dt P none ∈ F'.ents) ∨
      ((∃ σ, F'.cur = .sg σ) ∧ ∀ e ∈ F'.ents, e.isPar = true)) : GInv st' := by
  have fr' : ∀ g G, st'.fr g = some G → (g = f ∧ G = F') ∨ (g ≠ f ∧ st.fr g = some G) := by
    intro g G hG; rw [hfr] at hG; revert g G
    exact fr_cases (.inl ⟨rfl, rfl⟩) fun g G a b => .inr ⟨a, b⟩
  have fro : ∀ g G, g ≠ f → st.fr g = some G → st'.fr g = some G := fun g G e hG => by rw [hfr, upd_ne _ _ _ e]; exact hG
  have fnk : ∀ (j : Nat) (J J' : Frame), st.fr j = some J → J'.up = J.up → J'.cx = J.cx → J'.pids = J.pids → ∀ cl m, J'.cx = .fn cl m → ∃ g G x lk' k lk, J'.up = .call g ∧ st'.fr g = some G ∧ G.cur = .wait j (.bind x m lk' k) lk ∧
    (∀ P ∈ J'.pids, ∀ n, st'.tab P = some n → (∀ a ∈ ral cl n.nm, Cov n.al a) ∧ Link st' g lk' { n with al := ral cl n.nm }) ∧ ∀ e ∈ G.ents, ∀ i, e.eid = some i → i < j := by
    intro j J J' hJ u1 u2 u3 cl m hcx
    obtain ⟨g, G, x, lk', k, lk, e1, e2, e3, e4, e5⟩ := h.fn j J hJ cl m (by rw [← u2]; exact hcx)
    have hgf : g ≠ f := by rintro rfl; rw [hF] at e2; cases e2; rw [e3] at ha; simp [RCur.act] at ha
    refine ⟨g, G, x, lk', k, lk, by rw [u1]; exact e1, fro g G hgf e2, e3, fun P hP n hn => ?_, e5⟩
    rw [u3] at hP
    obtain ⟨a, b⟩ := htab P n (hs.pidN hJ hP).1 hn
    obtain ⟨c, d⟩ := e4 P hP n a
    exact ⟨c, d.keep b⟩
  constructor
  · intro j J hJ cl m hcx'
    rcases fr' j J hJ with ⟨rfl, rfl⟩ | ⟨a, b⟩
    · exact fnk j F _ hF hsf.up hcx hsf.pids cl m hcx'
    · exact fnk j J J b rfl rfl rfl cl m hcx'
  · intro j J hJ cl m hcx'
    rcases fr' j J hJ with ⟨rfl, rfl⟩ | ⟨a, b⟩
    · rw [hsf.pids]; exact hpb cl m (hcx ▸ hcx')
    · refine (h.pb j J b cl m hcx').imp (fun q P hP n hn => ?_) id
      exact q P hP n (htab P n (hs.pidN b hP).1 hn).1
  · intro j J hJ k r lk e H hH
    rcases fr' j J hJ with ⟨rfl, rfl⟩ | ⟨a, b⟩
    · rw [e] at hc; simp [RCur.act] at hc
    · rcases fr' k H hH with ⟨rfl, rfl⟩ | ⟨c, d⟩
      · rw [hcx, hsh]; exact h.wt j J b k r lk e F hF
      · exact h.wt j J b k r lk e H d
  · intro j J hJ hs' g hu G hG
    rcases fr' j J hJ with ⟨rfl, rfl⟩ | ⟨a, b⟩
    · rcases fr' g G hG with ⟨rfl, rfl⟩ | ⟨c, d⟩
      · exact absurd rfl (hs.kids hF ha hF (by rw [← hsf.up]; exact hu)).2.1
      · exact h.sh j F hF (by rw [← hsh]; exact hs') g (by rw [← hsf.up]; exact hu) G d
    · rcases fr' g G hG with ⟨rfl, rfl⟩ | ⟨c, d⟩
      · have := (hs.kids hF ha b hu).1
        rw [(parked_sh (ht j J a b) this).1] at hs'; cases hs'
      · exact h.sh j J b hs' g hu G d

/-- the invariant, except that the code of `f` hasn't been looked at yet -/
structure InvX (P : Prog) (st : State) (f : Nat) : Prop where
  s : SInv st
  t : ∀ g G, g ≠ f → st.fr g = some G → FT P G
  x : ∀ f F, st.fr f = some F → FX F
  g : GInv st
theorem Inv.open {P st} (h : Inv P st) (f) : InvX P st f := ⟨h.s, fun g G _ => h.t g G, h.x, h.g⟩
theorem InvX.close {P st f F} (h : InvX P st f) (hF : st.fr f = some F) (hT : FT P F) : Inv P st :=
  ⟨h.s, fun g G hG => by
    by_cases e : g = f
    · subst e; rw [hF] at hG; cases hG; exact hT
    · exact h.t g G e hG, h.x, h.g⟩

/-- everything about one running frame that steps -/
theorem InvX.edit {P st st' f F F'} (h : InvX P st f) (hF : st.fr f = some F) (ha : F.cur.act = true) (hc : F'.cur.act = true)
    (hs : SInv st') (hfr : st'.fr = upd st.fr f (some F')) (hsf : SameF F F') (hcx : F'.cx = F.cx) (hsh : F'.sh = F.sh)
    (htab : ∀ z n, z < st.nx → st'.tab z = some n → st.tab z = some n ∧ ChK st st' n)
    (hpb : ∀ cl m, F.cx = .fn cl m → (∀ P ∈ F.pids, ∀ n, st'.tab P = some n → ∃ al lk dt, .nam n.nm .par al lk dt P none ∈ F'.ents) ∨
      ((∃ σ, F'.cur = .sg σ) ∧ ∀ e ∈ F'.ents, e.isPar = true))
    (hX : FX F') : InvX P st' f := by
  refine ⟨hs, ?_, ?_, h.g.edit h.s h.t hF ha hc hfr hsf hcx hsh htab hpb⟩
  · rw [hfr]; intro g G e hG; rw [upd_ne _ _ _ e] at hG; exact h.t g G e hG
  · rw [hfr]; exact fr_cases hX fun g G _ hG => h.x g G hG
theorem Inv.edit {P st st' f F F'} (h : Inv P st) (hF : st.fr f = some F) (ha : F.cur.act = true) (hc : F'.cur.act = true)
    (hs : SInv st') (hfr : st'.fr = upd st.fr f (some F')) (hsf : SameF F F') (hcx : F'.cx = F.cx) (hsh : F'.sh = F.sh)
    (htab : ∀ z n, z < st.nx → st'.tab z = some n → st.tab z = some n ∧ ChK st st' n)
    (hpb : ∀ cl m, F.cx = .fn cl m → (∀ P ∈ F.pids, ∀ n, st'.tab P = some n → ∃ al lk dt, .nam n.nm .par al lk dt P none ∈ F'.ents) ∨
      ((∃ σ, F'.cur = .sg σ) ∧ ∀ e ∈ F'.ents, e.isPar = true))
    (hT : FT P F') (hX : FX F') : Inv P st' :=
  ((h.open f).edit hF ha hc hs hfr hsf hcx hsh htab hpb hX).close (by rw [hfr, upd_same]) hT

/-- the usual way to get `hpb`: the parameters are still there -/
theorem pbKeep {st st' : State} {f : Nat} {F F' : Frame} (h : GInv st) (hs : SInv st) (hF : st.fr f = some F)
    (htab : ∀ z n, z < st.nx → st'.tab z = some n → st.tab z = some n ∧ ChK st st' n)
    (hp : ∀ x al lk dt id, .nam x .par al lk dt id none ∈ F.ents → ∃ dt', .nam x .par al lk dt' id none ∈ F'.ents)
    (hn : (∃ σ, F.cur = .sg σ) → (∀ e ∈ F.ents, e.isPar = true) → False) :
    ∀ cl m, F.cx = .fn cl m → (∀ P ∈ F.pids, ∀ n, st'.tab P = some n → ∃ al lk dt, .nam n.nm .par al lk dt P none ∈ F'.ents) ∨
      ((∃ σ, F'.cur = .sg σ) ∧ ∀ e ∈ F'.ents, e.isPar = true) := by
  intro cl m hcx
  rcases h.pb f F hF cl m hcx with a | ⟨a, b⟩
  · refine .inl fun P hP n hn => ?_
    obtain ⟨al, lk, dt, q⟩ := a P hP n (htab P n (hs.pidN hF hP).1 hn).1
    obtain ⟨dt', q⟩ := hp _ _ _ _ _ q
    exact ⟨al, lk, dt', q⟩
  · exact (hn a b).elim
theorem ChK.same {st st' : State} (e : st'.tab = st.tab) (n) : ChK st st' n := fun y _ ny h => ⟨ny, by rw [e]; exact h, rfl, rfl, rfl⟩

def REnt.isMark : REnt → Bool | .blk _ => true | .tr _ _ => true | .dm _ => true | _ => false
theorem mark_not {e : REnt} (h : e.isMark = true) : (∀ x, e.isNam x = false) ∧ e.eid = none ∧ e.isPar = false := by
  cases e <;> simp_all [REnt.isMark, REnt.isNam, REnt.eid, REnt.isPar]

/-- entries apart from marks are the same -/
def REnt.isMk : REnt → Bool | .blk _ => true | .tr _ _ => true | _ => false
theorem mk_mark {e : REnt} (h : e.isMk = true) : e.isMark = true ∧ e.isDm = false := by
  cases e <;> simp_all [REnt.isMark, REnt.isMk, REnt.isDm]
def Shape (es es' : List REnt) : Prop := es' = es ∨ (∃ k, k.isMk = true ∧ es' = k :: es) ∨ (∃ k, k.isMark = true ∧ es = k :: es') ∨
  ∃ k k' r, k.isMark = true ∧ k'.isMk = true ∧ es = k :: r ∧ es' = k' :: r

theorem Shape.mem {es es' e} (h : Shape es es') (he : e.isMark = false) : e ∈ es' ↔ e ∈ es := by
  rcases h with rfl | ⟨k, a, rfl⟩ | ⟨k, a, rfl⟩ | ⟨k, k', r, a, b, rfl, rfl⟩ <;> grind [mk_mark]
theorem Shape.same {es es'} (h : Shape es es') : Same es es' := by
  refine ⟨?_, ?_, ?_, ?_⟩
  · intro x kd al lk dt id pk he; exact ⟨dt, (h.mem rfl).1 he⟩
  · intro x kd al lk dt id pk he _; exact ⟨dt, (h.mem rfl).2 he⟩
  · intro s lk ids cn he; exact ⟨cn, (h.mem rfl).1 he⟩
  · intro s lk ids cn he; exact ⟨cn, (h.mem rfl).2 he⟩
theorem Shape.nms {es es'} (h : Shape es es') (p : es.Pairwise NmDist) : es'.Pairwise NmDist := by
  have t : ∀ k r, k.isMark = true → r.Pairwise NmDist → (k :: r).Pairwise NmDist := fun k r a b =>
    List.pairwise_cons.2 ⟨fun e _ x hx => (by rw [(mark_not a).1] at hx; cases hx), b⟩
  rcases h with rfl | ⟨k, a, rfl⟩ | ⟨k, a, rfl⟩ | ⟨k, k', r, a, b, rfl, rfl⟩
  · exact p
  · exact t _ _ (mk_mark a).1 p
  · exact (List.pairwise_cons.1 p).2
  · exact t _ _ (mk_mark b).1 (List.pairwise_cons.1 p).2
theorem Shape.ord {es es'} (h : Shape es es') (p : es.Pairwise IdGt) : es'.Pairwise IdGt := by
  have t : ∀ k r, k.isMark = true → r.Pairwise IdGt → (k :: r).Pairwise IdGt := fun k r a b =>
    List.pairwise_cons.2 ⟨fun e _ x hx => (by rw [(mark_not a).2.1] at hx; cases hx), b⟩
  rcases h with rfl | ⟨k, a, rfl⟩ | ⟨k, a, rfl⟩ | ⟨k, k', r, a, b, rfl, rfl⟩
  · exact p
  · exact t _ _ (mk_mark a).1 p
  · exact (List.pairwise_cons.1 p).2
  · exact t _ _ (mk_mark b).1 (List.pairwise_cons.1 p).2
theorem Shape.eid {es es'} (h : Shape es es') {n} (p : ∀ e ∈ es, ∀ i, e.eid = some i → i < n) : ∀ e ∈ es', ∀ i, e.eid = some i → i < n := by
  intro e he i hi
  by_cases hm : e.isMark = true
  · rw [(mark_not hm).2.1] at hi; cases hi
  · exact p e ((h.mem (by simpa using hm)).1 he) i hi

theorem LStep.shape {pol cz c es c' es'} (h : LStep pol cz c es c' es') : Shape es es' ∧ c.act = true ∧ c'.act = true ∧
    ((∃ σ, c = .sg σ) → (∀ e ∈ es, e.isPar = true) → False) := by
  cases h
  case dmGo r h =>
    refine ⟨.inr (.inr (.inl ⟨_, rfl, rfl⟩)), rfl, ?_, fun _ h => by simp [REnt.isPar] at h⟩
    cases r <;> simp only [RRet.out, Option.some.injEq, reduceCtorEq] at h <;> subst h <;> rfl
  case dmErr r l =>
    refine ⟨.inr (.inr (.inl ⟨_, rfl, rfl⟩)), rfl, ?_, fun _ h => by simp [REnt.isPar] at h⟩
    cases r <;> rfl
  case trErr => exact ⟨.inr (.inr (.inr ⟨_, _, _, rfl, rfl, rfl, rfl⟩)), rfl, rfl, fun _ h => by simp [REnt.isPar] at h⟩
  case scpCan => exact ⟨.inl rfl, rfl, rfl, fun _ h => by simp [REnt.isPar] at h⟩
  all_goals first
    | exact ⟨.inl rfl, rfl, rfl, fun ⟨σ, h⟩ => by cases h⟩
    | exact ⟨.inl rfl, rfl, rfl, fun _ h => by simp [REnt.isPar] at h⟩
    | exact ⟨.inr (.inl ⟨_, rfl, rfl⟩), rfl, rfl, fun ⟨σ, h⟩ => by cases h⟩
    | exact ⟨.inr (.inr (.inl ⟨_, rfl, rfl⟩)), rfl, rfl, fun _ h => by simp [REnt.isPar] at h⟩

def CT (P : Prog) (cx : Ctx) : RCur → List REnt → Prop
  | .run s, es => J0 P cx (.run s) (ers es)
  | .sg σ, es => J0 P cx (.sg σ.s) (ers es)
  | _, _ => True
theorem J.blkUp' {P cx σ k S} (h : J0 P cx (.sg σ) (.blk k :: S)) (hs : σ ≠ .go) : J0 P cx (.sg σ) S := by
  cases h with
  | blkGo a => exact absurd rfl hs
  | blkUp a b => exact b
theorem RSig.s_go {σ : RSig} : σ.s = .go ↔ σ = .go := by cases σ <;> simp [RSig.s]
theorem LStep.typed {P pol cz cx c es c' es'} (h : LStep pol cz c es c' es') (hT : CT P cx c es) : CT P cx c' es' := by
  cases h
  case done => cases hT with | hyp a => exact a.elim | done a => exact a
  case acc => cases hT with | hyp a => exact a.elim | acc _ a => exact a
  case block => cases hT with | hyp a => exact a.elim | block a => exact a
  case tr => cases hT with | hyp a => exact a.elim | tr a => exact a
  case throw => cases hT with | hyp a => exact a.elim | throw a => exact a
  case brl => cases hT with | hyp a => exact a.elim | br a b => exact a
  case brr => cases hT with | hyp a => exact a.elim | br a b => exact b
  case loopx => exact (J.unroll hT).1
  case loopi => exact (J.unroll hT).2
  case chkOk => cases hT with | hyp a => exact a.elim | chk a b c => exact a
  case chkErr => cases hT with | hyp a => exact a.elim | chk a b c => exact b
  case chkCan => cases hT with | hyp a => exact a.elim | chk a b c => exact c
  case scpCan => cases hT with | scp a b c => exact .scp (c rfl) (fun e => by cases e) (fun e => by cases e)
  case blkGo => cases hT with | blkGo a => exact a | blkUp a b => exact absurd rfl a
  case blkUp σ k hs => exact J.blkUp' hT (fun e => hs (RSig.s_go.1 e))
  case trGo => cases hT with | trGo a => exact a
  case trErr => cases hT with | trErr a => exact a
  case trCan => cases hT with | trCan a => exact a
  case dmGo r ho =>
    cases hT with
    | dmGo a => cases r <;> simp only [RRet.out, Option.some.injEq, reduceCtorEq] at ho <;> subst ho <;> exact a
  case dmErr r l =>
    cases hT with
    | dmErr a =>
      obtain ⟨τ, h1, h2⟩ := bad_s pol r l
      rw [h1]; unfold CT; simp only; rw [h2]; exact a

theorem Shape.fx {F : Frame} {es' c'} (h : Shape F.ents es') (hX : FX F)
    (hc : c'.isCan = true → F.sh = false ∧ NoDm es') : FX { F with cur := c', ents := es' } := by
  have hsub : ∀ e ∈ es', e.isDm = true → e ∈ F.ents := by
    intro e he hd
    by_cases hk : e.isMark = true
    · rcases h with rfl | ⟨k, a, rfl⟩ | ⟨k, a, b⟩ | ⟨k, k', r, a, b, h1, rfl⟩
      · exact he
      · rcases List.mem_cons.1 he with rfl | he
        · rw [(mk_mark a).2] at hd; cases hd
        · exact he
      · rw [b]; exact List.mem_cons_of_mem _ he
      · rcases List.mem_cons.1 he with rfl | he
        · rw [(mk_mark b).2] at hd; cases hd
        · rw [h1]; exact List.mem_cons_of_mem _ he
    · exact (h.mem (by simpa using hk)).1 he
  have dcd : ∀ e : REnt, e.isDmCan = true → e.isDm = true := by
    intro e h; unfold REnt.isDmCan at h; split at h
    · rfl
    · cases h
  have push : ∀ k r, k.isMark = true → k.isDm = false → r.Pairwise Rx → (k :: r).Pairwise Rx := fun k r a b c =>
    List.pairwise_cons.2 ⟨fun e _ => ⟨fun h => (by rw [(mark_not a).2.2] at h; cases h), fun h => (by rw [dcd k h] at b; cases b)⟩, c⟩
  refine ⟨?_, fun e he hd => hX.dc e (hsub e he (dcd e hd)) hd, fun r he => hX.nb r (hsub _ he rfl),
    fun x al lk dt id pk he => hX.pn x al lk dt id pk ((h.mem rfl).1 he), hc⟩
  have p := hX.rx
  rcases h with rfl | ⟨k, a, rfl⟩ | ⟨k, a, b⟩ | ⟨k, k', r, a, b, h1, rfl⟩
  · exact p
  · exact push _ _ (mk_mark a).1 (mk_mark a).2 p
  · rw [b] at p; exact (List.pairwise_cons.1 p).2
  · rw [h1] at p; exact push _ _ (mk_mark b).1 (mk_mark b).2 (List.pairwise_cons.1 p).2

theorem dcd {e : REnt} (h : e.isDmCan = true) : e.isDm = true := by
  unfold REnt.isDmCan at h; split at h
  · rfl
  · cases h

theorem LStep.can {pol} {F : Frame} {c es} {cz : Prop} (hz : cz → F.sh = false ∧ NoDm F.ents) (h : LStep pol cz F.cur F.ents c es) (hX : FX F) : c.isCan = true → F.sh = false ∧ NoDm es := by
  intro hc
  have h1 := hX.can
  have h2 := hX.dc
  have h3 := hX.rx
  generalize F.cur = c₀ at h h1
  generalize F.ents = e₀ at h h1 h2 h3 hz
  cases h
  case chkCan h => exact hz h
  case scpCan h => exact hz h
  case blkUp => have := h1 hc; exact ⟨this.1, fun e he => this.2 e (List.mem_cons_of_mem _ he)⟩
  case trCan => have := h1 rfl; exact ⟨this.1, fun e he => this.2 e (List.mem_cons_of_mem _ he)⟩
  case dmGo r ho =>
    rw [List.pairwise_cons] at h3
    cases r <;> simp only [RRet.out, Option.some.injEq, reduceCtorEq] at ho <;> subst ho
    · rename_i σ; cases σ <;> simp [RCur.isCan] at hc
      exact ⟨h2 _ List.mem_cons_self rfl, fun e he => (h3.1 e he).2 rfl⟩
    · simp [RCur.isCan] at hc
  case dmErr r l =>
    rw [List.pairwise_cons] at h3
    cases r <;> simp only [RRet.bad] at hc
    · rename_i σ; cases σ <;> simp [RSig.cmb, RCur.isCan] at hc
      exact ⟨h2 _ List.mem_cons_self rfl, fun e he => (h3.1 e he).2 rfl⟩
    · simp [RCur.isCan] at hc
    · simp [RCur.isCan] at hc
  all_goals simp [RCur.isCan] at hc

theorem Inv.loc {P pol st} (h : Inv P st) {f F c es} (hF : st.fr f = some F) (hl : LStep pol (Canc st F) F.cur F.ents c es) :
    Inv P (setF st f { F with cur := c, ents := es }) := by
  obtain ⟨hs, ha, hc, hn⟩ := hl.shape
  have hX := h.x f F hF
  have hT := h.t f F hF
  have hck : ∀ z n, z < st.nx → st.tab z = some n → st.tab z = some n ∧ ChK st (setF st f { F with cur := c, ents := es }) n :=
    fun z n _ hz => ⟨hz, ChK.same rfl n⟩
  refine h.edit hF ha hc (h.s.edit hF ha hc hs.same (hs.nms (h.s.nms f F hF)) (hs.ord (h.s.ord f F hF)) (Nat.le_refl _) (hs.eid (h.s.eidN f F hF)))
    rfl ⟨rfl, rfl, rfl⟩ rfl rfl hck (pbKeep h.g h.s hF hck (fun x al lk dt id he => ⟨dt, (hs.mem rfl).2 he⟩) hn) ?_ ?_
  · have := hl.typed (P := P) (cx := F.cx) (by unfold FT at hT; unfold CT; split <;> simp_all)
    unfold FT; unfold CT at this
    cases c <;> simp_all [RCur.act]
  · exact hs.fx hX (hl.can (fun h => ⟨h.1, h.2.1⟩) hX)

theorem SInv.rtN {st} (h : SInv st) : ∀ z n, st.tab z = some n → n.rt ≤ z := by
  intro z
  induction z using Nat.strongRecOn with
  | ind z ih =>
    intro n hn
    rcases h.par z n hn with ⟨_, a⟩ | ⟨y, ny, _, a, b, c⟩
    · omega
    · have := ih y a ny b; rw [c.1]; omega

theorem ok_rt {st f F} (h : SInv st) (hF : st.fr f = some F) {x p m} (ho : Ok (ers F.ents) x p m) :
    ∃ y ny, look F.ents x = some y ∧ st.tab y = some ny ∧ ny.hm = f ∧ ny.nm = x ∧ Cov ny.al (p, m) ∧
      ∀ e ∈ F.ents, ∀ l ∈ e.lks, l.1 = ny.nm → ¬ Clash (p, m) l.2 := by
  obtain ⟨⟨kd, al, lk, dt, h1, h2⟩, h3⟩ := ho
  obtain ⟨dt', id, pk, h4, -⟩ := ers_nam h1
  obtain ⟨n, a, b, c, d, -⟩ := h.nmd f F hF _ _ _ _ _ _ _ h4
  refine ⟨id, n, look_of (h.nms f F hF) h4, a, b, c, d ▸ h2, ?_⟩
  rw [c]; exact ers_lks (P := fun l => l.1 = x → ¬ Clash (p, m) l.2) h3

theorem args_rt {st f F} (h : SInv st) (hF : st.fr f = some F) : ∀ {args}, OkArgs (ers F.ents) args → RArgs st f F args
  | [], _ => ⟨by simp, .nil⟩
  | A :: as, ⟨a, b, c⟩ => by
    have r := args_rt h hF c
    refine ⟨?_, List.pairwise_cons.2 ⟨b, r.dis⟩⟩
    intro B hB
    rcases List.mem_cons.1 hB with rfl | hB
    · exact ok_rt h hF a
    · exact r.ok B hB

/-! table shape of one frame under the operations that are used -/
structure RX (F : Frame) (es : List REnt) : Prop where
  rx : es.Pairwise Rx
  dc : ∀ e ∈ es, e.isDmCan = true → F.sh = false
  nb : ∀ r, .dm r ∈ es → r.out ≠ none
  pn : ∀ x al lk dt id pk, .nam x .par al lk dt id pk ∈ es → dt = none
theorem FX.r {F} (h : FX F) : RX F F.ents := ⟨h.rx, h.dc, h.nb, h.pn⟩
theorem RX.fx {F es F'} (h : RX F es) (e : F'.ents = es) (s : F'.sh = F.sh) (hc : F'.cur.isCan = true → F'.sh = false ∧ NoDm F'.ents) : FX F' :=
  ⟨e ▸ h.rx, by rw [e, s]; exact h.dc, by rw [e]; exact h.nb, by rw [e]; exact h.pn, hc⟩
theorem RX.sub {F es es'} (h : RX F es) (s : es'.Sublist es) : RX F es' :=
  ⟨h.rx.sublist s, fun e he => h.dc e (s.subset he), fun r he => h.nb r (s.subset he), fun _ _ _ _ _ _ he => h.pn _ _ _ _ _ _ (s.subset he)⟩
theorem RX.push {F es e} (h : RX F es) (p : e.isPar = false) (d : e.isDm = false) : RX F (e :: es) := by
  refine ⟨List.pairwise_cons.2 ⟨fun e' _ => ⟨fun h => (by rw [p] at h; cases h), fun h => (by rw [dcd h] at d; cases d)⟩, h.rx⟩, ?_, ?_, fun x al lk dt id pk he => (List.mem_cons.1 he).elim (fun e => by subst e; cases p) (h.pn _ _ _ _ _ _)⟩
  · intro e' he hd; rcases List.mem_cons.1 he with rfl | he
    · rw [dcd hd] at d; cases d
    · exact h.dc e' he hd
  · intro r he; rcases List.mem_cons.1 he with rfl | he
    · cases d
    · exact h.nb r he
theorem RX.pushDm {F es r} (h : RX F es) (hr : r.out ≠ none) (hc : ∀ l, r = .sig (.can l) → F.sh = false ∧ NoDm es) : RX F (.dm r :: es) := by
  have key : (REnt.dm r).isDmCan = true → F.sh = false ∧ NoDm es := by
    intro h'; unfold REnt.isDmCan at h'; split at h'
    · rename_i l e; cases e; exact hc _ rfl
    · cases h'
  refine ⟨List.pairwise_cons.2 ⟨fun e' he => ⟨fun h => (by cases h), fun h => (key h).2 e' he⟩, h.rx⟩, ?_, ?_, fun x al lk dt id pk he => (List.mem_cons.1 he).elim (fun e => by cases e) (h.pn _ _ _ _ _ _)⟩
  · intro e' he hd; rcases List.mem_cons.1 he with rfl | he
    · exact (key hd).1
    · exact h.dc e' he hd
  · intro r' he; rcases List.mem_cons.1 he with e | he
    · cases e; exact hr
    · exact h.nb r' he
theorem RX.map {F es} (h : RX F es) (g : REnt → REnt) (p : ∀ e, (g e).isPar = e.isPar) (d : ∀ e, (g e).isDm = e.isDm) (q : ∀ e r, g e = .dm r → e = .dm r)
    (w : ∀ e x al lk dt id pk, g e = .nam x .par al lk dt id pk → ∃ dt', e = .nam x .par al lk dt' id pk ∧ (dt' = none → dt = none)) : RX F (es.map g) := by
  have c : ∀ e, (g e).isDmCan = true → e.isDmCan = true := by
    intro e h; have h2 := h; unfold REnt.isDmCan at h2; split at h2
    · rename_i l e1; rw [q _ _ e1]; rfl
    · cases h2
  refine ⟨List.pairwise_map.2 (h.rx.imp fun {a b} w => ⟨by rw [p, p]; exact w.1, fun h => by rw [d]; exact w.2 (c _ h)⟩), ?_, ?_, ?_⟩
  · intro e he hd; obtain ⟨e', a, rfl⟩ := List.mem_map.1 he; exact h.dc e' a (c _ hd)
  · intro r he; obtain ⟨e', a, b⟩ := List.mem_map.1 he; rw [q _ _ b] at a; exact h.nb r a
  · intro x al lk dt id pk he; obtain ⟨e', a, b⟩ := List.mem_map.1 he; obtain ⟨dt', r, t⟩ := w _ _ _ _ _ _ _ b; subst r; exact t (h.pn _ _ _ _ _ _ a)

/-! names that begin and end -/

theorem InvX.own {P st f F x dt c} (h : InvX P st f) (hF : st.fr f = some F) (ha : F.cur.act = true) (hr : ∃ s, F.cur = .run s) (hc : c.act = true) (hcc : c.isCan = false)
    (hx : ∀ e ∈ F.ents, e.isNam x = false) : InvX P (ownF st f F x dt c) f := by
  have hs : SInv (ownF st f F x dt c) := by
    refine h.s.push (n := ownN f F st.nx x) (kd := .own) (al := [([], .mut)]) (lk := []) hF ha hc rfl rfl rfl hx ⟨rfl, rfl, rfl, rfl⟩ (by simp) (.inl ⟨rfl, rfl, rfl⟩) (.inl ⟨rfl, rfl⟩) ?_
    intro z nz hz _ e
    have := h.s.rtN z nz hz; have := h.s.tabN z nz hz
    simp only [ownN] at e; omega
  have ht : ∀ z n, z < st.nx → (ownF st f F x dt c).tab z = some n → st.tab z = some n ∧ ChK st (ownF st f F x dt c) n := by
    intro z n hz hn
    refine ⟨by simp only [ownF] at hn; rwa [upd_ne _ _ _ (Nat.ne_of_lt hz)] at hn, fun y _ ny hy => ⟨ny, ?_, rfl, rfl, rfl⟩⟩
    simp only [ownF]; rw [upd_ne _ _ _ (Nat.ne_of_lt (h.s.tabN y ny hy))]; exact hy
  refine h.edit (F' := { F with cur := c, ents := .nam x .own [([], .mut)] [] dt st.nx none :: F.ents }) hF ha hc hs rfl ⟨rfl, rfl, rfl⟩ rfl rfl ht ?_ ?_
  · refine pbKeep h.g h.s hF ht (fun x al lk dt id he => ⟨dt, List.mem_cons_of_mem _ he⟩) ?_
    rintro ⟨σ, e⟩; obtain ⟨s, e'⟩ := hr; rw [e] at e'; cases e'
  · exact ((h.x f F hF).r.push rfl rfl).fx rfl rfl (fun h => by simp only at h; rw [hcc] at h; cases h)

/-- a name that isn't a parameter ends; nothing waits for it -/
theorem InvX.rel {P st f F x c kd al lk dt id} (h : InvX P st f) (hF : st.fr f = some F) (ha : F.cur.act = true) (hc : c.act = true)
    (hcc : c.isCan = true → F.sh = false ∧ NoDm F.ents)
    (he : .nam x kd al lk dt id none ∈ F.ents) (hkd : kd ≠ .par) (hl : NoLock x (ers F.ents)) : InvX P (relF st f F x id c) f := by
  have hl' := ers_lks (P := fun l => l.1 ≠ x) hl
  have hs : SInv (relF st f F x id c) := h.s.rel hF ha hc he hkd hl' rfl rfl rfl
  obtain ⟨n0, n1, n2, n3, -⟩ := h.s.nmd f F hF _ _ _ _ _ _ _ he
  have hD := h.s.childless hF ha n1 n2 (by rw [n3]; exact hl')
  have ht : ∀ z n, z < st.nx → (relF st f F x id c).tab z = some n → st.tab z = some n ∧ ChK st (relF st f F x id c) n := by
    intro z n hz hn
    simp only [relF] at hn
    have hne : z ≠ id := by rintro rfl; rw [upd_same] at hn; cases hn
    rw [upd_ne _ _ _ hne] at hn
    refine ⟨hn, fun y hy ny hny => ⟨ny, ?_, rfl, rfl, rfl⟩⟩
    simp only [relF]; rw [upd_ne]; exact hny
    rintro rfl; exact hD z n hn hy
  refine h.edit (F' := { F with cur := c, ents := rrm x F.ents }) hF ha hc hs rfl ⟨rfl, rfl, rfl⟩ rfl rfl ht ?_ ?_
  · refine pbKeep h.g h.s hF ht ?_ ?_
    · intro x' al' lk' dt' id' he'
      refine ⟨dt', mem_rrm.2 ⟨he', ?_⟩⟩
      simp only [REnt.isNam, beq_eq_false_iff_ne]
      rintro rfl
      have := mem_dis (h.s.nms f F hF) he he' x (by simp [REnt.isNam]) (by simp [REnt.isNam])
      simp only [REnt.nam.injEq] at this; exact hkd this.2.1
    · intro _ hp; have := hp _ he; cases kd <;> simp_all [REnt.isPar]
  · exact ((h.x f F hF).r.sub List.filter_sublist).fx rfl rfl (fun h => ⟨(hcc h).1, fun e he => (hcc h).2 e (mem_rrm.1 he).1⟩)

/-- the frame `f`'s entry after giving -/
theorem InvX.give {P st f F gv st₁ F₁ og S' ow s} (h : InvX P st f) (hF : st.fr f = some F) (hr : F.cur = .run s) (hg : RGive st f F gv st₁ F₁ og)
    (hj : SGive (ers F.ents) gv S' ow) : InvX P st₁ f ∧ st₁.fr f = some F₁ ∧ F₁ = { F with ents := F₁.ents } ∧ ers F₁.ents = S' ∧
      og.map (fun q => (q.1, q.2.map (·.2))) = ow ∧ st₁.nx = st.nx := by
  cases hg with
  | no => cases hj; exact ⟨h, hF, rfl, rfl, rfl, rfl⟩
  | yes he =>
    rename_i a y al lk dt id pk
    cases hj with
    | yes h1 h2 =>
      obtain ⟨dt', id', pk', h3, h4⟩ := ers_nam h1
      have := mem_dis (h.s.nms f F hF) he h3 y (by simp [REnt.isNam]) (by simp [REnt.isNam])
      simp only [REnt.nam.injEq] at this
      obtain ⟨_, _, _, _, rfl, _, _⟩ := this
      have hpk : pk = none := by obtain ⟨_, _, _, _, _, q⟩ := h.s.nmd f F hF _ _ _ _ _ _ _ he; exact q.2.2.1
      subst hpk
      refine ⟨h.rel hF (by rw [hr]; rfl) (by rw [hr]; rfl) (by rw [hr]; simp [RCur.isCan]) he (by simp) h2, ?_, rfl, ers_rm _ _, by rw [h4]; rfl, rfl⟩
      simp [relF, upd_same]

theorem Inv.logs {P st st'} (h : Inv P st) (a : st'.fr = st.fr) (b : st'.tab = st.tab) (c : st'.nx = st.nx) : Inv P st' := by
  obtain ⟨fr, tab, nx, _, _, _, _⟩ := st
  obtain ⟨fr', tab', nx', _, _, _, _⟩ := st'
  simp only at a b c; subst a; subst b; subst c
  obtain ⟨⟨s1, s2, s3, s4, s5, s6, s7, s8, s9, s10, s11, s12, s13, s14⟩, t, x, ⟨g1, g2, g3, g4⟩⟩ := h
  exact ⟨⟨s1, s2, s3, s4, s5, s6, s7, s8, s9, s10, s11, s12, s13, s14⟩, t, x, ⟨g1, g2, g3, g4⟩⟩

/-- the parent and the new frame, both not yet looked at -/
theorem InvX.launched {P st f F F' args fs H} (h : InvX P st f) (hF : st.fr f = some F) (ha : F.cur.act = true) (hrun : ∃ s, F.cur = .run s)
    (hr : RArgs st f F args)
    (hs : SInv (launch st f F.ents F' args fs H)) (hsf : SameF F F') (hcx : F'.cx = F.cx) (hsh : F'.sh = F.sh)
    (hpar : ∀ x al lk dt id, .nam x .par al lk dt id none ∈ F.ents → .nam x .par al lk dt id none ∈ F'.ents)
    (hH : H.ents = rpents (st.nx + 1) args) (hHc : H.cur.act = true) (hHcan : H.cur.isCan = false)
    (hHfn : ∀ cl m, H.cx = .fn cl m → H.pids = pidsOf (st.nx + 1) args ∧ H.up = .call f ∧ ∃ x lk' k lk, F'.cur = .wait st.nx (.bind x m lk' k) lk ∧
      ∀ A ∈ args, (∀ a ∈ ral cl A.a, MLe a.2 A.m) ∧ ∀ a ∈ ral cl A.a, (A.y, (A.p ++ a.1, a.2)) ∈ lk')
    (hw : ∀ k r lk, F'.cur = .wait k r lk → k = st.nx ∧ F'.ents = F.ents ∧ ∃ x m lk' k' cl, r = .bind x m lk' k' ∧ H.cx = .fn cl m)
    (hHsh : ∀ g, H.up = .call g → H.sh = false → g = f ∧ F.sh = false ∧ NoDm F'.ents)
    (hX : FX F') (hT : FT P F') : InvX P (launch st f F.ents F' args fs H) st.nx := by
  have hlt := h.s.frN f F hF
  have frf : (launch st f F.ents F' args fs H).fr f = some F' := by simp only [launch]; rw [upd_ne _ _ _ (Nat.ne_of_lt hlt), upd_same]
  have frn : (launch st f F.ents F' args fs H).fr st.nx = some H := by simp only [launch]; rw [upd_same]
  have fro : ∀ g G, g ≠ f → st.fr g = some G → (launch st f F.ents F' args fs H).fr g = some G := fun g G e hG => by
    simp only [launch]; rw [upd_ne _ _ _ (Nat.ne_of_lt (h.s.frN g G hG)), upd_ne _ _ _ e]; exact hG
  have fr' : ∀ g G, (launch st f F.ents F' args fs H).fr g = some G → (g = st.nx ∧ G = H) ∨ (g = f ∧ G = F') ∨ (g ≠ f ∧ g ≠ st.nx ∧ st.fr g = some G) := by
    intro g G hG
    by_cases e : g = st.nx
    · subst e; rw [frn] at hG; cases hG; exact .inl ⟨rfl, rfl⟩
    · by_cases e' : g = f
      · subst e'; rw [frf] at hG; cases hG; exact .inr (.inl ⟨rfl, rfl⟩)
      · simp only [launch] at hG; rw [upd_ne _ _ _ e, upd_ne _ _ _ e'] at hG; exact .inr (.inr ⟨e', e, hG⟩)
  have ht : ∀ z, z < st.nx → (launch st f F.ents F' args fs H).tab z = st.tab z := fun z hz => addArgs_old hz
  have ck : ∀ n, (∃ z, st.tab z = some n) → ChK st (launch st f F.ents F' args fs H) n := fun n _ y _ ny hy =>
    ⟨ny, by rw [ht y (h.s.tabN y ny hy)]; exact hy, rfl, rfl, rfl⟩
  have hHx : RX H H.ents := by
    rw [hH]
    have np : ∀ e ∈ rpents (st.nx + 1) args, e.isPar = true ∧ e.isDm = false := by
      intro e he; simp only [rpents, List.mem_map] at he; obtain ⟨_, _, rfl⟩ := he; exact ⟨rfl, rfl⟩
    refine ⟨List.pairwise_of_forall_mem_list fun a ha b hb => ⟨fun _ => (np b hb).1, fun hd => (np b hb).2⟩, ?_, ?_, ?_⟩
    · intro e he hd; have := (np e he).2; rw [dcd hd] at this; cases this
    · intro r he; have := (np _ he).2; cases this
    · intro x al lk dt id pk he; simp only [rpents, List.mem_map] at he; obtain ⟨_, _, e⟩ := he; cases e; rfl
  have fnk : ∀ (j : Nat) (J J' : Frame), st.fr j = some J → J'.up = J.up → J'.cx = J.cx → J'.pids = J.pids → ∀ cl m, J'.cx = .fn cl m →
    ∃ g G x lk' k lk, J'.up = .call g ∧ (launch st f F.ents F' args fs H).fr g = some G ∧ G.cur = .wait j (.bind x m lk' k) lk ∧
    (∀ P ∈ J'.pids, ∀ n, (launch st f F.ents F' args fs H).tab P = some n → (∀ a ∈ ral cl n.nm, Cov n.al a) ∧ Link (launch st f F.ents F' args fs H) g lk' { n with al := ral cl n.nm }) ∧
    ∀ e ∈ G.ents, ∀ i, e.eid = some i → i < j := by
    intro j J J' hJ u1 u2 u3 cl m hcx
    obtain ⟨g, G, x, lk', k, lk, e1, e2, e3, e4, e5⟩ := h.g.fn j J hJ cl m (by rw [← u2]; exact hcx)
    have hgf : g ≠ f := by rintro rfl; rw [hF] at e2; cases e2; rw [e3] at ha; simp [RCur.act] at ha
    refine ⟨g, G, x, lk', k, lk, by rw [u1]; exact e1, fro g G hgf e2, e3, fun P hP n hn => ?_, e5⟩
    rw [u3] at hP
    rw [ht P (h.s.pidN hJ hP).1] at hn
    obtain ⟨c, d⟩ := e4 P hP n hn
    exact ⟨c, d.keep (ck n ⟨P, hn⟩)⟩
  refine ⟨hs, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro g G e hG
    rcases fr' g G hG with ⟨a, _⟩ | ⟨rfl, rfl⟩ | ⟨a, _, b⟩
    · exact absurd a e
    · exact hT
    · exact h.t g G a b
  · intro g G hG
    rcases fr' g G hG with ⟨_, rfl⟩ | ⟨rfl, rfl⟩ | ⟨a, _, b⟩
    · exact hHx.fx rfl rfl (fun e => by rw [hHcan] at e; cases e)
    · exact hX
    · exact h.x g G b
  · intro j J hJ cl m hcx'
    rcases fr' j J hJ with ⟨rfl, rfl⟩ | ⟨rfl, rfl⟩ | ⟨a, _, b⟩
    · obtain ⟨e1, e2, x, lk', k, lk, e3, e4⟩ := hHfn cl m hcx'
      refine ⟨f, F', x, lk', k, lk, e2, frf, e3, ?_, ?_⟩
      · intro P hP n hn
        rw [e1] at hP
        obtain ⟨i, A, rfl, hi⟩ := mem_pidsOf.1 hP
        obtain ⟨y, ny, q1, q2, q3, q4⟩ := addArgs_get (hm := st.nx) (fs := fs) hr hi
        have hn' : addArgs st F.ents st.nx fs args (st.nx + 1 + i) = some n := hn
        rw [q4] at hn'; cases hn'
        obtain ⟨w1, w2⟩ := e4 A (List.mem_of_getElem? hi)
        refine ⟨fun a ha => ⟨([], A.m), by simp [kid], List.nil_prefix, w1 a ha⟩, y, ny.ch, ny, A.p, rfl, ?_, q2, rfl, fun a ha => ?_⟩
        · rw [ht y (h.s.tabN y ny q1)]; exact q1
        · rw [q3]; exact w2 a ha
      · obtain ⟨_, e5, _⟩ := hw _ _ _ e3
        rw [e5]; exact h.s.eidN f F hF
    · exact fnk j F _ hF hsf.up hcx hsf.pids cl m hcx'
    · exact fnk j J J b rfl rfl rfl cl m hcx'
  · intro j J hJ cl m hcx'
    rcases fr' j J hJ with ⟨rfl, rfl⟩ | ⟨rfl, rfl⟩ | ⟨a, _, b⟩
    · refine .inl fun P hP n hn => ?_
      rw [(hHfn cl m hcx').1] at hP
      obtain ⟨i, A, rfl, hi⟩ := mem_pidsOf.1 hP
      obtain ⟨y, ny, q1, q2, q3, q4⟩ := addArgs_get (hm := st.nx) (fs := fs) hr hi
      have hn' : addArgs st F.ents st.nx fs args (st.nx + 1 + i) = some n := hn
      rw [q4] at hn'; cases hn'
      refine ⟨[([], A.m)], [], none, ?_⟩
      rw [hH]; simp only [rpents, List.mem_map]
      exact ⟨(A, st.nx + 1 + i), List.mk_mem_zipIdx_iff_le_and_getElem?_sub.2 ⟨by omega, by rw [show st.nx + 1 + i - (st.nx + 1) = i by omega]; exact hi⟩, rfl⟩
    · refine .inl fun P hP n hn => ?_
      rw [hsf.pids] at hP
      rw [ht P (h.s.pidN hF hP).1] at hn
      rcases h.g.pb j F hF cl m (by rw [← hcx]; exact hcx') with q | ⟨⟨σ, q⟩, _⟩
      · obtain ⟨al, lk, dt, w⟩ := q P hP n hn; exact ⟨al, lk, dt, hpar _ _ _ _ _ w⟩
      · obtain ⟨s, e⟩ := hrun; rw [e] at q; cases q
    · refine (h.g.pb j J b cl m hcx').imp (fun q P hP n hn => ?_) id
      rw [ht P (h.s.pidN b hP).1] at hn; exact q P hP n hn
  · intro j J hJ k r lk e K hK
    rcases fr' j J hJ with ⟨rfl, rfl⟩ | ⟨rfl, rfl⟩ | ⟨a, _, b⟩
    · rw [e] at hHc; simp [RCur.act] at hHc
    · obtain ⟨rfl, _, x, m, lk', k', cl, rfl, e1⟩ := hw _ _ _ e
      rw [frn] at hK; cases hK
      exact ⟨fun _ _ _ _ h => by cases h; exact ⟨cl, e1⟩, fun h => absurd rfl (h _ _ _ _)⟩
    · obtain ⟨K0, c, _⟩ := h.s.wait j J b k r lk e
      have w := h.g.wt j J b k r lk e K0 c
      rcases fr' k K hK with ⟨rfl, _⟩ | ⟨rfl, rfl⟩ | ⟨_, _, d⟩
      · exact absurd (h.s.frN _ _ c) (Nat.lt_irrefl _)
      · rw [hF] at c; cases c; rw [hcx, hsh]; exact w
      · rw [c] at d; cases d; exact w
  · intro j J hJ hs' g hu G hG
    rcases fr' j J hJ with ⟨rfl, rfl⟩ | ⟨rfl, rfl⟩ | ⟨a, _, b⟩
    · obtain ⟨rfl, e1, e2⟩ := hHsh g hu hs'
      rw [frf] at hG; cases hG; exact ⟨by rw [hsh]; exact e1, e2⟩
    · have hgj := h.s.kids hF ha hF
      rcases fr' g G hG with ⟨rfl, _⟩ | ⟨rfl, rfl⟩ | ⟨_, _, d⟩
      · have hu' := h.s.up j F hF; unfold UpOk at hu'; simp only [← hsf.up, hu] at hu'
        obtain ⟨_, q, _⟩ := hu'; exact absurd (h.s.frN _ _ q) (Nat.lt_irrefl _)
      · exact absurd rfl (hgj (by rw [← hsf.up]; exact hu)).2.1
      · exact h.g.sh j F hF (by rw [← hsh]; exact hs') g (by rw [← hsf.up]; exact hu) G d
    · rcases fr' g G hG with ⟨rfl, _⟩ | ⟨rfl, rfl⟩ | ⟨_, _, d⟩
      · have hu' := h.s.up j J b; unfold UpOk at hu'; simp only [hu] at hu'
        obtain ⟨_, q, _⟩ := hu'; exact absurd (h.s.frN _ _ q) (Nat.lt_irrefl _)
      · have := (h.s.kids hF ha b hu).1
        rw [(parked_sh (h.t j J a b) this).1] at hs'; cases hs'
      · exact h.g.sh j J b hs' g hu G d

/-- the new frame gets its `own` parameter, and is then what its signature says -/
theorem InvX.handed {P st h H og b ow S} (hi : InvX P st h) (hH : st.fr h = some H) (hr : H.cur = .run b)
    (how : og.map (fun q => (q.1, q.2.map (·.2))) = ow) (hS : owL ow ++ ers H.ents = S)
    (hnd : S.Pairwise (fun a b => ∀ x, a.isNam x = true → b.isNam x = false)) (hJ : J0 P H.cx (.run b) S) : Inv P (hand st h H og) := by
  cases og with
  | none =>
    simp only [Option.map_none] at how; subst how
    simp only [owL, List.nil_append] at hS
    refine hi.close hH ?_
    unfold FT; rw [hr]; simp only; rw [← hS] at hJ; exact hJ
  | some q =>
    obtain ⟨a, dt⟩ := q
    simp only [Option.map_some] at how; subst how
    simp only [owL, List.singleton_append] at hS
    subst hS
    have hx : ∀ e ∈ H.ents, e.isNam a = false := by
      intro e he
      rw [← er_isNam]
      exact (List.pairwise_cons.1 hnd).1 _ (List.mem_map_of_mem he) a (by simp [ownE, SEnt.isNam])
    refine (hi.own (x := a) (dt := dt) (c := H.cur) hH (by rw [hr]; rfl) ⟨b, hr⟩ (by rw [hr]; rfl) (by rw [hr]; rfl) hx).close
      (F := { H with cur := H.cur, ents := .nam a .own [([], .mut)] [] dt st.nx none :: H.ents }) (by simp [hand, ownF, upd_same]) ?_
    unfold FT; simp only [hr]; exact hJ

theorem step_call {P st f F x φ args gv k G st₁ F₁ og H} (h : Inv P st) (wf : ∀ f G, P.sg f = some G → WfFn P f G)
    (hF : st.fr f = some F) (hr : F.cur = .run (.call x φ args gv k)) (hG : P.sg φ = some G) (hg : RGive st f F gv st₁ F₁ og)
    (hH : H = { cur := .run (P.body φ), ents := rpents (st₁.nx + 1) args, cx := .fn G.cl G.rm, up := .call f, anc := f :: F.anc, tid := F.tid, cf := false,
                sh := F.sh || F.ents.any REnt.isDm, pids := pidsOf (st₁.nx + 1) args }) :
    Inv P (hand (launch st₁ f F₁.ents { F₁ with cur := .wait st₁.nx (.bind x G.rm (clLk G.cl args) k) (argLk args) } args (st₁.nx :: f :: F.anc) H) st₁.nx H og) := by
  have hT := h.t f F hF
  unfold FT at hT; rw [hr] at hT; simp only at hT
  generalize hcx0 : F.cx = cx0 at hT
  cases hT with
  | hyp a => exact a.elim
  | call q1 q2 q3 q4 q5 j1 j2 j3 =>
    subst hcx0
    rw [hG] at q1; cases q1
    have w := wf φ G hG
    obtain ⟨h1, hF1, eF, eS, eo, enx⟩ := (h.open f).give hF hr hg q2
    subst eS
    have hr1 : F₁.cur = .run (.call x φ args gv k) := by rw [eF]; exact hr
    have ha1 : F₁.cur.act = true := by rw [hr1]; rfl
    have hra := args_rt h1.s hF1 q4
    have hcxe : F₁.cx = F.cx := by rw [eF]
    have hshe : F₁.sh = F.sh := by rw [eF]
    have hance : F₁.anc = F.anc := by rw [eF]
    have hnmp : args.Pairwise fun a b => a.a ≠ b.a := by
      have := w.names; unfold entry at this
      have := (List.pairwise_append.1 this).2.1
      rw [← q5] at this
      simp only [List.map_map, List.pairwise_map] at this
      refine this.imp fun {a b} hab e => ?_
      have := hab a.a (by simp [parE, SEnt.isNam]); simp [parE, SEnt.isNam, e] at this
    have hsx := h1.x f F₁ hF1
    subst hH
    refine InvX.handed (H := _) (b := P.body φ) (ow := G.ow) (S := entry G.ow G.ps) (InvX.launched h1 hF1 ha1 ⟨_, hr1⟩ hra ?_ ⟨rfl, rfl, rfl⟩ rfl rfl ?_ rfl rfl rfl ?_ ?_ ?_ ?_ ?_)
      (by simp [launch, upd_same]) rfl eo ?_ w.names w.body
    · refine h1.s.launch (F' := { F₁ with cur := .wait st₁.nx (.bind x G.rm (clLk G.cl args) k) (argLk args) }) hF1 ha1 hra hnmp rfl rfl rfl ⟨rfl, rfl, rfl⟩ rfl (fun _ _ _ _ _ _ _ => Iff.rfl)
        ⟨h1.s.nms f F₁ hF1, h1.s.ord f F₁ hF1, fun e he i hi => ⟨e, he, hi⟩⟩ rfl rfl
        (fun s lk ids cn he => ⟨lk, ids, cn, he, fun _ h => h⟩) (.inl ⟨rfl, by rw [hance], by rw [hance], rfl, rfl, _, rfl⟩)
    · exact fun _ _ _ _ _ h => h
    · intro cl m e; cases e
      refine ⟨rfl, rfl, x, _, k, _, rfl, fun A hA => ⟨fun a ha => ?_, fun a ha => ?_⟩⟩
      · simp only [ral, List.mem_filterMap] at ha
        obtain ⟨c, hc, e⟩ := ha
        split at e <;> cases e
        rename_i e
        exact w.clause c hc (A.a, A.m) (by rw [← q5]; exact List.mem_map_of_mem hA) e.symm
      · simp only [clLk, List.mem_flatMap, List.mem_map]
        exact ⟨A, hA, a, ha, rfl⟩
    · intro j r lk e; simp only [RCur.wait.injEq] at e
      obtain ⟨rfl, rfl, _⟩ := e
      exact ⟨rfl, rfl, x, _, _, _, G.cl, rfl, rfl⟩
    · intro g e hs; simp only [Up.call.injEq] at e; subst e
      simp only [Bool.or_eq_false_iff, List.any_eq_false] at hs
      refine ⟨rfl, by rw [hshe]; exact hs.1, fun e he => ?_⟩
      have hsub : ∀ e ∈ F₁.ents, e ∈ F.ents := by
        cases hg with
        | no => exact fun _ h => h
        | yes _ => exact fun e he => (mem_rrm.1 he).1
      simpa using hs.2 e (hsub e he)
    · exact hsx.r.fx rfl rfl (fun e => by cases e)
    · unfold FT JRet; simp only; rw [hcxe]; exact ⟨q3, j1, j2, j3⟩
    · simp only [entry]; rw [ers_rpents, ← q5, List.map_map]; rfl

theorem radd_ok {lk is es s es'} (h : radd lk is es = some (s, es')) (hd : ∀ e ∈ es, True) :
    (es.Pairwise NmDist → es'.Pairwise NmDist) ∧ (es.Pairwise IdGt → es'.Pairwise IdGt) ∧ (∀ F, RX F es → RX F es') ∧ (NoDm es → NoDm es') ∧
    (∀ e ∈ es', ∀ i, e.eid = some i → ∃ e' ∈ es, e'.eid = some i) ∧
    (∀ x kd al lk dt id pk, .nam x kd al lk dt id pk ∈ es' ↔ .nam x kd al lk dt id pk ∈ es) := by
  obtain ⟨pre, l, ids, cn, post, rfl, rfl, _⟩ := radd_spec h
  refine ⟨?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro p
    simp only [List.pairwise_append, List.pairwise_cons, List.mem_cons, forall_eq_or_imp] at p ⊢
    refine ⟨p.1, ⟨?_, p.2.1.2⟩, fun a ha => ⟨?_, (p.2.2 a ha).2⟩⟩
    · intro e he x hx; cases hx
    · intro x _; rfl
  · intro p
    simp only [List.pairwise_append, List.pairwise_cons, List.mem_cons, forall_eq_or_imp] at p ⊢
    exact ⟨p.1, ⟨p.2.1.1, p.2.1.2⟩, fun a ha => ⟨(p.2.2 a ha).1, (p.2.2 a ha).2⟩⟩
  · intro F ⟨a, b, c, d⟩
    refine ⟨?_, ?_, ?_, fun x al lk dt id pk he => d x al lk dt id pk (by simpa using he)⟩
    · simp only [List.pairwise_append, List.pairwise_cons, List.mem_cons, forall_eq_or_imp] at a ⊢
      exact ⟨a.1, ⟨a.2.1.1, a.2.1.2⟩, fun e he => ⟨(a.2.2 e he).1, (a.2.2 e he).2⟩⟩
    · intro e he hd'; refine b e ?_ hd'
      simp only [List.mem_append, List.mem_cons] at he ⊢
      rcases he with he | rfl | he
      · exact .inl he
      · cases hd'
      · exact .inr (.inr he)
    · intro r he; refine c r ?_; simpa using he
  · intro p e he
    simp only [List.mem_append, List.mem_cons] at he
    rcases he with he | rfl | he
    · exact p e (by simp [he])
    · rfl
    · exact p e (by simp [he])
  · intro e he i hi
    simp only [List.mem_append, List.mem_cons] at he
    rcases he with he | rfl | he
    · exact ⟨e, by simp [he], hi⟩
    · exact ⟨_, List.mem_append_right _ List.mem_cons_self, hi⟩
    · exact ⟨e, by simp [he], hi⟩
  · intro x kd al lk dt id pk; simp

theorem step_spawn {P st f F args gv b k st₁ F₁ og s es H} (h : Inv P st)
    (hF : st.fr f = some F) (hr : F.cur = .run (.spawn args gv b k)) (hg : RGive st f F gv st₁ F₁ og)
    (hra' : radd (argLk args) (pidsOf (st₁.nx + 1) args) F₁.ents = some (s, es))
    (hH : H = { cur := .run b, ents := rpents (st₁.nx + 1) args, cx := .top, up := .task f s, anc := s :: f :: F.anc, tid := st₁.nx, cf := false,
                sh := false, pids := [] }) :
    Inv P (hand (launch st₁ f F₁.ents { F₁ with cur := .run k, ents := es } args (s :: f :: F.anc) H) st₁.nx H og) := by
  have hT := h.t f F hF
  unfold FT at hT; rw [hr] at hT; simp only at hT
  generalize hcx0 : F.cx = cx0 at hT
  cases hT with
  | hyp a => exact a.elim
  | spawn q1 q2 q3 q4 j1 j2 =>
    rename_i ow
    subst hcx0
    obtain ⟨h1, hF1, eF, eS, eo, enx⟩ := (h.open f).give hF hr hg q1
    subst eS
    have hr1 : F₁.cur = .run (.spawn args gv b k) := by rw [eF]; exact hr
    have ha1 : F₁.cur.act = true := by rw [hr1]; rfl
    have hra := args_rt h1.s hF1 q2
    have hance : F₁.anc = F.anc := by rw [eF]
    have hcxe : F₁.cx = F.cx := by rw [eF]
    have hnmp : args.Pairwise fun a b => a.a ≠ b.a := by
      have := q4; unfold entry at this
      have := (List.pairwise_append.1 this).2.1
      simp only [List.map_map, List.pairwise_map] at this
      refine this.imp fun {a b} hab e => ?_
      have := hab a.a (by simp [parE, SEnt.isNam]); simp [parE, SEnt.isNam, e] at this
    have ho := radd_ok hra' (fun _ _ => trivial)
    have hes := ers_radd hra'
    rw [q3] at hes; cases hes
    subst hH
    refine InvX.handed (H := _) (b := b) (ow := ow) (S := entry ow (args.map fun A => (A.a, A.m))) (InvX.launched h1 hF1 ha1 ⟨_, hr1⟩ hra ?_ ⟨rfl, rfl, rfl⟩ rfl rfl ?_ rfl rfl rfl ?_ ?_ ?_ ?_ ?_)
      (by simp [launch, upd_same]) rfl eo ?_ q4 j2
    · refine h1.s.launch (F' := { F₁ with cur := .run k, ents := es }) hF1 ha1 hra hnmp rfl rfl rfl ⟨rfl, rfl, rfl⟩ rfl ho.2.2.2.2.2
        ⟨ho.1 (h1.s.nms f F₁ hF1), ho.2.1 (h1.s.ord f F₁ hF1), ho.2.2.2.2.1⟩ rfl rfl ?_ (.inr (.inl ?_))
      · intro s' lk ids cn he
        obtain ⟨pre, l, ids', cn', post, e1, e2, _⟩ := radd_spec hra'
        rw [e1] at he
        simp only [List.mem_append, List.mem_cons] at he
        rcases he with he | he | he
        · exact ⟨lk, ids, cn, by rw [e2]; simp [he], fun _ h => h⟩
        · cases he; exact ⟨_, _, _, by rw [e2]; simp; exact .inr (.inl ⟨rfl, rfl, rfl⟩), fun _ h => by simp [h]⟩
        · exact ⟨lk, ids, cn, by rw [e2]; simp [he], fun _ h => h⟩
      · obtain ⟨pre, l, ids', cn', post, e1, e2, _⟩ := radd_spec hra'
        refine ⟨s, l, ids', cn', addl l (argLk args), rfl, by rw [hance], by rw [hance], rfl, rfl, by rw [e1]; simp, by rw [e2]; simp, fun _ => addl_l, fun _ => addl_r, ?_⟩
        intro s₂ lk₂ ids₂ cn₂ he
        rw [e2] at he; rw [e1]
        simp only [List.mem_append, List.mem_cons] at he ⊢
        rcases he with he | he | he
        · exact .inl (.inl he)
        · cases he; exact .inr ⟨rfl, rfl, rfl⟩
        · exact .inl (.inr (.inr he))
    · exact fun x al lk dt id he => (ho.2.2.2.2.2 _ _ _ _ _ _ _).2 he
    · intro cl m e; cases e
    · intro j r lk e; cases e
    · intro g e hs; cases e
    · exact (ho.2.2.1 _ (h1.x f F₁ hF1).r).fx rfl rfl (fun e => by cases e)
    · unfold FT; simp only; rw [hcxe]; exact j1
    · simp only [entry]; rw [ers_rpents, List.map_map]; rfl

theorem step_detach {P st f F gv b k st₁ F₁ og H} (h : Inv P st)
    (hF : st.fr f = some F) (hr : F.cur = .run (.detach gv b k)) (hg : RGive st f F gv st₁ F₁ og)
    (hH : H = { cur := .run b, ents := [], cx := .top, up := .root, anc := [], tid := st₁.nx, cf := false, sh := false, pids := [] }) :
    Inv P (hand (launch st₁ f F₁.ents { F₁ with cur := .run k } [] [] H) st₁.nx H og) := by
  have hT := h.t f F hF
  unfold FT at hT; rw [hr] at hT; simp only at hT
  generalize hcx0 : F.cx = cx0 at hT
  cases hT with
  | hyp a => exact a.elim
  | detach q1 j1 j2 =>
    rename_i ow
    subst hcx0
    obtain ⟨h1, hF1, eF, eS, eo, enx⟩ := (h.open f).give hF hr hg q1
    subst eS
    have hr1 : F₁.cur = .run (.detach gv b k) := by rw [eF]; exact hr
    have ha1 : F₁.cur.act = true := by rw [hr1]; rfl
    have hcxe : F₁.cx = F.cx := by rw [eF]
    have hra : RArgs st₁ f F₁ [] := ⟨by simp, .nil⟩
    subst hH
    refine InvX.handed (H := _) (b := b) (ow := ow) (S := entry ow []) (InvX.launched h1 hF1 ha1 ⟨_, hr1⟩ hra ?_ ⟨rfl, rfl, rfl⟩ rfl rfl ?_ rfl rfl rfl ?_ ?_ ?_ ?_ ?_)
      (by simp [launch, upd_same]) rfl eo ?_ ?_ j2
    · refine h1.s.launch (F' := { F₁ with cur := .run k }) hF1 ha1 hra .nil rfl rfl rfl ⟨rfl, rfl, rfl⟩ rfl (fun _ _ _ _ _ _ _ => Iff.rfl)
        ⟨h1.s.nms f F₁ hF1, h1.s.ord f F₁ hF1, fun e he i hi => ⟨e, he, hi⟩⟩ rfl rfl
        (fun s lk ids cn he => ⟨lk, ids, cn, he, fun _ h => h⟩) (.inr (.inr ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩))
    · exact fun _ _ _ _ _ h => h
    · intro cl m e; cases e
    · intro j r lk e; cases e
    · intro g e hs; cases e
    · exact (h1.x f F₁ hF1).r.fx rfl rfl (fun e => by cases e)
    · unfold FT; simp only; rw [hcxe]; exact j1
    · simp [entry]
    · cases ow <;> simp [entry, owL]

theorem ChK.of {st st' : State} (h : SInv st') (ht : ∀ z n, st'.tab z = some n → st.tab z = some n) {z n} (hz : st'.tab z = some n) : ChK st st' n := by
  intro y hy ny hny
  obtain ⟨_, ny', a, _⟩ := h.chain z n hz y hy
  have := ht y ny' a; rw [hny] at this; cases this
  exact ⟨ny, a, rfl, rfl, rfl⟩

theorem J.nam' {P cx σ x kd al lk S} (h : J0 P cx (.sg σ) (.nam x kd al lk none :: S)) :
    NoLock x (.nam x kd al lk none :: S) ∧ J0 P cx (.sg σ) S ∧ (kd = .call → J0 P cx (.sg σ.cmb) S) := by
  cases h with | nam a b c => exact ⟨a, b, c⟩
theorem J.namB' {P cx σ x kd al lk c S} (h : J0 P cx (.sg σ) (.nam x kd al lk (some c) :: S)) :
    NoLock x (.nam x kd al lk (some c) :: S) ∧ J0 P cx (.run (P.dtor c x)) (.dm (.sig σ) :: .nam x kd al lk none :: S) := by
  cases h with | namB a b => exact ⟨a, b⟩
theorem J.dfrR' {P cx σ d S} (h : J0 P cx (.sg σ) (.dfr d :: S)) : J0 P cx (.run d) (.dm (.sig σ) :: S) := by
  cases h with | dfrR a => exact a
theorem J.scp' {P cx σ lk S} (h : J0 P cx (.sg σ) (.scp lk :: S)) : J0 P cx (.sg σ) S ∧ (σ = .go → J0 P cx (.sg .err) S) := by
  cases h with | scp a b c => exact ⟨a, b⟩
theorem rrm_head {x kd al lk dt id pk es} (h : (REnt.nam x kd al lk dt id pk :: es).Pairwise NmDist) :
    rrm x (.nam x kd al lk dt id pk :: es) = es ∧ es.map (REnt.dis x) = es := by
  have hne : ∀ e ∈ es, e.isNam x = false := fun e he => (List.pairwise_cons.1 h).1 e he x (by simp [REnt.isNam])
  constructor
  · unfold rrm
    rw [List.filter_cons_of_neg (by simp [REnt.isNam])]
    exact List.filter_eq_self.2 fun e he => by rw [hne e he]; rfl
  · conv => rhs; rw [← List.map_id es]
    refine List.map_congr_left fun e he => ?_
    have := hne e he
    cases e <;> simp only [REnt.dis, _root_.id]
    simp only [REnt.isNam, beq_eq_false_iff_ne] at this
    rw [if_neg this]

theorem step_bor {P st f F x m y p dt k iy ny} (h : Inv P st) (hF : st.fr f = some F) (hr : F.cur = .run (.bor x m y p dt k)) (hy : look F.ents y = some iy)
    (hny : st.tab iy = some ny) {d} (hd : d.map (·.2) = dt) {st'}
    (h1 : st'.fr = upd st.fr f (some { F with cur := .run k, ents := .nam x .bor [([], m)] [(y, (p, m))] d st.nx none :: F.ents }))
    (h2 : st'.tab = upd st.tab st.nx (some (kid iy ny p m f x (f :: F.anc)))) (h3 : st'.nx = st.nx + 1) : Inv P st' := by
  have hT := h.t f F hF
  unfold FT at hT; rw [hr] at hT; simp only at hT
  generalize hcx0 : F.cx = cx0 at hT
  cases hT with
  | hyp a => exact a.elim
  | bor q1 q2 q3 =>
    subst hcx0
    have ha : F.cur.act = true := by rw [hr]; rfl
    obtain ⟨iy', ny', a1, a2, a3, a4, a5, a6⟩ := ok_rt h.s hF q2
    rw [hy] at a1; cases a1; rw [hny] at a2; cases a2
    have hn := h.s.newright hF ha hny a3 a5 a6 (hm' := f) (nm' := x) (fs' := f :: F.anc)
    have ht : ∀ z n, z < st.nx → st'.tab z = some n → st.tab z = some n ∧ ChK st st' n := by
      intro z n hz hn'
      refine ⟨by rw [h2] at hn'; rwa [upd_ne _ _ _ (Nat.ne_of_lt hz)] at hn', fun w _ nw hw => ⟨nw, ?_, rfl, rfl, rfl⟩⟩
      rw [h2, upd_ne _ _ _ (Nat.ne_of_lt (h.s.tabN w nw hw))]; exact hw
    refine h.edit hF ha rfl ?_ h1 ⟨rfl, rfl, rfl⟩ rfl rfl ht ?_ ?_ ?_
    · refine h.s.push hF ha rfl h1 h2 h3 (ers_fresh q1) ⟨rfl, rfl, rfl, rfl⟩ (by simp) (.inr ⟨rfl, ?_⟩) (.inr ⟨iy, ny, rfl, hny, hn.1⟩) ?_
      · exact ⟨iy, ny.ch, ny, p, rfl, hny, a3, rfl, by simp [kid, a4]⟩
      · intro z nz hz hnc; simp only [kid, List.mem_cons, not_or] at hnc; exact hn.2 z nz hz hnc.1 hnc.2
    · exact pbKeep h.g h.s hF ht (fun x al lk dt id he => ⟨dt, List.mem_cons_of_mem _ he⟩) (fun ⟨σ, e⟩ => by rw [hr] at e; cases e)
    · unfold FT; simp only [ers, List.map_cons, er, hd]; exact q3
    · exact ((h.x f F hF).r.push rfl rfl).fx rfl rfl (fun h => by cases h)

theorem step_own {P st f F x dt k c} (h : Inv P st) (hF : st.fr f = some F) (hr : F.cur = .run (.own x c k)) (hd : dt.map (·.2) = c) :
    Inv P (ownF st f F x dt (.run k)) := by
  have hT := h.t f F hF
  unfold FT at hT; rw [hr] at hT; simp only at hT
  generalize hcx0 : F.cx = cx0 at hT
  cases hT with
  | hyp a => exact a.elim
  | own q1 q2 =>
    subst hcx0
    refine ((h.open f).own hF (by rw [hr]; rfl) ⟨_, hr⟩ rfl rfl (ers_fresh q1)).close (upd_same _ _ _) ?_
    unfold FT; simp only [ers, List.map_cons, er, hd]; exact q2

theorem step_mv {P st f F y x k st₁ F₁ a dt} (h : Inv P st) (hF : st.fr f = some F) (hr : F.cur = .run (.mv y x k)) (hg : RGive st f F (some (a, x)) st₁ F₁ (some (a, dt))) :
    Inv P (ownF st₁ f F₁ y dt (.run k)) := by
  have hT := h.t f F hF
  unfold FT at hT; rw [hr] at hT; simp only at hT
  generalize hcx0 : F.cx = cx0 at hT
  cases hT with
  | hyp a => exact a.elim
  | mv q0 q1 q2 =>
    subst hcx0
    rename_i a' S' c
    have q0' : SGive (ers F.ents) (some (a, x)) S' (some (a, c)) := by cases q0 with | yes u v => exact .yes u v
    obtain ⟨h1, hF1, eF, eS, eo, enx⟩ := (h.open f).give hF hr hg q0'
    subst eS
    simp only [Option.map_some, Option.some.injEq, Prod.mk.injEq, true_and] at eo
    have hr1 : F₁.cur = .run (.mv y x k) := by rw [eF]; exact hr
    refine (h1.own hF1 (by rw [hr1]; rfl) ⟨_, hr1⟩ rfl rfl (ers_fresh q1)).close (upd_same _ _ _) ?_
    unfold FT; simp only [ers, List.map_cons, er, eo]; rw [show F₁.cx = F.cx by rw [eF]]; exact q2

def EndJ (P : Prog) (cx : Ctx) (x : Var) (r : RRet) (kd : Kind) (es : List REnt) : Option (Nat × Nat) → Prop
  | none => J0 P cx r.s.out (ers (rrm x es)) ∧ (kd = .call → J0 P cx r.s.bad (ers (rrm x es)))
  | some (_, c) => J0 P cx (.run (P.dtor c x)) (.dm (r.again x).s :: ers (es.map (REnt.dis x)))
/-- what the static rule knew about a name that ends -/
theorem ends_J {P st f F x r kd al lk dt id pk} (h : Inv P st) (hF : st.fr f = some F) (he : Ends F.cur F.ents x r) (hm : .nam x kd al lk dt id pk ∈ F.ents) :
    kd ≠ .par ∧ NoLock x (ers F.ents) ∧ F.cur.act = true ∧ (∀ x m lk k, r ≠ .bind x m lk k) ∧ (∀ l, r = .sig (.can l) → F.cur = .sg (.can l)) ∧
    EndJ P F.cx x r kd F.ents dt := by
  have hT := h.t f F hF
  have hnd := h.s.nms f F hF
  unfold FT at hT
  generalize hcx0 : F.cx = cx0 at hT ⊢
  generalize F.cur = c at hT he ⊢
  generalize hes : F.ents = es at hT he hm hnd ⊢
  cases he with
  | pop hk =>
    rename_i σ kd' al' lk' dt' id' pk' es'
    have := mem_dis hnd hm (List.mem_cons_self) x (by simp [REnt.isNam]) (by simp [REnt.isNam])
    simp only [REnt.nam.injEq] at this
    obtain ⟨_, rfl, rfl, rfl, rfl, rfl, rfl⟩ := this
    obtain ⟨r1, r2⟩ := rrm_head hnd
    simp only [ers, List.map_cons, er] at hT ⊢
    refine ⟨hk, ?_, rfl, by intros; simp, fun l e => by cases e; rfl, ?_⟩
    · cases dt with
      | none => exact (J.nam' hT).1
      | some q => exact (J.namB' hT).1
    · unfold EndJ
      cases dt with
      | none => simp only [r1]; exact (J.nam' hT).2
      | some q => simp only [List.map_cons, REnt.dis, if_true, r2, ers, er]; exact (J.namB' hT).2
  | drop =>
    rename_i k
    simp only at hT
    cases hT with
    | hyp a => exact a.elim
    | drop q1 q2 q3 q4 q5 =>
      obtain ⟨dt', id', pk', q6, q7⟩ := ers_nam q1
      have := mem_dis hnd hm q6 x (by simp [REnt.isNam]) (by simp [REnt.isNam])
      simp only [REnt.nam.injEq] at this
      obtain ⟨_, rfl, rfl, rfl, rfl, rfl, rfl⟩ := this
      have hdt : dt = none := by
        cases dt with
        | none => rfl
        | some q => simp at q7
      subst hdt
      refine ⟨q2, q3, rfl, (by intros; simp), (by intros l e; cases e), ?_⟩
      unfold EndJ; simp only [ers_rm]; exact ⟨q4, q5⟩
    | dropB q1 q0 q2 q3 =>
      obtain ⟨dt', id', pk', q6, q7⟩ := ers_nam q1
      have := mem_dis hnd hm q6 x (by simp [REnt.isNam]) (by simp [REnt.isNam])
      simp only [REnt.nam.injEq] at this
      obtain ⟨_, rfl, rfl, rfl, rfl, rfl, rfl⟩ := this
      obtain ⟨v, c, rfl, hc⟩ : ∃ v c, dt = some (v, c) ∧ c = _ := by cases dt with | none => simp at q7 | some q => simp only [Option.map_some, Option.some.injEq] at q7; exact ⟨q.1, q.2, rfl, q7.symm⟩
      subst hc
      refine ⟨q0, q2, rfl, (by intros; simp), (by intros l e; cases e), ?_⟩
      unfold EndJ; simp only [ers_dis]; exact q3

def REnt.plain : REnt → Bool | .nam .. => false | .scp .. => false | _ => true
theorem Same.of {es es' : List REnt} (h : ∀ e, e.plain = false → (e ∈ es' ↔ e ∈ es)) : Same es es' :=
  ⟨fun _ _ _ _ dt _ _ he => ⟨dt, (h _ rfl).1 he⟩, fun _ _ _ _ dt _ _ he _ => ⟨dt, (h _ rfl).2 he⟩,
   fun _ _ _ cn he => ⟨cn, (h _ rfl).1 he⟩, fun _ _ _ cn he => ⟨cn, (h _ rfl).2 he⟩⟩
theorem mem_plain {e a : REnt} {es : List REnt} (h : e.plain = false) (ha : a.plain = true) : e ∈ a :: es ↔ e ∈ es := by
  simp only [List.mem_cons]; refine ⟨fun h' => h'.elim (fun e => ?_) id, .inr⟩; subst e; rw [h] at ha; cases ha
theorem SInv.logs {st st'} (h : SInv st) (a : st'.fr = st.fr) (b : st'.tab = st.tab) (c : st'.nx = st.nx) : SInv st' := by
  obtain ⟨fr, tab, nx, _, _, _, _⟩ := st
  obtain ⟨fr', tab', nx', _, _, _, _⟩ := st'
  simp only at a b c; subst a; subst b; subst c
  obtain ⟨s1, s2, s3, s4, s5, s6, s7, s8, s9, s10, s11, s12, s13, s14⟩ := h
  exact ⟨s1, s2, s3, s4, s5, s6, s7, s8, s9, s10, s11, s12, s13, s14⟩
/-- one running frame changes its table, nothing begins or ends -/
theorem Inv.table {P st st' f F c es} (h : Inv P st) (hF : st.fr f = some F) (ha : F.cur.act = true) (hc : c.act = true)
    (h1 : st'.fr = upd st.fr f (some { F with cur := c, ents := es })) (h2 : st'.tab = st.tab) (h3 : st.nx ≤ st'.nx)
    (hs : Same F.ents es) (hn : es.Pairwise NmDist) (ho : es.Pairwise IdGt) (hi : ∀ e ∈ es, ∀ i, e.eid = some i → i < st'.nx)
    (hp : ∀ x al lk dt id, .nam x .par al lk dt id none ∈ F.ents → ∃ dt', .nam x .par al lk dt' id none ∈ es)
    (hq : (∃ σ, F.cur = .sg σ) → (∀ e ∈ F.ents, e.isPar = true) → False)
    (hT : FT P { F with cur := c, ents := es }) (hx : RX F es) (hcan : c.isCan = true → F.sh = false ∧ NoDm es) : Inv P st' := by
  have ht : ∀ z n, z < st.nx → st'.tab z = some n → st.tab z = some n ∧ ChK st st' n := fun z n _ hz => ⟨by rw [h2] at hz; exact hz, ChK.same h2 n⟩
  refine h.edit hF ha hc ?_ h1 ⟨rfl, rfl, rfl⟩ rfl rfl ht (pbKeep h.g h.s hF ht hp hq) hT (hx.fx rfl rfl hcan)
  exact (h.s.edit (nx' := st'.nx) (reg := []) (ran := []) (made := []) (dead := []) hF ha hc hs hn ho h3 hi).logs h1 h2 rfl

theorem run_or_sg {r : RRet} (h : ∀ x m lk k, r ≠ .bind x m lk k) : ∃ c, r.out = some c ∧ c.act = true ∧ (c.isCan = true → ∃ l, r = .sig (.can l)) ∧
    ∀ P F es, J0 P (Frame.cx F) r.s.out (ers es) → FT P { F with cur := c, ents := es } := by
  cases r with
  | sig σ => exact ⟨_, rfl, rfl, fun h => by cases σ <;> simp [RCur.isCan] at h ⊢, fun P F es h => h⟩
  | run k => exact ⟨_, rfl, rfl, fun h => (by cases h), fun P F es h => h⟩
  | bind x m lk k => exact absurd rfl (h _ _ _ _)

theorem step_endN {P st f F x r c kd al lk id} (h : Inv P st) (hF : st.fr f = some F) (he : Ends F.cur F.ents x r)
    (hm : .nam x kd al lk none id none ∈ F.ents) (hc : r.out = some c) : Inv P (relF st f F x id c) := by
  obtain ⟨a1, a2, a3, a4, a5, a6⟩ := ends_J h hF he hm
  obtain ⟨c', b1, b2, b3, b4⟩ := run_or_sg a4
  rw [hc] at b1; cases b1
  refine ((h.open f).rel hF a3 b2 (fun e => ?_) hm a1 a2).close (upd_same _ _ _) (b4 P F _ a6.1)
  obtain ⟨l, e⟩ := b3 e
  exact (h.x f F hF).can (by rw [a5 l e]; rfl)

theorem step_endB {P st f F x r kd al lk v c id pk st'} (h : Inv P st) (hF : st.fr f = some F) (he : Ends F.cur F.ents x r)
    (hm : .nam x kd al lk (some (v, c)) id pk ∈ F.ents)
    (h1 : st'.fr = upd st.fr f (some { F with cur := .run (P.dtor c x)
                                              ents := .dm (r.again x) :: F.ents.map (REnt.dis x) }))
    (h2 : st'.tab = st.tab) (h3 : st'.nx = st.nx) : Inv P st' := by
  obtain ⟨a1, a2, a3, a4, a5, a6⟩ := ends_J h hF he hm
  have hpar : ∀ e, (REnt.dis x e).isPar = e.isPar ∧ (REnt.dis x e).isDm = e.isDm ∧ (REnt.dis x e).eid = e.eid ∧ (∀ y, (REnt.dis x e).isNam y = e.isNam y) ∧ ∀ r, REnt.dis x e = .dm r → e = .dm r := by
    intro e; cases e <;> simp [REnt.dis, REnt.isPar, REnt.isDm, REnt.eid, REnt.isNam]
    rename_i kd _ _ _ _ _; cases kd <;> rfl
  have hx := h.x f F hF
  have hsm : Same F.ents (.dm (r.again x) :: F.ents.map (REnt.dis x)) := by
    have key : ∀ e' ∈ F.ents.map (REnt.dis x), ∃ e ∈ F.ents, e' = REnt.dis x e := by
      intro e' h; obtain ⟨e, a, b⟩ := List.mem_map.1 h; exact ⟨e, a, b.symm⟩
    refine ⟨?_, ?_, ?_, ?_⟩
    · intro x' kd al lk dt id pk h
      obtain ⟨e, a, b⟩ := key _ (by simpa using h)
      cases e <;> simp only [REnt.dis, reduceCtorEq, REnt.nam.injEq] at b
      obtain ⟨rfl, rfl, rfl, rfl, _, rfl, rfl⟩ := b
      exact ⟨_, a⟩
    · intro x' kd al lk dt id pk h _
      exact ⟨_, List.mem_cons_of_mem _ (List.mem_map_of_mem h)⟩
    · intro s lk ids cn h
      obtain ⟨e, a, b⟩ := key _ (by simpa using h)
      cases e <;> simp only [REnt.dis, reduceCtorEq] at b
      cases b; exact ⟨_, a⟩
    · intro s lk ids cn h
      exact ⟨cn, List.mem_cons_of_mem _ (List.mem_map.2 ⟨_, h, rfl⟩)⟩
  have rout : (r.again x).out ≠ none ∧ ∀ l, r.again x = .sig (.can l) → r = .sig (.can l) := by
    cases r with
    | sig σ => exact ⟨by simp [RRet.again, RRet.out], fun l e => e⟩
    | run k => exact ⟨by simp [RRet.again, RRet.out], fun l e => by cases e⟩
    | bind => exact absurd rfl (a4 _ _ _ _)
  have mk : ∀ e ∈ F.ents.map (REnt.dis x), ∃ e₀ ∈ F.ents, e = REnt.dis x e₀ := by
    intro e' h; obtain ⟨e, a, b⟩ := List.mem_map.1 h; exact ⟨e, a, b.symm⟩
  refine h.table hF a3 rfl h1 h2 (by rw [h3]; exact Nat.le_refl _) hsm ?_ ?_ ?_ ?_ ?_ ?_ ?_ (fun h => by cases h)
  · refine List.pairwise_cons.2 ⟨fun e _ x hx => (by cases hx), List.pairwise_map.2 ((h.s.nms f F hF).imp fun {a b} w y hy => ?_)⟩
    rw [(hpar b).2.2.2.1]; exact w y (by rw [← (hpar a).2.2.2.1]; exact hy)
  · refine List.pairwise_cons.2 ⟨fun e _ x hx => (by cases hx), List.pairwise_map.2 ((h.s.ord f F hF).imp fun {a b} w i hi j hj => ?_)⟩
    exact w i (by rw [← (hpar a).2.2.1]; exact hi) j (by rw [← (hpar b).2.2.1]; exact hj)
  · intro e he i hi
    rcases List.mem_cons.1 he with rfl | he
    · cases hi
    · obtain ⟨e₀, q1, rfl⟩ := mk e he
      rw [h3]; exact h.s.eidN f F hF e₀ q1 i (by rw [← (hpar e₀).2.2.1]; exact hi)
  · intro x' al lk dt id he
    exact ⟨_, List.mem_cons_of_mem _ (List.mem_map_of_mem he)⟩
  · intro _ hp; have := hp _ hm; cases kd <;> simp_all [REnt.isPar]
  · unfold FT; simp only [ers, List.map_cons, er]; exact a6
  · refine (hx.r.map (REnt.dis x) (fun e => (hpar e).1) (fun e => (hpar e).2.1) (fun e r => (hpar e).2.2.2.2 r) ?_).pushDm rout.1 ?_
    · intro e x' al lk dt id pk h; cases e <;> simp only [REnt.dis, reduceCtorEq, REnt.nam.injEq] at h
      obtain ⟨rfl, rfl, rfl, rfl, h, rfl, rfl⟩ := h
      refine ⟨_, rfl, fun e => ?_⟩; subst e; rw [← h]; split <;> rfl
    · intro l e
      have := hx.can (by rw [a5 l (rout.2 l e)]; rfl)
      exact ⟨this.1, fun e he => by obtain ⟨e₀, q1, rfl⟩ := mk e he; rw [(hpar e₀).2.1]; exact this.2 e₀ q1⟩

theorem step_dfr {P st f F d k st'} (h : Inv P st) (hF : st.fr f = some F) (hr : F.cur = .run (.dfr d k))
    (h1 : st'.fr = upd st.fr f (some { F with cur := .run k, ents := .dfr st.nx d :: F.ents })) (h2 : st'.tab = st.tab) (h3 : st'.nx = st.nx + 1) : Inv P st' := by
  have hT := h.t f F hF
  unfold FT at hT; rw [hr] at hT; simp only at hT
  refine h.table hF (by rw [hr]; rfl) rfl h1 h2 (by omega) (.of fun e h => mem_plain h rfl) ?_ ?_ ?_ ?_ (fun ⟨σ, e⟩ => by rw [hr] at e; cases e) ?_ ((h.x f F hF).r.push rfl rfl) (fun h => by cases h)
  · exact List.pairwise_cons.2 ⟨fun e _ x hx => (by cases hx), h.s.nms f F hF⟩
  · refine List.pairwise_cons.2 ⟨fun e he i hi j hj => ?_, h.s.ord f F hF⟩
    simp only [REnt.eid, Option.some.injEq] at hi; subst hi; exact h.s.eidN f F hF e he j hj
  · intro e he i hi; rw [h3]
    rcases List.mem_cons.1 he with rfl | he
    · simp only [REnt.eid, Option.some.injEq] at hi; omega
    · exact Nat.lt_succ_of_lt (h.s.eidN f F hF e he i hi)
  · exact fun x al lk dt id he => ⟨dt, List.mem_cons_of_mem _ he⟩
  · unfold FT; simp only [ers, List.map_cons, er]
    generalize F.cx = cx0 at hT ⊢
    cases hT with
    | hyp a => exact a.elim
    | dfr a => exact a

theorem step_dfrR {P st f F σ i d es st'} (h : Inv P st) (hF : st.fr f = some F) (hr : F.cur = .sg σ) (he : F.ents = .dfr i d :: es)
    (h1 : st'.fr = upd st.fr f (some { F with cur := .run d, ents := .dm (.sig σ) :: es })) (h2 : st'.tab = st.tab) (h3 : st'.nx = st.nx) : Inv P st' := by
  have hT := h.t f F hF
  unfold FT at hT; rw [hr, he] at hT; simp only [ers, List.map_cons, er] at hT
  have hx := h.x f F hF
  have hn := h.s.nms f F hF; rw [he] at hn
  have ho := h.s.ord f F hF; rw [he] at ho
  refine h.table hF (by rw [hr]; rfl) rfl h1 h2 (by omega) ?_ ?_ ?_ ?_ ?_ ?_ (J.dfrR' hT) ?_ (fun h => by cases h)
  · rw [he]; exact .of fun e h => (mem_plain h rfl).trans (mem_plain h rfl).symm
  · exact List.pairwise_cons.2 ⟨fun e _ x hx => (by cases hx), (List.pairwise_cons.1 hn).2⟩
  · exact List.pairwise_cons.2 ⟨fun e _ x hx => (by cases hx), (List.pairwise_cons.1 ho).2⟩
  · intro e he' i hi; rw [h3]
    rcases List.mem_cons.1 he' with rfl | he'
    · cases hi
    · exact h.s.eidN f F hF e (by rw [he]; exact List.mem_cons_of_mem _ he') i hi
  · intro x al lk dt id he'; rw [he] at he'; exact ⟨dt, by simpa using he'⟩
  · intro _ hp; have := hp (.dfr i d) (by rw [he]; exact List.mem_cons_self); cases this
  · have hr' := hx.r; rw [he] at hr'
    refine (hr'.sub (List.sublist_cons_self _ _)).pushDm (by simp [RRet.out]) fun l e => ?_
    cases e
    have := hx.can (by rw [hr]; rfl)
    exact ⟨this.1, fun e he' => this.2 e (by rw [he]; exact List.mem_cons_of_mem _ he')⟩

theorem step_scope {P st f F b k st'} (h : Inv P st) (hF : st.fr f = some F) (hr : F.cur = .run (.scope b k))
    (h1 : st'.fr = upd st.fr f (some { F with cur := .run b, ents := .scp st.nx [] [] false :: .blk k :: F.ents })) (h2 : st'.tab = st.tab) (h3 : st'.nx = st.nx + 1) : Inv P st' := by
  have hT := h.t f F hF
  unfold FT at hT; rw [hr] at hT; simp only at hT
  have ha : F.cur.act = true := by rw [hr]; rfl
  have ht : ∀ z n, z < st.nx → st'.tab z = some n → st.tab z = some n ∧ ChK st st' n := fun z n _ hz => ⟨by rw [h2] at hz; exact hz, ChK.same h2 n⟩
  have hsh : Shape F.ents (.blk k :: F.ents) := .inr (.inl ⟨_, rfl, rfl⟩)
  refine h.edit hF ha rfl ?_ h1 ⟨rfl, rfl, rfl⟩ rfl rfl ht (pbKeep h.g h.s hF ht (fun x al lk dt id he => ⟨dt, by simp [he]⟩) (fun ⟨σ, e⟩ => by rw [hr] at e; cases e)) ?_
    ((((h.x f F hF).r.push rfl rfl).push rfl rfl).fx rfl rfl (fun h => by cases h))
  · have s1 := h.s.edit (c := .run b) (es := .blk k :: F.ents) (nx' := st.nx) (reg := []) (ran := []) (made := []) (dead := []) hF ha rfl hsh.same (hsh.nms (h.s.nms f F hF)) (hsh.ord (h.s.ord f F hF)) (Nat.le_refl _) (hsh.eid (h.s.eidN f F hF))
    refine s1.scope (f := f) (F := { F with cur := .run b, ents := .blk k :: F.ents }) (c := .run b) (upd_same _ _ _) rfl rfl ?_ h2 h3
    rw [h1]; funext g; simp only [upd]; split <;> simp_all
  · unfold FT; simp only [ers, List.map_cons, er]
    generalize F.cx = cx0 at hT ⊢
    cases hT with
    | hyp a => exact a.elim
    | scope a => exact a

theorem step_endP {P st f F σ x al lk dt id pk es} (h : Inv P st) (hF : st.fr f = some F) (hr : F.cur = .sg σ) (he : F.ents = .nam x .par al lk dt id pk :: es) :
    Inv P (setF st f { F with ents := es }) := by
  have hT := h.t f F hF
  have ha : F.cur.act = true := by rw [hr]; rfl
  have hx := h.x f F hF
  have hn := h.s.nms f F hF; rw [he] at hn
  have ho := h.s.ord f F hF; rw [he] at ho
  have hrx := hx.rx; rw [he] at hrx
  have hap : ∀ e ∈ es, e.isPar = true := fun e he' => ((List.pairwise_cons.1 hrx).1 e he').1 rfl
  have hsub : ∀ e ∈ es, e ∈ F.ents := fun e he' => by rw [he]; exact List.mem_cons_of_mem _ he'
  have hdt : dt = none := by
    exact hx.pn _ _ _ _ _ _ (by rw [he]; exact List.mem_cons_self)
  have ht : ∀ z n, z < st.nx → (setF st f { F with ents := es }).tab z = some n → st.tab z = some n ∧ ChK st (setF st f { F with ents := es }) n := fun z n _ hz => ⟨hz, ChK.same rfl n⟩
  refine h.edit (F' := { F with ents := es }) hF ha ha ?_ rfl ⟨rfl, rfl, rfl⟩ rfl rfl ht (fun cl m _ => .inr ⟨⟨σ, hr⟩, hap⟩) ?_ ?_
  · refine h.s.edit hF ha ha ⟨?_, ?_, ?_, ?_⟩ (List.pairwise_cons.1 hn).2 (List.pairwise_cons.1 ho).2 (Nat.le_refl _) (fun e he' => h.s.eidN f F hF e (hsub e he'))
    · intro x kd al lk dt id pk he'; exact ⟨dt, hsub _ he'⟩
    · intro x kd al lk dt id pk he' hk; rw [he] at he'; simp only [List.mem_cons, REnt.nam.injEq] at he'
      rcases he' with ⟨_, e, _⟩ | he'
      · exact absurd e hk
      · exact ⟨dt, he'⟩
    · intro s lk ids cn he'; exact ⟨cn, hsub _ he'⟩
    · intro s lk ids cn he'; rw [he] at he'; exact ⟨cn, by simpa using he'⟩
  · unfold FT at hT ⊢; subst hdt; rw [hr, he] at hT; simp only [hr, ers, List.map_cons, er] at hT ⊢; exact (J.nam' hT).2.1
  · have hr' := hx.r; rw [he] at hr'
    exact (hr'.sub (List.sublist_cons_self _ _)).fx rfl rfl (fun e => ⟨(hx.can e).1, fun e' he' => (hx.can e).2 e' (hsub e' he')⟩)

theorem Inv.cancelKids {P st} (h : Inv P st) (f s : Nat) : Inv P { st with fr := Cleanup.cancelKids st f s } := by
  have hR : ∀ g G', Cleanup.cancelKids st f s g = some G' → ∃ G c, st.fr g = some G ∧ G' = { G with cf := c } := by
    intro g G' hG
    simp only [Cleanup.cancelKids, Option.map_eq_some_iff] at hG
    obtain ⟨G, a, b⟩ := hG
    split at b
    · exact ⟨G, true, a, b.symm⟩
    · exact ⟨G, G.cf, a, b.symm⟩
  have hL : ∀ g G, st.fr g = some G → ∃ c, Cleanup.cancelKids st f s g = some { G with cf := c } := by
    intro g G hG
    simp only [Cleanup.cancelKids, hG, Option.map_some, Option.some.injEq]
    split
    · exact ⟨true, rfl⟩
    · exact ⟨G.cf, rfl⟩
  refine ⟨h.s.cancelKids f s, ?_, ?_, ?_, ?_, ?_, ?_⟩
  · intro g G' hG; obtain ⟨G, c, a, rfl⟩ := hR g G' hG; exact h.t g G a
  · intro g G' hG; obtain ⟨G, c, a, rfl⟩ := hR g G' hG; have := h.x g G a; exact ⟨this.rx, this.dc, this.nb, this.pn, this.can⟩
  · intro g G' hG cl m e; obtain ⟨G, c, a, rfl⟩ := hR g G' hG
    obtain ⟨g', K, x, lk', k, lk, e1, e2, e3, e4, e5⟩ := h.g.fn g G a cl m e
    obtain ⟨c', q⟩ := hL g' K e2
    exact ⟨g', _, x, lk', k, lk, e1, q, e3, fun P hP n hn => ⟨(e4 P hP n hn).1, (e4 P hP n hn).2.mono fun _ _ _ h => h⟩, e5⟩
  · intro g G' hG cl m e; obtain ⟨G, c, a, rfl⟩ := hR g G' hG; exact h.g.pb g G a cl m e
  · intro g G' hG k r lk e H' hH; obtain ⟨G, c, a, rfl⟩ := hR g G' hG; obtain ⟨H, c', b, rfl⟩ := hR k H' hH
    exact h.g.wt g G a k r lk e H b
  · intro g G' hG hs k hu H' hH; obtain ⟨G, c, a, rfl⟩ := hR g G' hG; obtain ⟨H, c', b, rfl⟩ := hR k H' hH
    exact h.g.sh g G a hs k hu H b

theorem step_cancel {P st f F σ s lk ids es st'} (h : Inv P st) (hF : st.fr f = some F) (hr : F.cur = .sg σ) (he : F.ents = .scp s lk ids false :: es)
    (h1 : st'.fr = upd (cancelKids st f s) f (some { F with ents := .scp s lk ids true :: es })) (h2 : st'.tab = st.tab) (h3 : st'.nx = st.nx) : Inv P st' := by
  have ha : F.cur.act = true := by rw [hr]; rfl
  have hF' : (cancelKids st f s) f = some F := by
    simp only [cancelKids, hF, Option.map_some]
    rw [if_neg]
    intro e
    have := h.s.up f F hF; unfold UpOk at this; simp only [e] at this
    obtain ⟨_, _, _, _, _, _, _, a, _⟩ := this; exact absurd a (Nat.lt_irrefl _)
  have hx := h.x f F hF
  refine (h.cancelKids f s).table (c := F.cur) hF' ha ha h1 h2 (by rw [h3]; exact Nat.le_refl _) ?_ ?_ ?_ ?_ ?_ ?_ ?_ ?_ ?_
  · rw [he]; refine ⟨?_, ?_, ?_, ?_⟩
    · intro x kd al lk dt id pk h; exact ⟨dt, by simpa using h⟩
    · intro x kd al lk dt id pk h _; exact ⟨dt, by simpa using h⟩
    · intro s' lk' ids' cn h; simp only [List.mem_cons, REnt.scp.injEq] at h
      rcases h with ⟨rfl, rfl, rfl, _⟩ | h
      · exact ⟨false, List.mem_cons_self⟩
      · exact ⟨cn, List.mem_cons_of_mem _ h⟩
    · intro s' lk' ids' cn h; simp only [List.mem_cons, REnt.scp.injEq] at h
      rcases h with ⟨rfl, rfl, rfl, _⟩ | h
      · exact ⟨true, List.mem_cons_self⟩
      · exact ⟨cn, List.mem_cons_of_mem _ h⟩
  · have := h.s.nms f F hF; rw [he, List.pairwise_cons] at this
    exact List.pairwise_cons.2 ⟨fun e _ x hx => (by cases hx), this.2⟩
  · have := h.s.ord f F hF; rw [he, List.pairwise_cons] at this
    exact List.pairwise_cons.2 ⟨fun e he i hi => this.1 e he i hi, this.2⟩
  · intro e he' i hi; rw [h3]
    rcases List.mem_cons.1 he' with rfl | he'
    · exact h.s.eidN f F hF (.scp s lk ids false) (by rw [he]; exact List.mem_cons_self) i hi
    · exact h.s.eidN f F hF e (by rw [he]; exact List.mem_cons_of_mem _ he') i hi
  · intro x al lk dt id h; rw [he] at h; exact ⟨dt, by simpa using h⟩
  · intro _ hp; have := hp (.scp s lk ids false) (by rw [he]; exact List.mem_cons_self); cases this
  · have hT := h.t f F hF
    unfold FT at hT ⊢; rw [hr, he] at hT; simp only [hr]; exact hT
  · have hr' := hx.r; rw [he] at hr'
    exact (hr'.sub (List.sublist_cons_self _ _)).push rfl rfl
  · intro hc; have := hx.can hc
    refine ⟨this.1, fun e he' => ?_⟩
    rcases List.mem_cons.1 he' with rfl | he'
    · rfl
    · exact this.2 e (by rw [he]; exact List.mem_cons_of_mem _ he')

theorem step_scpEnd {P st f F σ τ s lk ids cn es st'} (h : Inv P st) (hF : st.fr f = some F) (hr : F.cur = .sg σ) (he : F.ents = .scp s lk ids cn :: es)
    (hno : ∀ h H g, st.fr h = some H → H.up ≠ .task g s) (hτ : τ = σ ∨ (σ = .go ∧ ∃ l, τ = .err l))
    (h1 : st'.fr = upd st.fr f (some { F with cur := .sg τ, ents := es })) (h2 : st'.tab = fun z => if z ∈ ids then none else st.tab z) (h3 : st'.nx = st.nx) : Inv P st' := by
  have ha : F.cur.act = true := by rw [hr]; rfl
  have hs := h.s.endScp hF ha (c := .sg τ) rfl he hno h1 h2 h3
  have hx := h.x f F hF
  have ht' : ∀ z n, st'.tab z = some n → st.tab z = some n := by intro z n hz; rw [h2] at hz; simp only at hz; split at hz <;> simp_all
  have ht : ∀ z n, z < st.nx → st'.tab z = some n → st.tab z = some n ∧ ChK st st' n := fun z n _ hz => ⟨ht' z n hz, ChK.of hs ht' hz⟩
  refine h.edit hF ha rfl hs h1 ⟨rfl, rfl, rfl⟩ rfl rfl ht (pbKeep h.g h.s hF ht ?_ ?_) ?_ ?_
  · intro x al lk dt id h; rw [he] at h; exact ⟨dt, by simpa using h⟩
  · intro _ hp; have := hp (.scp s lk ids cn) (by rw [he]; exact List.mem_cons_self); cases this
  · have hT := h.t f F hF
    unfold FT at hT ⊢; rw [hr, he] at hT; simp only [ers, List.map_cons, er] at hT ⊢
    have := J.scp' hT
    rcases hτ with rfl | ⟨rfl, l, rfl⟩
    · exact this.1
    · exact this.2 rfl
  · have hr' := hx.r; rw [he] at hr'
    refine (hr'.sub (List.sublist_cons_self _ _)).fx rfl rfl fun e => ?_
    rcases hτ with rfl | ⟨rfl, l, rfl⟩
    · have := hx.can (by rw [hr]; exact e)
      exact ⟨this.1, fun e he' => this.2 e (by rw [he]; exact List.mem_cons_of_mem _ he')⟩
    · cases e

theorem GInv.mv {st st'} (h : GInv st)
    (hR : ∀ j J', st'.fr j = some J' → ∃ J, st.fr j = some J ∧ SameF J J' ∧
      (∀ cl m, J'.cx = .fn cl m → J.cx = .fn cl m ∧
        (∀ g G r lk, st.fr g = some G → G.cur = .wait j r lk → st'.fr g = some G) ∧
        (∀ P ∈ J.pids, ∀ n, st'.tab P = some n → st.tab P = some n ∧ ChK st st' n) ∧
        (∀ x al lk dt id, .nam x .par al lk dt id none ∈ J.ents → ∃ dt', .nam x .par al lk dt' id none ∈ J'.ents) ∧
        ((∃ σ, J.cur = .sg σ) → (∀ e ∈ J.ents, e.isPar = true) → (∃ σ, J'.cur = .sg σ) ∧ ∀ e ∈ J'.ents, e.isPar = true)))
    (hW : ∀ j J' k r lk, st'.fr j = some J' → J'.cur = .wait k r lk → ∀ K', st'.fr k = some K' →
      (∃ J K, st.fr j = some J ∧ J.cur = .wait k r lk ∧ st.fr k = some K ∧ K'.cx = K.cx ∧ K'.sh = K.sh) ∨
      ((∀ x m lk' k, r ≠ .bind x m lk' k) ∧ K'.cx = .top ∧ K'.sh = true))
    (hS : ∀ j J' g G', st'.fr j = some J' → J'.sh = false → J'.up = .call g → st'.fr g = some G' →
      ∃ J G, st.fr j = some J ∧ J.sh = false ∧ st.fr g = some G ∧ (G.sh = false → NoDm G.ents → G'.sh = false ∧ NoDm G'.ents)) : GInv st' := by
  constructor
  · intro j J' hJ cl m hcx
    obtain ⟨J, a, b, c⟩ := hR j J' hJ
    obtain ⟨c1, c2, c3, c4, c5⟩ := c cl m hcx
    obtain ⟨g, G, x, lk', k, lk, e1, e2, e3, e4, e5⟩ := h.fn j J a cl m c1
    refine ⟨g, G, x, lk', k, lk, by rw [b.up]; exact e1, c2 g G _ _ e2 e3, e3, fun P hP n hn => ?_, e5⟩
    rw [b.pids] at hP
    obtain ⟨d1, d2⟩ := c3 P hP n hn
    exact ⟨(e4 P hP n d1).1, (e4 P hP n d1).2.keep d2⟩
  · intro j J' hJ cl m hcx
    obtain ⟨J, a, b, c⟩ := hR j J' hJ
    obtain ⟨c1, c2, c3, c4, c5⟩ := c cl m hcx
    rcases h.pb j J a cl m c1 with d | ⟨d1, d2⟩
    · refine .inl fun P hP n hn => ?_
      rw [b.pids] at hP
      obtain ⟨al, lk, dt, w⟩ := d P hP n (c3 P hP n hn).1
      obtain ⟨dt', w⟩ := c4 _ _ _ _ _ w
      exact ⟨al, lk, dt', w⟩
    · exact .inr (c5 d1 d2)
  · intro j J' hJ k r lk e K' hK
    rcases hW j J' k r lk hJ e K' hK with ⟨J, K, a, b, c, d1, d2⟩ | ⟨a, b, c⟩
    · rw [d1, d2]; exact h.wt j J a k r lk b K c
    · exact ⟨fun x m lk' k h => absurd h (a _ _ _ _), fun _ => ⟨b, c⟩⟩
  · intro j J' hJ hs g hu G' hG
    obtain ⟨J, G, a, b, c, d⟩ := hS j J' g G' hJ hs hu hG
    obtain ⟨J2, a2, b2, _⟩ := hR j J' hJ
    rw [a] at a2; cases a2
    have := h.sh j J a b g (by rw [← b2.up]; exact hu) G c
    exact d this.1 this.2

theorem ChK.of' {st st' : State} (h : SInv st') (ht : ∀ z n, st.tab z = some n → ∀ n', st'.tab z = some n' → n'.hm = n.hm ∧ n'.nm = n.nm ∧ n'.bp = n.bp)
    {z n} (hz : st'.tab z = some n) : ChK st st' n := by
  intro y hy ny hny
  obtain ⟨_, ny', a, _⟩ := h.chain z n hz y hy
  exact ⟨ny', a, ht y ny hny ny' a⟩

theorem step_endC {P st f F x r kd al lk id k H lk'} (h : Inv P st) (hF : st.fr f = some F) (he : Ends F.cur F.ents x r)
    (hm : .nam x kd al lk none id (some k) ∈ F.ents) (hH : st.fr k = some H) (hp : H.cur = .parked lk') :
    Inv P (setF (relF st f F x id (.wait k r lk)) k { H with cur := .sg .go }) := by
  obtain ⟨a1, a2, a3, a4, a5, a6⟩ := ends_J h hF he hm
  have hkd : kd = .call := by
    obtain ⟨n, n1, n2, n3, n4, n5⟩ := h.s.nmd f F hF _ _ _ _ _ _ _ hm
    cases kd <;> simp at n5 ⊢
  subst hkd
  have hs := h.s.relC (st' := setF (relF st f F x id (.wait k r lk)) k { H with cur := .sg .go }) hF a3 hm (ers_lks (P := fun l => l.1 ≠ x) a2) hH hp rfl rfl rfl
  have hkf : k ≠ f := by rintro rfl; rw [hF] at hH; cases hH; rw [hp] at a3; simp [RCur.act] at a3
  have hsh := parked_sh (h.t k H hH) (by rw [hp]; rfl)
  have hfr : ∀ g G, (setF (relF st f F x id (.wait k r lk)) k { H with cur := .sg .go }).fr g = some G →
      (g = k ∧ G = { H with cur := .sg .go }) ∨ (g ≠ k ∧ g = f ∧ G = { F with cur := .wait k r lk, ents := rrm x F.ents }) ∨ (g ≠ k ∧ g ≠ f ∧ st.fr g = some G) := by
    simp only [setF, relF]
    refine fr_cases (.inl ⟨rfl, rfl⟩) fun g G hk hG => ?_
    by_cases e : g = f
    · subst e; rw [upd_same] at hG; cases hG; exact .inr (.inl ⟨hk, rfl, rfl⟩)
    · rw [upd_ne _ _ _ e] at hG; exact .inr (.inr ⟨hk, e, hG⟩)
  have fro : ∀ g G, g ≠ k → g ≠ f → st.fr g = some G → (setF (relF st f F x id (.wait k r lk)) k { H with cur := .sg .go }).fr g = some G := by
    intro g G a b c; simp only [setF, relF]; rw [upd_ne _ _ _ a, upd_ne _ _ _ b]; exact c
  have hw : ∀ (j : Nat) g G r' lk', st.fr g = some G → G.cur = .wait j r' lk' → (setF (relF st f F x id (.wait k r lk)) k { H with cur := .sg .go }).fr g = some G := by
    intro j g G r' l' q1 q2
    refine fro g G ?_ ?_ q1
    · rintro rfl; rw [hH] at q1; cases q1; rw [hp] at q2; cases q2
    · rintro rfl; rw [hF] at q1; cases q1; rw [q2] at a3; cases a3
  have ht : ∀ z n, (setF (relF st f F x id (.wait k r lk)) k { H with cur := .sg .go }).tab z = some n → st.tab z = some n := by
    intro z n hz; simp only [setF, relF, upd] at hz; split at hz <;> simp_all
  have hpar : ∀ x' al lk dt id, .nam x' .par al lk dt id none ∈ F.ents → .nam x' .par al lk dt id none ∈ rrm x F.ents := by
    intro x' al' lk' dt' id' he'
    refine mem_rrm.2 ⟨he', ?_⟩
    simp only [REnt.isNam, beq_eq_false_iff_ne]
    rintro rfl
    have := mem_dis (h.s.nms f F hF) hm he' x (by simp [REnt.isNam]) (by simp [REnt.isNam])
    simp at this
  refine ⟨hs, ?_, ?_, ?_⟩
  · intro g G hG
    rcases hfr g G hG with ⟨rfl, rfl⟩ | ⟨_, rfl, rfl⟩ | ⟨_, _, a⟩
    · have := h.t g H hH
      unfold FT at this ⊢; rw [hp] at this; simp only at this ⊢; rw [this.1]; exact this.2.2
    · unfold FT; simp only
      unfold EndJ at a6; simp only at a6
      cases r with
      | sig σ => exact ⟨a6.1, a6.2 trivial⟩
      | run k => exact ⟨a6.1, a6.2 trivial⟩
      | bind => exact absurd rfl (a4 _ _ _ _)
    · exact h.t g G a
  · intro g G hG
    rcases hfr g G hG with ⟨rfl, rfl⟩ | ⟨_, rfl, rfl⟩ | ⟨_, _, a⟩
    · exact (h.x g H hH).r.fx rfl rfl (fun e => by cases e)
    · refine ((h.x g F hF).r.sub List.filter_sublist).fx rfl rfl fun e => ?_
      have : ∃ l, r = .sig (.can l) := by
        cases r with
        | sig σ => cases σ <;> simp [RCur.isCan] at e ⊢
        | run k => cases e
        | bind => cases e
      obtain ⟨l, e⟩ := this
      have := (h.x g F hF).can (by rw [a5 l e]; rfl)
      exact ⟨this.1, fun e he => this.2 e (mem_rrm.1 he).1⟩
    · exact h.x g G a
  · refine h.g.mv ?_ ?_ ?_
    · intro j J' hJ
      rcases hfr j J' hJ with ⟨rfl, rfl⟩ | ⟨_, rfl, rfl⟩ | ⟨_, _, a⟩
      · exact ⟨H, hH, ⟨rfl, rfl, rfl⟩, fun cl m e => by simp only at e; rw [hsh.2] at e; cases e⟩
      · refine ⟨F, hF, ⟨rfl, rfl, rfl⟩, fun cl m e => ⟨e, hw _, fun P hP n hn => ⟨ht P n hn, ChK.of hs ht hn⟩, fun x al lk dt id he => ⟨dt, hpar _ _ _ _ _ he⟩, fun _ q => ?_⟩⟩
        have := q _ hm; cases this
      · exact ⟨J', a, ⟨rfl, rfl, rfl⟩, fun cl m e => ⟨e, hw _, fun P hP n hn => ⟨ht P n hn, ChK.of hs ht hn⟩, fun x al lk dt id he => ⟨dt, he⟩, fun a b => ⟨a, b⟩⟩⟩
    · intro j J' i r' l' hJ e K' hK
      rcases hfr j J' hJ with ⟨rfl, rfl⟩ | ⟨_, rfl, rfl⟩ | ⟨_, _, a⟩
      · cases e
      · simp only [RCur.wait.injEq] at e; obtain ⟨rfl, rfl, rfl⟩ := e
        rcases hfr _ K' hK with ⟨_, rfl⟩ | ⟨b, _⟩ | ⟨b, _⟩
        · exact .inr ⟨a4, hsh.2, hsh.1⟩
        · exact absurd rfl b
        · exact absurd rfl b
      · refine .inl ⟨J', ?_⟩
        rcases hfr _ K' hK with ⟨rfl, rfl⟩ | ⟨_, rfl, rfl⟩ | ⟨_, _, b⟩
        · exact ⟨H, a, e, hH, rfl, rfl⟩
        · exact ⟨F, a, e, hF, rfl, rfl⟩
        · exact ⟨K', a, e, b, rfl, rfl⟩
    · intro j J' g G' hJ hj hu hG
      have key : ∀ J, st.fr j = some J → J.sh = false → J.up = .call g → ∃ J G, st.fr j = some J ∧ J.sh = false ∧ st.fr g = some G ∧ (G.sh = false → NoDm G.ents → G'.sh = false ∧ NoDm G'.ents) := by
        intro J q1 q2 q3
        rcases hfr g G' hG with ⟨rfl, rfl⟩ | ⟨_, rfl, rfl⟩ | ⟨_, _, b⟩
        · exact ⟨J, H, q1, q2, hH, fun a b => ⟨a, b⟩⟩
        · have := h.s.kids hF a3 q1 q3
          rw [(parked_sh (h.t j J q1) this.1).1] at q2; cases q2
        · exact ⟨J, G', q1, q2, b, fun a b => ⟨a, b⟩⟩
      rcases hfr j J' hJ with ⟨rfl, rfl⟩ | ⟨_, rfl, rfl⟩ | ⟨_, _, a⟩
      · exact key H hH hj hu
      · exact key F hF hj hu
      · exact key J' a hj hu

theorem FT.resume {P G f r lk σ c pol} (h : FT P G) (hw : G.cur = .wait f r lk) (hc : resume pol r σ = some c) : FT P { G with cur := c } := by
  unfold FT at h; rw [hw] at h; simp only at h
  cases r with
  | sig τ =>
    cases σ <;> simp only [Cleanup.resume, RRet.out, RRet.bad, Option.some.injEq, reduceCtorEq] at hc
    · subst hc; exact h.1
    · subst hc; unfold FT; simp only [RSig.cmb_s]; exact h.2
  | run k =>
    cases σ <;> simp only [Cleanup.resume, RRet.out, RRet.bad, Option.some.injEq, reduceCtorEq] at hc
    · subst hc; exact h.1
    · subst hc; exact h.2
  | bind x m l k =>
    cases σ <;> simp only [Cleanup.resume, RRet.out, RRet.bad, Option.some.injEq, reduceCtorEq] at hc
    · subst hc; exact h.2.2.1
    · subst hc; exact h.2.2.2
theorem resume_act {pol r σ c} (hc : resume pol r σ = some c) : c.act = true ∧
    (c.isCan = true → (∃ l, r = .sig (.can l)) ∨ ∃ l, σ = .can l) := by
  cases σ with
  | can l => exact ⟨by cases r <;> simp [resume] at hc; subst hc; rfl, fun _ => .inr ⟨l, rfl⟩⟩
  | go => cases r <;> simp [resume, RRet.out] at hc <;> subst hc
          · refine ⟨rfl, fun e => ?_⟩; rename_i σ; cases σ <;> simp [RCur.isCan] at e ⊢
          · exact ⟨rfl, fun e => by cases e⟩
  | err l => cases r <;> simp [resume, RRet.bad] at hc <;> subst hc
             · refine ⟨rfl, fun e => ?_⟩; rename_i σ; cases σ <;> simp [RCur.isCan, RSig.cmb] at e ⊢
             · exact ⟨rfl, fun e => by cases e⟩
             · exact ⟨rfl, fun e => by cases e⟩

theorem step_ret {P pol st st' f F σ g G r lk c} (h : Inv P st) (hF : st.fr f = some F) (hr : F.cur = .sg σ) (he : F.ents = []) (hup : F.up = .call g)
    (hG : st.fr g = some G) (hw : G.cur = .wait f r lk) (hc : resume pol r σ = some c)
    (h1 : st'.fr = upd (upd st.fr f none) g (some { G with cur := c })) (h2 : st'.tab = fun z => if z ∈ F.pids then none else st.tab z) (h3 : st'.nx = st.nx) : Inv P st' := by
  have ha : F.cur.act = true := by rw [hr]; rfl
  obtain ⟨c1, c2⟩ := resume_act hc
  have hgf : g ≠ f := by rintro rfl; rw [hF] at hG; cases hG; rw [hr] at hw; cases hw
  have hfr : ∀ j J, st'.fr j = some J → j ≠ f ∧ ((j = g ∧ J = { G with cur := c }) ∨ (j ≠ g ∧ st.fr j = some J)) := by
    rw [h1]
    refine fr_cases ⟨hgf, .inl ⟨rfl, rfl⟩⟩ fun j J hj hJ => ?_
    have : j ≠ f := by rintro rfl; rw [upd_same] at hJ; cases hJ
    rw [upd_ne _ _ _ this] at hJ; exact ⟨this, .inr ⟨hj, hJ⟩⟩
  have fro : ∀ j J, j ≠ f → j ≠ g → st.fr j = some J → st'.fr j = some J := fun j J a b c => by rw [h1, upd_ne _ _ _ b, upd_ne _ _ _ a]; exact c
  have ht' : ∀ z n, st'.tab z = some n ↔ st.tab z = some n ∧ z ∉ F.pids := by
    intro z n; rw [h2]; simp only; split <;> simp_all
  have hs : SInv st' := by
    refine h.s.done hF ha he ?_ ?_ ht' h3
    · intro j J hj hJ
      by_cases e : j = g
      · subst e; rw [hG] at hJ; cases hJ
        exact ⟨{ G with cur := c }, by rw [h1, upd_same], ⟨rfl, rfl, rfl⟩, rfl, .inr ⟨hup, c1⟩⟩
      · exact ⟨J, fro j J hj e hJ, .refl J, rfl, .inl ⟨fun q => by rw [hup] at q; cases q; exact e rfl, rfl⟩⟩
    · intro j J' hJ
      rcases hfr j J' hJ with ⟨a, ⟨rfl, rfl⟩ | ⟨b, d⟩⟩
      · exact ⟨a, G, hG, ⟨rfl, rfl, rfl⟩, rfl, .inr ⟨hup, c1⟩⟩
      · exact ⟨a, J', d, .refl _, rfl, .inl ⟨fun q => by rw [hup] at q; cases q; exact b rfl, rfl⟩⟩
  have ht : ∀ z n, st'.tab z = some n → st.tab z = some n := fun z n hz => ((ht' z n).1 hz).1
  refine ⟨hs, ?_, ?_, ?_⟩
  · intro j J hJ
    rcases hfr j J hJ with ⟨a, ⟨rfl, rfl⟩ | ⟨b, d⟩⟩
    · exact (h.t j G hG).resume hw hc
    · exact h.t j J d
  · intro j J hJ
    rcases hfr j J hJ with ⟨a, ⟨rfl, rfl⟩ | ⟨b, d⟩⟩
    · refine (h.x j G hG).r.fx rfl rfl fun e => ?_
      rcases c2 e with ⟨l, rfl⟩ | ⟨l, rfl⟩
      · exact (h.x j G hG).can (by rw [hw]; rfl)
      · exact h.g.sh f F hF ((h.x f F hF).can (by rw [hr]; rfl)).1 j hup G hG
    · exact h.x j J d
  · refine h.g.mv ?_ ?_ ?_
    · intro j J' hJ
      have hwt : j ≠ f → ∀ g' G' r lk, st.fr g' = some G' → G'.cur = .wait j r lk → st'.fr g' = some G' := by
        intro hj g' G' r' lk' q1 q2
        refine fro _ _ ?_ ?_ q1
        · rintro rfl; rw [hF] at q1; cases q1; rw [hr] at q2; cases q2
        · rintro rfl; rw [hG] at q1; cases q1; rw [hw] at q2; cases q2; exact hj rfl
      rcases hfr j J' hJ with ⟨a, ⟨rfl, rfl⟩ | ⟨b, d⟩⟩
      · exact ⟨G, hG, ⟨rfl, rfl, rfl⟩, fun cl m e => ⟨e, hwt a, fun P hP n hn => ⟨ht P n hn, ChK.of hs ht hn⟩, fun x al lk dt id he => ⟨dt, he⟩,
          fun ⟨σ, q⟩ => by rw [hw] at q; cases q⟩⟩
      · exact ⟨J', d, .refl _, fun cl m e => ⟨e, hwt a, fun P hP n hn => ⟨ht P n hn, ChK.of hs ht hn⟩, fun x al lk dt id he => ⟨dt, he⟩, fun a b => ⟨a, b⟩⟩⟩
    · intro j J' k r' l' hJ e K' hK
      rcases hfr j J' hJ with ⟨a, ⟨rfl, rfl⟩ | ⟨b, d⟩⟩
      · simp only at e; rw [e] at c1; cases c1
      · refine .inl ⟨J', ?_⟩
        rcases hfr k K' hK with ⟨_, ⟨rfl, rfl⟩ | ⟨_, d'⟩⟩
        · exact ⟨G, d, e, hG, rfl, rfl⟩
        · exact ⟨K', d, e, d', rfl, rfl⟩
    · intro j J' g' G' hJ hj hu hG'
      have key : ∃ J, st.fr j = some J ∧ J.sh = false := by
        rcases hfr j J' hJ with ⟨a, ⟨rfl, rfl⟩ | ⟨b, d⟩⟩
        · exact ⟨G, hG, hj⟩
        · exact ⟨J', d, hj⟩
      obtain ⟨J, q1, q2⟩ := key
      rcases hfr g' G' hG' with ⟨_, ⟨rfl, rfl⟩ | ⟨_, d'⟩⟩
      · exact ⟨J, G, q1, q2, hG, fun a b => ⟨a, b⟩⟩
      · exact ⟨J, G', q1, q2, d', fun a b => ⟨a, b⟩⟩

theorem step_fin {P st st' f F σ} (h : Inv P st) (hF : st.fr f = some F) (hr : F.cur = .sg σ) (he : F.ents = []) (hup : ∀ g, F.up ≠ .call g)
    (h1 : st'.fr = upd st.fr f none) (h2 : st'.tab = st.tab) (h3 : st'.nx = st.nx) : Inv P st' := by
  have ha : F.cur.act = true := by rw [hr]; rfl
  have hp : F.pids = [] := by
    have hu := h.s.up f F hF; unfold UpOk at hu
    cases e : F.up <;> simp only [e] at hu
    · exact hu.2.1
    · exact absurd e (hup _)
    · obtain ⟨_, _, _, _, _, _, _, _, q, _⟩ := hu; exact q
  have hfr : ∀ j J, st'.fr j = some J → j ≠ f ∧ st.fr j = some J := by
    rw [h1]; intro j J hJ
    have : j ≠ f := by rintro rfl; rw [upd_same] at hJ; cases hJ
    rw [upd_ne _ _ _ this] at hJ; exact ⟨this, hJ⟩
  have fro : ∀ j J, j ≠ f → st.fr j = some J → st'.fr j = some J := fun j J a c => by rw [h1, upd_ne _ _ _ a]; exact c
  have hs : SInv st' := h.s.done hF ha he (fun j J hj hJ => ⟨J, fro j J hj hJ, .refl J, rfl, .inl ⟨hup j, rfl⟩⟩)
    (fun j J hJ => ⟨(hfr j J hJ).1, J, (hfr j J hJ).2, .refl J, rfl, .inl ⟨hup j, rfl⟩⟩) (by rw [h2, hp]; simp) h3
  have ht : ∀ z n, st'.tab z = some n → st.tab z = some n := fun z n hz => by rw [h2] at hz; exact hz
  refine ⟨hs, fun j J hJ => h.t j J (hfr j J hJ).2, fun j J hJ => h.x j J (hfr j J hJ).2, h.g.mv ?_ ?_ ?_⟩
  · intro j J hJ
    refine ⟨J, (hfr j J hJ).2, .refl _, fun cl m e => ⟨e, ?_, fun P hP n hn => ⟨ht P n hn, ChK.of hs ht hn⟩, fun x al lk dt id he => ⟨dt, he⟩, fun a b => ⟨a, b⟩⟩⟩
    intro g' G' r lk q1 q2
    refine fro _ _ ?_ q1
    rintro rfl; rw [hF] at q1; cases q1; rw [hr] at q2; cases q2
  · intro j J k r lk hJ e K hK
    exact .inl ⟨J, K, (hfr j J hJ).2, e, (hfr k K hK).2, rfl, rfl⟩
  · intro j J g G hJ hs' hu hG
    exact ⟨J, G, (hfr j J hJ).2, hs', (hfr g G hG).2, fun a b => ⟨a, b⟩⟩

theorem step_loan {P st st' f F y p cl m g G x lk' k lk iy ny} (h : Inv P st) (hF : st.fr f = some F) (hr : F.cur = .run (.loan y p)) (hcx : F.cx = .fn cl m)
    (hup : F.up = .call g) (hG : st.fr g = some G) (hw : G.cur = .wait f (.bind x m lk' k) lk) (hy : look F.ents y = some iy) (hny : st.tab iy = some ny)
    (h1 : st'.fr = upd (upd st.fr f (some { F with cur := .parked [(y, (p, m))], ents := F.ents.filterMap (rparkE cl), cx := .top, sh := true }))
                g (some { G with cur := .run k, ents := .nam x .call [([], m)] lk' none st.nx (some f) :: G.ents }))
    (h2 : st'.tab = upd (shrink st F.pids cl) st.nx (some (kid iy ny p m g x (g :: G.anc)))) (h3 : st'.nx = st.nx + 1) : Inv P st' := by
  have ha : F.cur.act = true := by rw [hr]; rfl
  have hT := h.t f F hF
  unfold FT at hT; rw [hr] at hT; simp only at hT
  generalize hcx0 : F.cx = cx0 at hT
  have hgf : g ≠ f := by rintro rfl; rw [hF] at hG; cases hG; rw [hr] at hw; cases hw
  cases hT with
  | hyp a => exact a.elim
  | loan q1 q2 q3 q4 q5 =>
    rename_i cl' m'
    rw [hcx] at hcx0; cases hcx0
    obtain ⟨iy', ny', a1, a2, a3, a4, a5, a6⟩ := ok_rt h.s hF q1
    rw [hy] at a1; cases a1; rw [hny] at a2; cases a2
    have hTG := h.t g G hG
    unfold FT at hTG; rw [hw] at hTG; simp only [JRet] at hTG
    have hns : ∀ s lk ids cn, .scp s lk ids cn ∉ F.ents := fun s lk ids cn he => q2 _ (List.mem_map_of_mem (f := er) he)
    have hpk : ∀ {x kd al lk dt}, SEnt.nam x kd al lk dt ∈ (ers F.ents).filterMap (parkE cl) → ∃ dt' id pk, .nam x kd al lk dt' id pk ∈ F.ents.filterMap (rparkE cl) := by
      intro x kd al lk dt he; rw [← ers_park] at he
      obtain ⟨dt', id, pk, w, _⟩ := ers_nam he; exact ⟨dt', id, pk, w⟩
    obtain ⟨g₁, G₁, x₁, lk₁, k₁, l₁, e1, e2, e3, e4, e5⟩ := h.g.fn f F hF cl m hcx
    rw [hup] at e1; cases e1; rw [hG] at e2; cases e2; rw [hw] at e3; cases e3
    have hs : SInv st' := by
      refine h.s.loan hF ha hup hG ⟨_, hw⟩ hy hny rfl a5 a6 hns ?_ ?_ ?_ e4 (ers_fresh hTG.1) e5 h1 h2 h3
      · intro e he l hl
        have he' : ∃ e' ∈ F.ents.filterMap (rparkE cl), e'.lks = e.lks := by
          cases e with
          | nam x' kd al lk dt id pk =>
            by_cases hk : kd = .par
            · subst hk
              obtain ⟨_, _, _, _, _, q, _⟩ := h.s.nmd f F hF _ _ _ _ _ _ _ he
              subst q; cases hl
            · exact ⟨_, park_nam' he hk, rfl⟩
          | scp s lk ids cn => exact absurd he (hns _ _ _ _)
          | dfr | blk | tr | dm => cases hl
        obtain ⟨e', he', el⟩ := he'
        obtain ⟨kd, al, lk, dt, w1, w2⟩ := q3 (er e') (by rw [← ers_park]; exact List.mem_map_of_mem he') l (by rw [er_lks, el]; exact hl)
        obtain ⟨dt', id, pk, w⟩ := hpk w1
        exact ⟨kd, al, lk, dt', id, pk, w, w2⟩
      · obtain ⟨kd, al, lk, dt, w1, w2⟩ := q4
        obtain ⟨dt', id, pk, w⟩ := hpk w1
        exact ⟨kd, al, lk, dt', id, pk, w, w2⟩
      · rcases h.g.pb f F hF cl m hcx with d | ⟨⟨σ, d⟩, _⟩
        · exact d
        · rw [hr] at d; cases d
    have hfr : ∀ j J, st'.fr j = some J → (j = g ∧ J = { G with cur := .run k, ents := .nam x .call [([], m)] lk' none st.nx (some f) :: G.ents }) ∨
        (j ≠ g ∧ j = f ∧ J = { F with cur := .parked [(y, (p, m))], ents := F.ents.filterMap (rparkE cl), cx := .top, sh := true }) ∨ (j ≠ g ∧ j ≠ f ∧ st.fr j = some J) := by
      rw [h1]
      refine fr_cases (.inl ⟨rfl, rfl⟩) fun j J hk hG => ?_
      by_cases e : j = f
      · subst e; rw [upd_same] at hG; cases hG; exact .inr (.inl ⟨hk, rfl, rfl⟩)
      · rw [upd_ne _ _ _ e] at hG; exact .inr (.inr ⟨hk, e, hG⟩)
    have fro : ∀ j J, j ≠ f → j ≠ g → st.fr j = some J → st'.fr j = some J := fun j J a b c => by rw [h1, upd_ne _ _ _ b, upd_ne _ _ _ a]; exact c
    have hwt : ∀ j, j ≠ f → ∀ g' G' r lk, st.fr g' = some G' → G'.cur = .wait j r lk → st'.fr g' = some G' := by
      intro j hj g' G' r' lk' q1 q2
      refine fro _ _ ?_ ?_ q1
      · rintro rfl; rw [hF] at q1; cases q1; rw [hr] at q2; cases q2
      · rintro rfl; rw [hG] at q1; cases q1; rw [hw] at q2; cases q2; exact hj rfl
    have hsm : ∀ z n, st.tab z = some n → ∀ n', st'.tab z = some n' → (n'.hm = n.hm ∧ n'.nm = n.nm ∧ n'.bp = n.bp) ∧ (z ∉ F.pids → n' = n) := by
      intro z n hz n' hz'
      rw [h2, upd_ne _ _ _ (Nat.ne_of_lt (h.s.tabN z n hz))] at hz'
      simp only [shrink, hz, Option.bind_some] at hz'
      by_cases hp : z ∈ F.pids
      · simp only [hp, if_true] at hz'
        split at hz'
        · cases hz'
        · cases hz'; exact ⟨⟨rfl, rfl, rfl⟩, fun h => absurd hp h⟩
      · simp only [hp, if_false, Option.some.injEq] at hz'; subst hz'; exact ⟨⟨rfl, rfl, rfl⟩, fun _ => rfl⟩
    have hpid : ∀ j J, j ≠ f → st.fr j = some J → ∀ P ∈ J.pids, ∀ n, st'.tab P = some n → st.tab P = some n ∧ ChK st st' n := by
      intro j J hj hJ P hP n hn
      have b := h.s.pidN hJ hP
      have hn' := hn
      rw [h2, upd_ne _ _ _ (Nat.ne_of_lt b.1)] at hn'
      simp only [shrink, Option.bind_eq_some_iff] at hn'
      obtain ⟨n₀, w, _⟩ := hn'
      have hnp : P ∉ F.pids := fun hq => hj (((b.2 n₀ w).1).symm.trans ((h.s.pidN hF hq).2 n₀ w).1)
      have := (hsm P n₀ w n hn).2 hnp; subst this
      exact ⟨w, ChK.of' hs (fun z n a n' b => (hsm z n a n' b).1) hn⟩
    refine ⟨hs, ?_, ?_, ?_⟩
    · intro j J hJ
      rcases hfr j J hJ with ⟨rfl, rfl⟩ | ⟨_, rfl, rfl⟩ | ⟨_, _, a⟩
      · exact hTG.2.1
      · unfold FT; simp only [ers_park, true_and]; exact q5
      · exact h.t j J a
    · intro j J hJ
      rcases hfr j J hJ with ⟨rfl, rfl⟩ | ⟨_, rfl, rfl⟩ | ⟨_, _, a⟩
      · exact ((h.x j G hG).r.push rfl rfl).fx rfl rfl (fun e => by cases e)
      · have hx := h.x j F hF
        have hnd : NoDm (F.ents.filterMap (rparkE cl)) := by
          intro e he; obtain ⟨e', _, b⟩ := List.mem_filterMap.1 he
          cases e' <;> simp only [rparkE] at b <;> (try split at b) <;> (try split at b) <;> cases b <;> rfl
        have hdc : ∀ e : REnt, e.isDm = false → e.isDmCan = false := by
          intro e a; cases b : e.isDmCan
          · rfl
          · rw [dcd b] at a; cases a
        refine ⟨?_, ?_, ?_, ?_, fun e => by cases e⟩
        · rw [List.pairwise_filterMap]
          refine hx.rx.imp fun {a b} w a' ha' b' hb' => ⟨fun hq => ?_, fun hq => ?_⟩
          · have key : ∀ e e' : REnt, rparkE cl e = some e' → e'.isPar = e.isPar := by
              intro e e' b; cases e <;> simp only [rparkE] at b <;> (try split at b) <;> (try split at b) <;> cases b <;> simp_all [REnt.isPar]
            rw [key b b' hb']; exact w.1 (by rw [← key a a' ha']; exact hq)
          · have key : ∀ e e' : REnt, rparkE cl e = some e' → e'.isDm = false := by
              intro e e' b; cases e <;> simp only [rparkE] at b <;> (try split at b) <;> (try split at b) <;> cases b <;> rfl
            exact key b b' hb'
        · intro e he hd; rw [hdc e (hnd e he)] at hd; cases hd
        · intro r he; have := hnd _ he; cases this
        · intro x al lk dt id pk he
          obtain ⟨al', w, _⟩ := park_nam he; exact hx.pn _ _ _ _ _ _ w
      · exact h.x j J a
    · refine h.g.mv ?_ ?_ ?_
      · intro j J' hJ
        rcases hfr j J' hJ with ⟨rfl, rfl⟩ | ⟨_, rfl, rfl⟩ | ⟨_, b, a⟩
        · exact ⟨G, hG, ⟨rfl, rfl, rfl⟩, fun cl m e => ⟨e, hwt _ hgf, hpid _ G hgf hG, fun x al lk dt id he => ⟨dt, List.mem_cons_of_mem _ he⟩,
            fun ⟨σ, q⟩ => by rw [hw] at q; cases q⟩⟩
        · exact ⟨F, hF, ⟨rfl, rfl, rfl⟩, fun cl m e => by cases e⟩
        · exact ⟨J', a, .refl _, fun cl m e => ⟨e, hwt _ b, hpid _ J' b a, fun x al lk dt id he => ⟨dt, he⟩, fun a b => ⟨a, b⟩⟩⟩
      · intro j J' i r' l' hJ e K' hK
        rcases hfr j J' hJ with ⟨rfl, rfl⟩ | ⟨_, rfl, rfl⟩ | ⟨b1, b, a⟩
        · cases e
        · cases e
        · refine .inl ⟨J', ?_⟩
          rcases hfr _ K' hK with ⟨rfl, rfl⟩ | ⟨_, rfl, rfl⟩ | ⟨_, _, b⟩
          · exact ⟨G, a, e, hG, rfl, rfl⟩
          · obtain ⟨F₂, w1, w2, _⟩ := h.s.wait j J' a _ _ _ e
            rw [hF] at w1; cases w1; rw [hup] at w2; cases w2; exact absurd rfl b1
          · exact ⟨K', a, e, b, rfl, rfl⟩
      · intro j J' g' G' hJ hj hu hG'
        have key : ∀ J, st.fr j = some J → J.sh = false → J.up = .call g' → ∃ J G, st.fr j = some J ∧ J.sh = false ∧ st.fr g' = some G ∧ (G.sh = false → NoDm G.ents → G'.sh = false ∧ NoDm G'.ents) := by
          intro J q1 q2 q3
          rcases hfr g' G' hG' with ⟨rfl, rfl⟩ | ⟨_, rfl, rfl⟩ | ⟨_, _, b⟩
          · refine ⟨J, G, q1, q2, hG, fun a b => ⟨a, fun e he => ?_⟩⟩
            rcases List.mem_cons.1 he with rfl | he
            · rfl
            · exact b e he
          · have := h.s.kids hF ha q1 q3
            rw [(parked_sh (h.t j J q1) this.1).1] at q2; cases q2
          · exact ⟨J, G', q1, q2, b, fun a b => ⟨a, b⟩⟩
        rcases hfr j J' hJ with ⟨rfl, rfl⟩ | ⟨_, rfl, rfl⟩ | ⟨_, _, a⟩
        · exact key G hG hj hu
        · cases hj
        · exact key J' a hj hu

theorem Inv.step {P pol st st'} (h : Inv P st) (wf : ∀ f G, P.sg f = some G → WfFn P f G) (hs : Step P pol st st') : Inv P st' := by
  cases hs with
  | loc hF hl => exact Inv.loc h hF hl
  | own hF hr => exact step_own h hF hr rfl
  | ownB hF hr => exact (step_own h hF hr (by rfl)).logs rfl rfl rfl
  | mv hF hr hg => exact step_mv h hF hr hg
  | bor hF hr hy hny => exact step_bor h hF hr hy hny (by rename_i dt _ _ _; cases dt <;> rfl) rfl rfl rfl
  | call hF hr hG hg hH => exact step_call h wf hF hr hG hg hH
  | loan hF hr hcx hup hG hw hy hny => exact step_loan h hF hr hcx hup hG hw hy hny rfl rfl rfl
  | dfr hF hr => exact step_dfr h hF hr rfl rfl rfl
  | dfrR hF hr he => exact step_dfrR h hF hr he rfl rfl rfl
  | endB hF he hm => exact step_endB h hF he hm rfl rfl rfl
  | endN hF he hm hk hc => exact step_endN h hF he hm hc
  | endC hF he hm hH hp => exact step_endC h hF he hm hH hp
  | endP hF hr he => exact step_endP h hF hr he
  | scope hF hr => exact step_scope h hF hr rfl rfl rfl
  | spawn hF hr hg hr' hH => exact step_spawn h hF hr hg hr' hH
  | detach hF hr hg hH => exact step_detach h hF hr hg hH
  | cancel hF hr hσ he => exact step_cancel h hF hr he rfl rfl rfl
  | scpEnd hF hr he hno hσ hτ => exact step_scpEnd h hF hr he hno hτ rfl rfl rfl
  | ret hF hr he hup hG hw hc => exact step_ret h hF hr he hup hG hw hc rfl rfl rfl
  | fin hF hr he hup => exact step_fin h hF hr he hup rfl rfl rfl

theorem Inv.init {P main} (h : J0 P .top (.run main) []) : Inv P (init main) := by
  have hfr : ∀ f F, (Cleanup.init main).fr f = some F → f = 0 ∧ F = { cur := .run main, ents := [], cx := .top, up := .root, anc := [], tid := 0, cf := false, sh := false, pids := [] } := by
    intro f F hF; simp only [Cleanup.init, upd] at hF; split at hF
    · cases hF; exact ⟨by assumption, rfl⟩
    · cases hF
  have nt : ∀ z n, (Cleanup.init main).tab z ≠ some n := fun z n h => by cases h
  refine ⟨?_, ?_, ?_, ?_⟩
  · constructor
    · intro f F hF; obtain ⟨rfl, _⟩ := hfr f F hF; exact Nat.one_pos
    · intro z n h; exact absurd h (nt z n)
    · intro z n h; exact absurd h (nt z n)
    · intro z n _ _ h; exact absurd h (nt z n)
    · intro f F hF; obtain ⟨rfl, rfl⟩ := hfr f F hF; simp
    · intro f F hF; obtain ⟨rfl, rfl⟩ := hfr f F hF; exact ⟨rfl, rfl, rfl⟩
    · intro f F hF; obtain ⟨rfl, rfl⟩ := hfr f F hF; simp
    · intro f F hF; obtain ⟨rfl, rfl⟩ := hfr f F hF; simp
    · intro z n h; exact absurd h (nt z n)
    · intro z n h; exact absurd h (nt z n)
    · intro z n h; exact absurd h (nt z n)
    · intro f F hF; obtain ⟨rfl, rfl⟩ := hfr f F hF; exact .nil
    · intro f F hF; obtain ⟨rfl, rfl⟩ := hfr f F hF; exact .nil
    · intro f F hF; obtain ⟨rfl, rfl⟩ := hfr f F hF; simp
  · intro f F hF; obtain ⟨rfl, rfl⟩ := hfr f F hF; exact h
  · intro f F hF; obtain ⟨rfl, rfl⟩ := hfr f F hF; exact ⟨.nil, by simp, by simp, by simp, fun e => by cases e⟩
  · constructor <;> (intro f F hF; obtain ⟨rfl, rfl⟩ := hfr f F hF; simp)

theorem Steps.inv {P pol st st'} (hs : Steps P pol st st') (wf : ∀ f G, P.sg f = some G → WfFn P f G) (h : Inv P st) : Inv P st' := by
  induction hs with
  | refl => exact h
  | head a _ ih => exact ih (h.step wf a)
theorem Reach.inv {P pol main st} (wf : WfProg P main) (hs : Reach P pol main st) : Inv P st := Steps.inv hs wf.fns (.init wf.main)

/-! ## 8. Every use is of something alive that nobody else is in the way of -/

/-- the next thing `s` does is to use `x.p` with mode `m`: read or change it, borrow it, pass it, capture it.
    (`loan` isn't in this list: that it is allowed is part of the rule for `loan` itself.) -/
inductive Uses : Stmt → Var → Path → Mode → Prop
  | acc {m x p k} : Uses (.acc m x p k) x p m
  | bor {x m y p dt k} : Uses (.bor x m y p dt k) y p m
  | call {x f args gv k} {A : Arg} : A ∈ args → Uses (.call x f args gv k) A.y A.p A.m
  | spawn {args gv b k} {A : Arg} : A ∈ args → Uses (.spawn args gv b k) A.y A.p A.m

theorem okArgs_mem {S args} (h : OkArgs S args) : ∀ A ∈ args, Ok S A.y A.p A.m := by
  induction args with
  | nil => simp
  | cons B as ih =>
    intro A hA
    rcases List.mem_cons.1 hA with rfl | hA
    · exact h.1
    · exact ih h.2.2 A hA

theorem ok_give {st f F gv S' ow x p m} (hs : SInv st) (hF : st.fr f = some F) (hg : SGive (ers F.ents) gv S' ow) (h : Ok S' x p m) : Ok (ers F.ents) x p m := by
  cases hg with
  | no => exact h
  | yes h1 h2 =>
    rename_i a y al lk dt
    obtain ⟨⟨kd, al', lk', dt', w1, w2⟩, w3⟩ := h
    refine ⟨⟨kd, al', lk', dt', (List.mem_filter.1 w1).1, w2⟩, fun e he l hl => ?_⟩
    by_cases hy : e.isNam y = true
    · obtain ⟨e', he', rfl⟩ := List.mem_map.1 he
      obtain ⟨dt'', id, pk, w4, _⟩ := ers_nam h1
      have := mem_dis (hs.nms f F hF) w4 he' y (by simp [REnt.isNam]) (by rw [← er_isNam]; exact hy)
      subst this
      obtain ⟨_, _, _, _, _, _, q, _⟩ := hs.nmd f F hF _ _ _ _ _ _ _ w4
      subst q; cases hl
    · exact w3 e (List.mem_filter.2 ⟨he, by simpa using hy⟩) l hl

theorem uses_ok {P st f F s x p m} (h : Inv P st) (hF : st.fr f = some F) (hr : F.cur = .run s) (hu : Uses s x p m) : Ok (ers F.ents) x p m := by
  have hT := h.t f F hF
  unfold FT at hT; rw [hr] at hT; simp only at hT
  generalize F.cx = cx0 at hT
  cases hu with
  | acc => cases hT with | hyp a => exact a.elim | acc a _ => exact a
  | bor => cases hT with | hyp a => exact a.elim | bor _ a _ => exact a
  | call hA => cases hT with | hyp a => exact a.elim | call _ g _ a => exact ok_give h.s hF g (okArgs_mem a _ hA)
  | spawn hA => cases hT with | hyp a => exact a.elim | spawn g a => exact ok_give h.s hF g (okArgs_mem a _ hA)

/-- every borrow leads to an owner that is still there -/
theorem SInv.root {st} (h : SInv st) : ∀ z n, st.tab z = some n → ∃ o, st.tab n.rt = some o ∧ o.ch = [] ∧ (n.rt = z ∨ n.rt ∈ n.ch) := by
  intro z
  induction z using Nat.strongRecOn with
  | ind z ih =>
    intro n hn
    rcases h.par z n hn with ⟨a, b⟩ | ⟨y, ny, a, b, c, d⟩
    · exact ⟨n, by rw [b]; exact hn, a, .inl b⟩
    · obtain ⟨o, e1, e2, e3⟩ := ih y b ny c
      refine ⟨o, by rw [d.1]; exact e1, e2, .inr ?_⟩
      rw [a, d.1]; simp only [List.mem_cons]; exact e3

/-- The frame `f` is about to use the real place `(o, q)` with mode `m`, through the borrow (or owner) `z`:
    `o` is the owner's id, `q` the path below it. -/
structure Touch (st : State) (f : Nat) (z : Nat) (n : Node) (o : Nat) (q : Path) (m : Mode) : Prop where
  ex : ∃ F s x p, st.fr f = some F ∧ F.cur = .run s ∧ Uses s x p m ∧ look F.ents x = some z ∧ st.tab z = some n ∧ o = n.rt ∧ q = n.bp ++ p

/-- what an accepted program knows about a use -/
theorem Inv.touch {P st f F s x p m} (h : Inv P st) (hF : st.fr f = some F) (hr : F.cur = .run s) (hu : Uses s x p m) :
    ∃ z n, look F.ents x = some z ∧ st.tab z = some n ∧ n.hm = f ∧ Cov n.al (p, m) ∧
      ∀ w n', st.tab w = some n' → w ≠ z → w ∉ n.ch → n'.rt = n.rt → ∀ b ∈ n'.al, ¬ Clash (n.bp ++ p, m) (n'.bp ++ b.1, b.2) := by
  obtain ⟨z, n, a1, a2, a3, a4, a5, a6⟩ := ok_rt h.s hF (uses_ok h hF hr hu)
  refine ⟨z, n, a1, a2, a3, a5, fun w n' hw hne hnc hrt b hb => ?_⟩
  have := (h.s.newright hF (by rw [hr]; rfl) a2 a3 a5 a6 (hm' := 0) (nm' := 0) (fs' := [])).2 w n' hw hne hnc
  simpa using this hrt.symm ([], m) (by simp [kid]) b hb

/-- **Claim 3, and the heart of claim 2.** In any state an accepted program can reach, whatever any frame of any task
    is about to use (in ordinary code, in a `defer`, in a drop body, after an error or a cancellation) is alive,
    its owner is alive, it is allowed to use it that way, and no other live borrow that this one was not made from
    has a conflicting right. -/
theorem use_is_safe {P pol main st f F s x p m} (wf : WfProg P main) (hs : Reach P pol main st)
    (hF : st.fr f = some F) (hr : F.cur = .run s) (hu : Uses s x p m) :
    ∃ z n o, look F.ents x = some z ∧ st.tab z = some n ∧ st.tab n.rt = some o ∧ o.ch = [] ∧ Cov n.al (p, m) ∧
      ∀ w n', st.tab w = some n' → w ≠ z → w ∉ n.ch → n'.rt = n.rt → ∀ b ∈ n'.al, ¬ Clash (n.bp ++ p, m) (n'.bp ++ b.1, b.2) := by
  have h := hs.inv wf
  obtain ⟨z, n, a1, a2, a3, a4, a5⟩ := h.touch hF hr hu
  obtain ⟨o, b1, b2, _⟩ := h.s.root z n a2
  exact ⟨z, n, o, a1, a2, b1, b2, a4, a5⟩

/-- Two frames that could both run next never use overlapping places when one of the two changes something: no data race. -/
theorem no_race {P pol main st f g z z' n n' o q q' m m'} (wf : WfProg P main) (hs : Reach P pol main st) (hfg : f ≠ g)
    (h1 : Touch st f z n o q m) (h2 : Touch st g z' n' o q' m') : ¬ Clash (q, m) (q', m') := by
  have h := hs.inv wf
  obtain ⟨F, s, x, p, a1, a2, a3, a4, a5, a6, rfl⟩ := h1.ex
  obtain ⟨G, t, y, r, b1, b2, b3, b4, b5, b6, rfl⟩ := h2.ex
  obtain ⟨z₁, n₁, c1, c2, c3, c4, c5⟩ := h.touch a1 a2 a3
  rw [a4] at c1; cases c1; rw [a5] at c2; cases c2
  obtain ⟨z₂, n₂, d1, d2, d3, d4, d5⟩ := h.touch b1 b2 b3
  rw [b4] at d1; cases d1; rw [b5] at d2; cases d2
  have hne : z ≠ z' := by rintro rfl; rw [a5] at b5; cases b5; exact hfg (c3.symm.trans d3)
  intro hc
  by_cases hz : z' ∈ n.ch
  · have hz2 : z ∉ n'.ch := fun h2 => Nat.lt_asymm (h.s.chain z n a5 z' hz).1 (h.s.chain z' n' b5 z h2).1
    obtain ⟨a, w1, w2, w3⟩ := c4
    exact d5 z n a5 hne hz2 (a6.symm.trans b6) a w1 (hc.symm.symm.up (b := (n.bp ++ a.1, a.2)) ((List.prefix_append_right_inj _).2 w2) w3).symm
  · obtain ⟨a, w1, w2, w3⟩ := d4
    exact c5 z' n' b5 (Ne.symm hne) hz (b6.symm.trans a6) a w1 (hc.symm.up (b := (n'.bp ++ a.1, a.2)) ((List.prefix_append_right_inj _).2 w2) w3).symm

/-- Every name in the table of every frame, a waiting one included, stands for something that is alive and whose owner is alive. -/
theorem names_alive {P pol main st f F x kd al lk dt id pk} (wf : WfProg P main) (hs : Reach P pol main st)
    (hF : st.fr f = some F) (he : .nam x kd al lk dt id pk ∈ F.ents) :
    ∃ n o, st.tab id = some n ∧ n.al = al ∧ st.tab n.rt = some o ∧ o.ch = [] := by
  have h := hs.inv wf
  obtain ⟨n, a, b, c, d, _⟩ := h.s.nmd f F hF _ _ _ _ _ _ _ he
  obtain ⟨o, e1, e2, _⟩ := h.s.root id n a
  exact ⟨n, o, a, d, e1, e2⟩

/-! ## 9. How a step changes things: the past stays as it was -/

/-- the same borrow later: only its rights may have shrunk -/
def NLe (n' n : Node) : Prop := n' = { n with al := n'.al } ∧ ∀ a ∈ n'.al, Cov n.al a
theorem Cov.self {al : List Rt} {a} (h : a ∈ al) : Cov al a := ⟨a, h, List.prefix_rfl, by unfold MLe; cases a.2 <;> simp⟩
theorem NLe.refl (n) : NLe n n := ⟨rfl, fun a h => Cov.self h⟩
theorem NLe.trans {a b c} (h : NLe a b) (h' : NLe b c) : NLe a c := by
  refine ⟨?_, fun x hx => (h.2 x hx).trans h'.2⟩
  rw [h.1, h'.1]

structure Past (st st' : State) : Prop where
  nx : st.nx ≤ st'.nx
  tab : ∀ z n', z < st.nx → st'.tab z = some n' → ∃ n, st.tab z = some n ∧ NLe n' n
  fr : ∀ f F', f < st.nx → st'.fr f = some F' → ∃ F, st.fr f = some F ∧ SameF F F'
theorem Past.refl (st) : Past st st := ⟨Nat.le_refl _, fun _ n _ h => ⟨n, h, .refl n⟩, fun _ F _ h => ⟨F, h, .refl F⟩⟩
theorem Past.trans {a b c} (h : Past a b) (h' : Past b c) : Past a c := by
  refine ⟨Nat.le_trans h.nx h'.nx, fun z n' hz hn => ?_, fun f F' hf hF => ?_⟩
  · obtain ⟨n, a1, a2⟩ := h'.tab z n' (Nat.lt_of_lt_of_le hz h.nx) hn
    obtain ⟨m, b1, b2⟩ := h.tab z n hz a1
    exact ⟨m, b1, a2.trans b2⟩
  · obtain ⟨F, a1, a2⟩ := h'.fr f F' (Nat.lt_of_lt_of_le hf h.nx) hF
    obtain ⟨G, b1, b2⟩ := h.fr f F hf a1
    exact ⟨G, b1, a2.up.trans b2.up, a2.anc.trans b2.anc, a2.pids.trans b2.pids⟩

theorem past_fr {st : State} {fr' : Nat → Option Frame} {f F F'} (hF : st.fr f = some F) (hs : SameF F F') (h : ∀ g G, g < st.nx → fr' g = some G → g ≠ f → ∃ G₀, st.fr g = some G₀ ∧ SameF G₀ G)
    (e : ∀ G, f < st.nx → fr' f = some G → G = F') : ∀ g G, g < st.nx → fr' g = some G → ∃ G₀, st.fr g = some G₀ ∧ SameF G₀ G := by
  intro g G hg hG
  by_cases q : g = f
  · subst q; rw [e G hg hG]; exact ⟨F, hF, hs⟩
  · exact h g G hg hG q
theorem past_upd {st : State} {f F F'} (hF : st.fr f = some F) (hs : SameF F F') : ∀ g G, g < st.nx → upd st.fr f (some F') g = some G → ∃ G₀, st.fr g = some G₀ ∧ SameF G₀ G :=
  past_fr hF hs (fun g G _ h q => ⟨G, by rwa [upd_ne _ _ _ q] at h, .refl G⟩) (fun G _ h => by rw [upd_same] at h; cases h; rfl)
theorem past_new {st : State} {n' : Node} : ∀ z n, z < st.nx → upd st.tab st.nx (some n') z = some n → ∃ m, st.tab z = some m ∧ NLe n m :=
  fun z n hz h => ⟨n, by rwa [upd_ne _ _ _ (Nat.ne_of_lt hz)] at h, .refl n⟩
theorem past_id {st : State} : ∀ z n, z < st.nx → st.tab z = some n → ∃ m, st.tab z = some m ∧ NLe n m := fun z n _ h => ⟨n, h, .refl n⟩
theorem past_del {st : State} {i} : ∀ z n, z < st.nx → upd st.tab i none z = some n → ∃ m, st.tab z = some m ∧ NLe n m := by
  intro z n _ h; unfold upd at h; split at h
  · cases h
  · exact ⟨n, h, .refl n⟩
theorem past_if {st : State} {l : List Nat} : ∀ z n, z < st.nx → (if z ∈ l then none else st.tab z) = some n → ∃ m, st.tab z = some m ∧ NLe n m := by
  intro z n _ h; split at h
  · cases h
  · exact ⟨n, h, .refl n⟩

theorem past_own {st f F x dt c} (hF : st.fr f = some F) : Past st (ownF st f F x dt c) :=
  ⟨Nat.le_succ _, past_new, past_upd hF ⟨rfl, rfl, rfl⟩⟩
theorem past_give {st f F gv st₁ F₁ og} (hF : st.fr f = some F) (hg : RGive st f F gv st₁ F₁ og) : Past st st₁ ∧ st₁.fr f = some F₁ := by
  cases hg with
  | no => exact ⟨.refl _, hF⟩
  | yes he => exact ⟨⟨Nat.le_refl _, past_del, past_upd hF ⟨rfl, rfl, rfl⟩⟩, by simp [relF, upd_same]⟩
theorem past_launch {st f F F' args fs H} (hF : st.fr f = some F) (hs : SameF F F') : Past st (launch st f F.ents F' args fs H) ∧ (launch st f F.ents F' args fs H).fr st.nx = some H := by
  refine ⟨⟨by simp only [launch]; omega, fun z n hz h => ⟨n, by rw [← addArgs_old hz (es := F.ents) (hm := st.nx) (fs := fs) (args := args)]; exact h, .refl n⟩, fun g G hg h => ?_⟩, by simp only [launch, upd_same]⟩
  simp only [launch] at h
  rw [upd_ne _ _ _ (Nat.ne_of_lt hg)] at h
  exact past_upd hF hs g G hg h
theorem past_hand {st h H og} (hH : st.fr h = some H) : Past st (hand st h H og) := by
  cases og with
  | none => exact .refl _
  | some q => exact past_own hH

theorem past_lh {st f F F' args fs H og} (hF : st.fr f = some F) (hs : SameF F F') : Past st (hand (launch st f F.ents F' args fs H) st.nx H og) :=
  (past_launch hF hs).1.trans (past_hand (past_launch hF hs).2)

theorem Inv.past {P pol st st'} (h : Inv P st) (hs : Step P pol st st') : Past st st' := by
  cases hs with
  | loc hF hl => exact ⟨Nat.le_refl _, past_id, past_upd hF ⟨rfl, rfl, rfl⟩⟩
  | own hF hr => exact past_own hF
  | ownB hF hr => exact ⟨Nat.le_succ _, past_new, past_upd hF ⟨rfl, rfl, rfl⟩⟩
  | mv hF hr hg => obtain ⟨a, b⟩ := past_give hF hg; exact a.trans (past_own b)
  | bor hF hr hy hny => exact ⟨Nat.le_succ _, past_new, past_upd hF ⟨rfl, rfl, rfl⟩⟩
  | call hF hr hG hg hH => obtain ⟨a, b⟩ := past_give hF hg; exact a.trans (past_lh b ⟨rfl, rfl, rfl⟩)
  | spawn hF hr hg hr' hH => obtain ⟨a, b⟩ := past_give hF hg; exact a.trans (past_lh b ⟨rfl, rfl, rfl⟩)
  | detach hF hr hg hH => obtain ⟨a, b⟩ := past_give hF hg; exact a.trans (past_lh b ⟨rfl, rfl, rfl⟩)
  | loan hF hr hcx hup hG hw hy hny =>
    rename_i f F y p cl m g G x lk' k lk iy ny
    refine ⟨Nat.le_succ _, ?_, ?_⟩
    · intro z n hz hn
      simp only at hn
      rw [upd_ne _ _ _ (Nat.ne_of_lt hz)] at hn
      simp only [shrink, Option.bind_eq_some_iff] at hn
      obtain ⟨n₀, a, b⟩ := hn
      obtain ⟨g₁, G₁, x₁, lk₁, k₁, l₁, e1, e2, e3, e4, e5⟩ := h.g.fn f F hF cl m hcx
      by_cases hp : z ∈ F.pids
      · simp only [hp, if_true] at b
        split at b
        · cases b
        · cases b; exact ⟨n₀, a, rfl, (e4 z hp n₀ a).1⟩
      · simp only [hp, if_false] at b; cases b; exact ⟨_, a, .refl _⟩
    · intro j J hj hJ
      simp only at hJ
      by_cases e : j = g
      · subst e; rw [upd_same] at hJ; cases hJ; exact ⟨G, hG, rfl, rfl, rfl⟩
      · rw [upd_ne _ _ _ e] at hJ; exact past_upd hF (by exact ⟨rfl, rfl, rfl⟩) j J hj hJ
  | dfr hF hr => exact ⟨Nat.le_succ _, past_id, past_upd hF ⟨rfl, rfl, rfl⟩⟩
  | dfrR hF hr he => exact ⟨Nat.le_refl _, past_id, past_upd hF ⟨rfl, rfl, rfl⟩⟩
  | endB hF he hm => exact ⟨Nat.le_refl _, past_id, past_upd hF ⟨rfl, rfl, rfl⟩⟩
  | endN hF he hm hk hc => exact ⟨Nat.le_refl _, past_del, past_upd hF ⟨rfl, rfl, rfl⟩⟩
  | endC hF he hm hH hp =>
    refine ⟨Nat.le_refl _, past_del, fun j J hj hJ => ?_⟩
    simp only [setF, relF] at hJ
    rename_i k _ _
    by_cases e : j = k
    · subst e; rw [upd_same] at hJ; cases hJ; exact ⟨_, hH, rfl, rfl, rfl⟩
    · rw [upd_ne _ _ _ e] at hJ; exact past_upd hF (by exact ⟨rfl, rfl, rfl⟩) j J hj hJ
  | endP hF hr he => exact ⟨Nat.le_refl _, past_id, past_upd hF ⟨rfl, rfl, rfl⟩⟩
  | scope hF hr => exact ⟨Nat.le_succ _, past_id, past_upd hF ⟨rfl, rfl, rfl⟩⟩
  | cancel hF hr hσ he =>
    rename_i f F σ s lk ids es
    refine ⟨Nat.le_refl _, past_id, past_fr (F' := { F with ents := .scp s lk ids true :: es }) hF ⟨rfl, rfl, rfl⟩ (fun j J hj hJ hne => ?_) (fun G _ h => by simp only [upd_same, Option.some.injEq] at h; exact h.symm)⟩
    simp only [upd_ne _ _ _ hne] at hJ
    simp only [Cleanup.cancelKids, Option.map_eq_some_iff] at hJ
    obtain ⟨G, a, b⟩ := hJ
    refine ⟨G, a, ?_⟩
    split at b <;> subst b <;> exact ⟨rfl, rfl, rfl⟩
  | scpEnd hF hr he hno hσ hτ => exact ⟨Nat.le_refl _, past_if, past_upd hF ⟨rfl, rfl, rfl⟩⟩
  | ret hF hr he hup hG hw hc =>
    refine ⟨Nat.le_refl _, past_if, fun j J hj hJ => ?_⟩
    simp only at hJ
    rename_i g _ _ _ _
    by_cases e : j = g
    · subst e; rw [upd_same] at hJ; cases hJ; exact ⟨_, hG, rfl, rfl, rfl⟩
    · rw [upd_ne _ _ _ e] at hJ; unfold upd at hJ; split at hJ
      · cases hJ
      · exact ⟨J, hJ, .refl _⟩
  | fin hF hr he hup =>
    refine ⟨Nat.le_refl _, past_id, fun j J hj hJ => ?_⟩
    simp only [upd] at hJ; split at hJ
    · cases hJ
    · exact ⟨J, hJ, .refl _⟩

theorem Steps.past {P pol st st'} (hs : Steps P pol st st') (wf : ∀ f G, P.sg f = some G → WfFn P f G) (h : Inv P st) : Past st st' := by
  induction hs with
  | refl => exact .refl _
  | head a _ ih => exact (h.past a).trans (ih (h.step wf a))

/-! ## 10. While cleanup waits, nobody gets in its way -/

/-- where a node was made: inside its home frame, or (a capture) just outside the task -/
theorem SInv.homefs {st} (h : SInv st) {y n f F} (hy : st.tab y = some n) (hm : n.hm = f) (hF : st.fr f = some F) :
    n.fs = f :: F.anc ∨ ∃ g s, F.up = .task g s ∧ n.fs = F.anc := by
  obtain ⟨k, K, hK, hh⟩ := h.hold y n hy
  rcases hh with hh | ⟨x, kd, al, lk, dt, pk, he, hk⟩ | ⟨s, lk, ids, cn, he, hi⟩
  · obtain ⟨_, w⟩ := h.pidN hK hh
    have w1 := (w n hy).1
    rw [hm] at w1; subst w1
    rw [hF] at hK; cases hK
    have hu := h.up f F hF
    unfold UpOk at hu
    split at hu
    · rw [hu.2.1] at hh; cases hh
    · obtain ⟨_, _, _, _, q, _⟩ := hu; exact .inl ((q y hh).2.2 n hy).2
    · obtain ⟨_, _, _, _, _, _, _, _, q, _⟩ := hu; rw [q] at hh; cases hh
  · obtain ⟨n', a, b, c, d, e⟩ := h.nmd k K hK _ _ _ _ _ _ _ he
    rw [hy] at a; cases a
    rw [hm] at b; subst b; rw [hF] at hK; cases hK
    cases kd
    · exact .inl e.2.2.2
    · exact .inl e.2.2
    · exact .inl e.1
    · exact absurd rfl hk
  · obtain ⟨_, w⟩ := h.scp k K hK s lk ids cn he
    obtain ⟨n', a, _, c, d⟩ := w y hi
    rw [hy] at a; cases a
    have := d F (by rw [hm]; exact hF)
    refine .inr ⟨k, s, this, ?_⟩
    have hu := h.up f F hF
    unfold UpOk at hu; simp only [this] at hu
    obtain ⟨K', _, _, _, e1, _, e2, _⟩ := hu
    rw [hK] at e1; cases e1; rw [c, e2]

/-- anything made inside the call `g` was made from an owner of `g` or something under it, or from a parameter of `g` -/
theorem SInv.climb {st} (h : SInv st) {g G k} (hG : st.fr g = some G) (hup : G.up = .call k) : ∀ w n, st.tab w = some n → g ∈ n.fs →
    (∃ o, st.tab n.rt = some o ∧ o.ch = [] ∧ g ∈ o.fs) ∨ ∃ P nP, P ∈ G.pids ∧ st.tab P = some nP ∧ g ∈ nP.fs ∧ Sub n nP := by
  intro w
  induction w using Nat.strongRecOn with
  | ind w ih =>
    intro n hw hg
    rcases h.par w n hw with ⟨a, b⟩ | ⟨y, ny, a, b, c, d⟩
    · exact .inl ⟨n, by rw [b]; exact hw, a, hg⟩
    · by_cases hy : g ∈ ny.fs
      · rcases ih y b ny c hy with ⟨o, e1, e2, e3⟩ | ⟨P, nP, e1, e2, e3, e4⟩
        · exact .inl ⟨o, by rw [d.1]; exact e1, e2, e3⟩
        · exact .inr ⟨P, nP, e1, e2, e3, d.trans e4⟩
      · -- the border: `w` is a parameter of `g`
        have link : ∀ f lk, Link st f lk n → ny.hm = f := by
          rintro f lk ⟨y', ch, ny', pre, h1, h2, h3, _⟩
          rw [a] at h1; cases h1; rw [c] at h2; cases h2; exact h3
        have hin : ∀ f F, st.fr f = some F → ny.hm = f → g ∈ f :: F.anc → False := by
          intro f F hF hm hgf
          rcases h.homefs c hm hF with q | ⟨k', s, q1, q2⟩
          · exact hy (q ▸ hgf)
          · rcases List.mem_cons.1 hgf with rfl | hgf
            · rw [hG] at hF; cases hF; rw [hup] at q1; cases q1
            · exact hy (q2 ▸ hgf)
        obtain ⟨f, F, hF, hh⟩ := h.hold w n hw
        rcases hh with hh | ⟨x, kd, al, lk, dt, pk, he, hk⟩ | ⟨s, lk, ids, cn, he, hi⟩
        · have hu := h.up f F hF
          unfold UpOk at hu
          split at hu
          · rw [hu.2.1] at hh; cases hh
          · rename_i j hj
            obtain ⟨J, q1, q2, q3, q4, q5⟩ := hu
            have hl : ∃ lk, Link st j lk n := by
              rcases q5 with ⟨_, r, lk, _, q⟩ | ⟨_, x, al, lk, dt, id, _, q⟩
              · exact ⟨lk, q w hh n hw⟩
              · exact ⟨lk, q w hh n hw⟩
            obtain ⟨lk, hl⟩ := hl
            have hfs := ((q4 w hh).2.2 n hw).2
            rw [hfs] at hg
            rcases List.mem_cons.1 hg with rfl | hg
            · rw [hG] at hF; cases hF
              exact .inr ⟨w, n, hh, hw, by rw [hfs]; exact List.mem_cons_self, .refl n⟩
            · rw [q2] at hg; exact (hin j J q1 (link _ _ hl) hg).elim
          · obtain ⟨_, _, _, _, _, _, _, _, q, _⟩ := hu; rw [q] at hh; cases hh
        · obtain ⟨n', a1, b1, c1, d1, e⟩ := h.nmd f F hF _ _ _ _ _ _ _ he
          rw [hw] at a1; cases a1
          cases kd
          · rw [e.1] at a; cases a
          · exact (hin f F hF (link _ _ e.2.1) (e.2.2 ▸ hg)).elim
          · obtain ⟨e0, k', K, lk', _, e1, e2, _, e3⟩ := e
            have hu := h.up k' K e1
            unfold UpOk at hu; simp only [e2] at hu
            obtain ⟨F', u1, u2, _⟩ := hu
            rw [hF] at u1; cases u1
            exact (hin k' K e1 (link _ _ e3) (by rw [u2]; exact List.mem_cons_of_mem _ (e0 ▸ hg))).elim
          · exact absurd rfl hk
        · obtain ⟨hs, w'⟩ := h.scp f F hF s lk ids cn he
          obtain ⟨n', a1, b1, c1, _⟩ := w' w hi
          rw [hw] at a1; cases a1
          rw [c1] at hg
          rcases List.mem_cons.1 hg with rfl | hg
          · rw [hG] at hs; cases hs
          · exact (hin f F hF (link _ _ b1) hg).elim

/-- `z` was not made through anything of the call `g`; in particular not through what `g` loaned -/
def Outside (st : State) (g z : Nat) (n : Node) : Prop := ∀ y ny, (y = z ∨ y ∈ n.ch) → st.tab y = some ny → g ∉ ny.fs

/-- **Claim 2.** The call `g` has loaned and its cleanup waits (`st₀`). Take any use by any frame at that time
    that does not go through the loan (or anything else of `g`), and any later use (`st₁`) by the cleanup of `g`, or by a function or a task
    that cleanup started. The two never overlap with one of them changing something. -/
theorem waiting_cleanup_undisturbed {P pol main st₀ st₁ g G lk f z n o q m} (wf : WfProg P main) (h0 : Reach P pol main st₀)
    (hG : st₀.fr g = some G) (hp : G.cur = .parked lk) (hu : Touch st₀ f z n o q m) (ho : Outside st₀ g z n)
    (h01 : Steps P pol st₀ st₁) {j J z' n' q' m'} (hJ : st₁.fr j = some J) (hj : j = g ∨ g ∈ J.anc) (hg1 : ∃ G₁, st₁.fr g = some G₁)
    (hu' : Touch st₁ j z' n' o q' m') : ¬ Clash (q, m) (q', m') := by
  have h := h0.inv wf
  have h' := h01.inv wf.fns h
  have hpast := h01.past wf.fns h
  have hup : ∃ k, G.up = .call k := by
    have hu := h.s.up g G hG; unfold UpOk at hu
    split at hu
    · rw [hp] at hu; cases hu.2.2
    · exact ⟨_, by assumption⟩
    · obtain ⟨_, _, _, _, _, _, _, _, _, q⟩ := hu; rw [hp] at q; cases q
  obtain ⟨k, hup⟩ := hup
  obtain ⟨G₁, hG₁⟩ := hg1
  obtain ⟨G₀, w1, w2⟩ := hpast.fr g G₁ (h.s.frN g G hG) hG₁
  rw [hG] at w1; cases w1
  obtain ⟨F, s, x, p, a1, a2, a3, a4, a5, a6, rfl⟩ := hu.ex
  obtain ⟨J', t, y, r, b1, b2, b3, b4, b5, b6, rfl⟩ := hu'.ex
  rw [hJ] at b1; cases b1
  obtain ⟨z₁, n₁, c1, c2, c3, c4, c5⟩ := h.touch a1 a2 a3
  rw [a4] at c1; cases c1; rw [a5] at c2; cases c2
  obtain ⟨z₂, n₂, d1, d2, d3, d4, d5⟩ := h'.touch hJ b2 b3
  rw [b4] at d1; cases d1; rw [b5] at d2; cases d2
  have hup₁ : G₁.up = .call k := by rw [w2.up]; exact hup
  have hin : g ∈ n'.fs := by
    rcases h'.s.homefs b5 d3 hJ with q | ⟨k', s', q1, q2⟩
    · rw [q]; rcases hj with rfl | hj
      · exact List.mem_cons_self
      · exact List.mem_cons_of_mem _ hj
    · rw [q2]; rcases hj with rfl | hj
      · rw [hG₁] at hJ; cases hJ; rw [hup₁] at q1; cases q1
      · exact hj
  rcases h'.s.climb hG₁ hup₁ z' n' b5 hin with ⟨o₁, e1, e2, e3⟩ | ⟨P, nP, e1, e2, e3, e4⟩
  · exfalso
    obtain ⟨o₀, r1, r2, r3⟩ := h.s.root z n a5
    rw [← a6] at r1 r3
    obtain ⟨o₂, s1, s2⟩ := hpast.tab o o₁ (h.s.tabN _ _ r1) (by rw [b6]; exact e1)
    rw [r1] at s1; cases s1
    exact ho o o₀ (by rcases r3 with r3 | r3; exact .inl r3; exact .inr r3) r1 (by rw [s2.1] at e3; exact e3)
  · have hP : P ∈ G.pids := by rw [← w2.pids]; exact e1
    obtain ⟨n₀, s1, s2⟩ := hpast.tab P nP (h.s.pidN hG hP).1 e2
    have hgP : g ∈ n₀.fs := by rw [s2.1] at e3; exact e3
    have hne : P ≠ z := fun e => ho P n₀ (.inl e) s1 hgP
    have hnc : P ∉ n.ch := fun e => ho P n₀ (.inr e) s1 hgP
    have hrt : n₀.rt = n.rt := by
      have := e4.1; rw [s2.1] at this
      exact this.symm.trans (b6.symm.trans a6)
    have hbp : nP.bp = n₀.bp := by rw [s2.1]
    obtain ⟨a, t1, t2, t3⟩ := d4
    obtain ⟨b, t4, t5, t6⟩ := e4.2 a t1
    obtain ⟨c, t7, t8, t9⟩ := s2.2 b t4
    intro hc
    refine c5 P n₀ s1 hne hnc hrt c t7 (hc.symm.up (b := (n₀.bp ++ c.1, c.2)) ?_ (t3.trans (t6.trans t9))).symm
    refine ((List.prefix_append_right_inj _).2 t8).trans ?_
    rw [← hbp]
    exact t5.trans ((List.prefix_append_right_inj _).2 t2)

/-! ## 11. Every `defer` runs exactly once, newest first -/

/-- the open `defer`s (`true`) and `scope`s (`false`) of a table, newest first -/
def ski : REnt → Option (Nat × Bool)
  | .dfr i _ => some (i, true)
  | .scp s _ _ _ => some (s, false)
  | _ => none
abbrev sk (es : List REnt) : List (Nat × Bool) := es.filterMap ski
def K (st : State) (g : Nat) : List (Nat × Bool) := match st.fr g with | some G => sk G.ents | none => []

theorem K_some {st g G} (h : st.fr g = some G) : K st g = sk G.ents := by simp [K, h]
theorem K_none {st g} (h : st.fr g = none) : K st g = [] := by simp [K, h]
theorem K_upd {st st' : State} {f F'} (h : st'.fr = upd st.fr f (some F')) (g) : K st' g = if g = f then sk F'.ents else K st g := by
  unfold K; rw [h]; by_cases e : g = f
  · subst e; simp [upd_same]
  · simp [upd_ne _ _ _ e, e]
theorem K_mem {st g i} : i ∈ K st g ↔ ∃ G, st.fr g = some G ∧ ∃ e ∈ G.ents, ski e = some i := by
  unfold K; cases h : st.fr g with
  | none => simp
  | some G => simp [List.mem_filterMap]
theorem ski_eid {e i} (h : ski e = some i) : e.eid = some i.1 := by cases e <;> simp [ski] at h <;> subst h <;> rfl
theorem K_lt {st g i} (h : SInv st) (hi : i ∈ K st g) : i.1 < st.nx := by
  obtain ⟨G, a, e, b, c⟩ := K_mem.1 hi; exact h.eidN g G a e b _ (ski_eid c)

theorem sk_rrm (x es) : sk (rrm x es) = sk es := by
  induction es with
  | nil => rfl
  | cons e es ih =>
    unfold rrm at *; simp only [List.filter_cons]
    cases e <;> simp only [REnt.isNam, Bool.not_false, if_true, sk, List.filterMap_cons, ski] at ih ⊢ <;> (try split) <;> simp [ih, ski]
theorem sk_dis (x) (es : List REnt) : sk (es.map (REnt.dis x)) = sk es := by
  induction es with
  | nil => rfl
  | cons e es ih => cases e <;> simp only [List.map_cons, REnt.dis, sk, List.filterMap_cons, ski] at ih ⊢ <;> simp [ih]
theorem sk_park (cl) (es : List REnt) (h : ∀ s lk ids cn, .scp s lk ids cn ∉ es) : sk (es.filterMap (rparkE cl)) = sk es := by
  induction es with
  | nil => rfl
  | cons e es ih =>
    have ih := ih fun s lk ids cn he => h s lk ids cn (List.mem_cons_of_mem _ he)
    have key : (rparkE cl e).bind ski = ski e := by
      cases e
      case scp => exact absurd List.mem_cons_self (h _ _ _ _)
      case nam => simp only [rparkE, ski]; split <;> (try split) <;> rfl
      all_goals rfl
    have hc : ∀ (e : REnt) l, sk (e :: l) = (match ski e with | some b => b :: sk l | none => sk l) := by
      intro e l; simp only [sk, List.filterMap_cons]; cases ski e <;> rfl
    rw [hc, List.filterMap_cons]
    cases q : rparkE cl e with
    | none => rw [q] at key; rw [← key]; exact ih
    | some e' => rw [q] at key; simp only [Option.bind_some] at key; simp only [hc, key, ih]
theorem sk_rpents (n args) : sk (rpents n args) = [] := by
  simp only [sk, rpents, List.filterMap_map, List.filterMap_eq_nil_iff]; intro _ _; rfl
theorem sk_radd {es lk is s es'} (h : radd lk is es = some (s, es')) : sk es' = sk es := by
  obtain ⟨pre, l, ids, cn, post, rfl, rfl, _⟩ := radd_spec h
  simp [sk, List.filterMap_append, List.filterMap_cons, ski]
theorem sk_loc {pol cz c es c' es'} (h : LStep pol cz c es c' es') : sk es' = sk es := by
  cases h <;> simp [sk, List.filterMap_cons, ski]

def SameK (st st' : State) : Prop := (∀ g, K st' g = K st g) ∧ st'.reg = st.reg ∧ st'.ran = st.ran
theorem SameK.refl (st) : SameK st st := ⟨fun _ => rfl, rfl, rfl⟩
theorem SameK.trans {a b c} (h : SameK a b) (h' : SameK b c) : SameK a c :=
  ⟨fun g => (h'.1 g).trans (h.1 g), h'.2.1.trans h.2.1, h'.2.2.trans h.2.2⟩
theorem sameK_upd {st st' : State} {f F F'} (hF : st.fr f = some F) (h : st'.fr = upd st.fr f (some F')) (hs : sk F'.ents = sk F.ents) (a : st'.reg = st.reg) (b : st'.ran = st.ran) : SameK st st' := by
  refine ⟨fun g => ?_, a, b⟩
  rw [K_upd h]; split
  · rename_i e; subst e; rw [K_some hF, hs]
  · rfl
theorem sameK_give {st f F gv st₁ F₁ og} (hF : st.fr f = some F) (hg : RGive st f F gv st₁ F₁ og) : SameK st st₁ := by
  cases hg with
  | no => exact .refl _
  | yes he => exact sameK_upd hF rfl (sk_rrm _ _) rfl rfl
theorem sameK_lh {st : State} {f F F' args fs H og} (hF : st.fr f = some F) (hn : st.fr st.nx = none) (hne : st.nx ≠ f) (hs : sk F'.ents = sk F.ents) (hH : sk H.ents = []) :
    SameK st (hand (launch st f F.ents F' args fs H) st.nx H og) := by
  have a : SameK st (launch st f F.ents F' args fs H) := by
    refine ⟨fun g => ?_, rfl, rfl⟩
    by_cases e : g = st.nx
    · subst e; rw [K_none hn, K_some (G := H) (by simp [launch, upd_same]), hH]
    · by_cases e' : g = f
      · subst e'; rw [K_some hF, K_some (G := F') (by simp only [launch]; rw [upd_ne _ _ _ e, upd_same]), hs]
      · unfold K; simp only [launch]; rw [upd_ne _ _ _ e, upd_ne _ _ _ e']
  cases og with
  | none => exact a
  | some q => exact a.trans (sameK_upd (F := H) (by simp [launch, upd_same]) rfl (by simp [sk, List.filterMap_cons, ski]) rfl rfl)

/-- what a step does to the open defers and scopes -/
inductive KStep (st st' : State) : Prop
  | same (h : SameK st st')
  | push (f : Nat) (b : Bool) (hf : ∃ F, st.fr f = some F ∧ F.cur.act = true) (h : ∀ g, K st' g = if g = f then (st.nx, b) :: K st f else K st g)
      (hr : st'.reg = if b then (st.nx, f) :: st.reg else st.reg) (hn : st'.ran = st.ran) (hx : st'.nx = st.nx + 1)
  | pop (f i : Nat) (b : Bool) (hf : ∃ F, st.fr f = some F ∧ F.cur.act = true) (h : K st f = (i, b) :: K st' f) (ho : ∀ g, g ≠ f → K st' g = K st g)
      (hr : st'.reg = st.reg) (hn : st'.ran = if b then i :: st.ran else st.ran)
      (hb : b = false → ∃ F σ lk ids cn es, st.fr f = some F ∧ F.cur = .sg σ ∧ F.ents = .scp i lk ids cn :: es ∧ (σ ≠ .go → cn = true))

theorem Inv.kstep {P pol st st'} (h : Inv P st) (hs : Step P pol st st') : KStep st st' := by
  have fresh : ∀ {st₁ : State}, SInv st₁ → st₁.fr st₁.nx = none := fun {st₁} h => by
    cases e : st₁.fr st₁.nx with
    | none => rfl
    | some G => exact absurd (h.frN _ _ e) (Nat.lt_irrefl _)
  have hnx : ∀ {f F gv st₁ F₁ og}, RGive st f F gv st₁ F₁ og → st₁.nx = st.nx := by intro _ _ _ _ _ _ hg; cases hg <;> rfl
  have fr1 : ∀ {f F gv st₁ F₁ og}, st.fr f = some F → RGive st f F gv st₁ F₁ og → st₁.fr st₁.nx = none ∧ st₁.nx ≠ f := by
    intro f F gv st₁ F₁ og hF hg
    have := h.s.frN f F hF
    have q : st₁.nx ≠ f := by rw [hnx hg]; omega
    refine ⟨?_, q⟩
    cases hg with
    | no => exact fresh h.s
    | yes he => simp only [relF] at q ⊢; rw [upd_ne _ _ _ q]; exact fresh h.s
  cases hs with
  | loc hF hl => exact .same (sameK_upd hF rfl (sk_loc hl) rfl rfl)
  | own hF hr => exact .same (sameK_upd hF rfl (by simp [sk, List.filterMap_cons, ski]) rfl rfl)
  | ownB hF hr => exact .same (sameK_upd hF rfl (by simp [sk, List.filterMap_cons, ski]) rfl rfl)
  | mv hF hr hg => exact .same ((sameK_give hF hg).trans (sameK_upd (past_give hF hg).2 rfl (by simp [sk, List.filterMap_cons, ski]) rfl rfl))
  | bor hF hr hy hny => exact .same (sameK_upd hF rfl (by simp [sk, List.filterMap_cons, ski]) rfl rfl)
  | call hF hr hG hg hH => exact .same ((sameK_give hF hg).trans (sameK_lh (past_give hF hg).2 (fr1 hF hg).1 (fr1 hF hg).2 rfl (by subst hH; exact sk_rpents _ _)))
  | spawn hF hr hg hr' hH => exact .same ((sameK_give hF hg).trans (sameK_lh (past_give hF hg).2 (fr1 hF hg).1 (fr1 hF hg).2 (sk_radd hr') (by subst hH; exact sk_rpents _ _)))
  | detach hF hr hg hH => exact .same ((sameK_give hF hg).trans (sameK_lh (past_give hF hg).2 (fr1 hF hg).1 (fr1 hF hg).2 rfl (by subst hH; rfl)))
  | loan hF hr hcx hup hG hw hy hny =>
    rename_i f F y p cl m g G x lk' k lk iy ny
    have hT := h.t f F hF
    unfold FT at hT; rw [hr] at hT; simp only at hT
    have hns : ∀ s lk ids cn, .scp s lk ids cn ∉ F.ents := by
      generalize F.cx = cx0 at hT
      cases hT with
      | hyp a => exact a.elim
      | loan _ q => exact fun s lk ids cn he => q _ (List.mem_map_of_mem (f := er) he)
    refine .same ⟨fun j => ?_, rfl, rfl⟩
    by_cases e : j = g
    · subst e; rw [K_some hG, K_some (upd_same _ _ _)]; simp [sk, List.filterMap_cons, ski]
    · by_cases e' : j = f
      · subst e'; rw [K_some hF, K_some (by simp only; rw [upd_ne _ _ _ e, upd_same])]; exact sk_park _ _ hns
      · unfold K; simp only; rw [upd_ne _ _ _ e, upd_ne _ _ _ e']
  | dfr hF hr =>
    refine .push _ true ⟨_, hF, by rw [hr]; rfl⟩ (fun g => ?_) rfl rfl rfl
    rw [K_upd (st := st) rfl, K_some hF]; rfl
  | scope hF hr =>
    refine .push _ false ⟨_, hF, by rw [hr]; rfl⟩ (fun g => ?_) rfl rfl rfl
    rw [K_upd (st := st) rfl, K_some hF]; simp [sk, List.filterMap_cons, ski]
  | dfrR hF hr he =>
    refine .pop _ _ true ⟨_, hF, by rw [hr]; rfl⟩ ?_ (fun g hg => by rw [K_upd (st := st) rfl, if_neg hg]) rfl rfl (fun h => by cases h)
    rw [K_some hF, K_upd (st := st) rfl, he, if_pos rfl]; simp [sk, List.filterMap_cons, ski]
  | endB hF he hm => exact .same (sameK_upd hF rfl (by simp only [sk, List.filterMap_cons, ski]; exact sk_dis _ _) rfl rfl)
  | endN hF he hm hk hc => exact .same (sameK_upd hF rfl (sk_rrm _ _) rfl rfl)
  | endC hF he hm hH hp =>
    rename_i f F x r kd al lk id k H lk'
    refine .same ⟨fun j => ?_, rfl, rfl⟩
    rw [K_upd (st := relF st f F x id (.wait k r lk)) rfl]
    split
    · rename_i e; subst e; rw [K_some hH]
    · rw [K_upd (st := st) rfl]; split
      · rename_i e; subst e; rw [K_some hF]; exact sk_rrm _ _
      · rfl
  | endP hF hr he => exact .same (sameK_upd hF rfl (by rw [he]; simp [sk, List.filterMap_cons, ski]) rfl rfl)
  | cancel hF hr hσ he =>
    rename_i f F σ s lk ids es
    refine .same ⟨fun j => ?_, rfl, rfl⟩
    have e1 : ∀ j, K { st with fr := Cleanup.cancelKids st f s } j = K st j := by
      intro j; unfold K; simp only [Cleanup.cancelKids]
      cases st.fr j with
      | none => rfl
      | some J => simp only [Option.map_some]; split <;> rfl
    rw [K_upd (st := { st with fr := Cleanup.cancelKids st f s }) (f := f) (F' := { F with ents := .scp s lk ids true :: es }) rfl]; split
    · rename_i e; subst e; rw [K_some hF, he]; simp [sk, List.filterMap_cons, ski]
    · exact e1 j
  | scpEnd hF hr he hno hσ hτ =>
    rename_i f F σ τ s lk ids cn es
    refine .pop f s false ⟨_, hF, by rw [hr]; rfl⟩ ?_ (fun g hg => by rw [K_upd (st := st) rfl, if_neg hg]) rfl rfl (fun _ => ⟨F, σ, lk, ids, cn, es, hF, hr, he, hσ⟩)
    rw [K_some hF, K_upd (st := st) rfl, he, if_pos rfl]; simp [sk, List.filterMap_cons, ski]
  | ret hF hr he hup hG hw hc =>
    rename_i f F σ g G r lk c
    refine .same ⟨fun j => ?_, rfl, rfl⟩
    by_cases e : j = g
    · subst e; rw [K_some hG, K_some (upd_same _ _ _)]
    · by_cases e' : j = f
      · subst e'; rw [K_some hF, he, K_none (by simp only; rw [upd_ne _ _ _ e, upd_same])]; rfl
      · unfold K; simp only; rw [upd_ne _ _ _ e, upd_ne _ _ _ e']
  | fin hF hr he hup =>
    rename_i f F σ
    refine .same ⟨fun j => ?_, rfl, rfl⟩
    by_cases e' : j = f
    · subst e'; rw [K_some hF, he, K_none (by simp only; rw [upd_same])]; rfl
    · unfold K; simp only; rw [upd_ne _ _ _ e']

structure KInv (st : State) : Prop where
  uni  : ∀ i b b' g g', (i, b) ∈ K st g → (i, b') ∈ K st g' → g = g' ∧ b = b'
  pend : ∀ i g, (i, true) ∈ K st g → (i, g) ∈ st.reg ∧ i ∉ st.ran
  regd : ∀ i g, (i, g) ∈ st.reg → i ∈ st.ran ∨ (i, true) ∈ K st g
  regl : ∀ i g, (i, g) ∈ st.reg → i < st.nx
  regf : ∀ i g g', (i, g) ∈ st.reg → (i, g') ∈ st.reg → g = g'
  rnd  : st.ran.Nodup
  rr   : ∀ i ∈ st.ran, ∃ g, (i, g) ∈ st.reg

theorem K_ord {st g} (h : SInv st) : (K st g).Pairwise fun a b => b.1 < a.1 := by
  unfold K; split
  · rename_i G hG
    rw [sk, List.pairwise_filterMap]
    exact (h.ord g G hG).imp fun {a b} w x (hx : ski a = some x) y (hy : ski b = some y) => w _ (ski_eid hx) _ (ski_eid hy)
  · exact .nil

theorem KInv.step {st st'} (h : KInv st) (hs : SInv st) (hnx : st.nx ≤ st'.nx) (k : KStep st st') : KInv st' := by
  cases k with
  | same w =>
    obtain ⟨a, b, c⟩ := w
    constructor
    · simp only [a]; exact h.uni
    · simp only [a, b, c]; exact h.pend
    · simp only [a, b, c]; exact h.regd
    · rw [b]; exact fun i g hi => Nat.lt_of_lt_of_le (h.regl i g hi) hnx
    · rw [b]; exact h.regf
    · rw [c]; exact h.rnd
    · rw [b, c]; exact h.rr
  | push f b _ w hr hn hx =>
    have km : ∀ i b' g, (i, b') ∈ K st' g → (i = st.nx ∧ b' = b ∧ g = f) ∨ ((i, b') ∈ K st g ∧ i < st.nx) := by
      intro i b' g hi; rw [w] at hi
      split at hi
      · rename_i e; subst e
        rcases List.mem_cons.1 hi with e | hi
        · cases e; exact .inl ⟨rfl, rfl, rfl⟩
        · exact .inr ⟨hi, K_lt hs hi⟩
      · exact .inr ⟨hi, K_lt hs hi⟩
    have ko : ∀ i g, i ∈ K st g → i ∈ K st' g := by
      intro i g hi; rw [w]; split
      · rename_i e; subst e; exact List.mem_cons_of_mem _ hi
      · exact hi
    have rm : ∀ i g, (i, g) ∈ st'.reg → (i = st.nx ∧ g = f ∧ b = true) ∨ ((i, g) ∈ st.reg ∧ i < st.nx) := by
      intro i g hi; rw [hr] at hi
      split at hi
      · rcases List.mem_cons.1 hi with e | hi
        · cases e; exact .inl ⟨rfl, rfl, by assumption⟩
        · exact .inr ⟨hi, h.regl i g hi⟩
      · exact .inr ⟨hi, h.regl i g hi⟩
    constructor
    · intro i b₁ b₂ g g' h1 h2
      rcases km _ _ _ h1 with ⟨a, rfl, rfl⟩ | ⟨a, a'⟩ <;> rcases km _ _ _ h2 with ⟨c, rfl, rfl⟩ | ⟨c, c'⟩
      · exact ⟨rfl, rfl⟩
      · omega
      · omega
      · exact h.uni _ _ _ _ _ a c
    · intro i g hi
      rcases km _ _ _ hi with ⟨rfl, rfl, rfl⟩ | ⟨a, a'⟩
      · refine ⟨by rw [hr]; simp, ?_⟩
        rw [hn]; intro hq; obtain ⟨g', q⟩ := h.rr _ hq; exact Nat.lt_irrefl _ (h.regl _ _ q)
      · obtain ⟨q1, q2⟩ := h.pend i g a
        refine ⟨?_, by rw [hn]; exact q2⟩
        rw [hr]; split
        · exact List.mem_cons_of_mem _ q1
        · exact q1
    · intro i g hi
      rcases rm _ _ hi with ⟨rfl, rfl, rfl⟩ | ⟨a, _⟩
      · right; rw [w, if_pos rfl]; exact List.mem_cons_self
      · rw [hn]; exact (h.regd i g a).imp id (ko _ _)
    · intro i g hi; rcases rm _ _ hi with ⟨rfl, _⟩ | ⟨_, a⟩ <;> omega
    · intro i g g' h1 h2
      rcases rm _ _ h1 with ⟨a, rfl, _⟩ | ⟨a, a'⟩ <;> rcases rm _ _ h2 with ⟨c, rfl, _⟩ | ⟨c, c'⟩
      · rfl
      · omega
      · omega
      · exact h.regf _ _ _ a c
    · rw [hn]; exact h.rnd
    · rw [hn, hr]; intro i hi; obtain ⟨g, q⟩ := h.rr i hi
      refine ⟨g, ?_⟩; split
      · exact List.mem_cons_of_mem _ q
      · exact q
  | pop f i b _ w ho hr hn _ =>
    have ko : ∀ j g, j ∈ K st' g → j ∈ K st g ∧ (j.1 = i → False) := by
      intro j g hj
      by_cases e : g = f
      · subst e
        have hord := K_ord (g := g) hs
        rw [w] at hord ⊢
        refine ⟨List.mem_cons_of_mem _ hj, fun e => ?_⟩
        have := (List.pairwise_cons.1 hord).1 j hj; simp only at this; omega
      · rw [ho g e] at hj
        refine ⟨hj, fun q => ?_⟩
        obtain ⟨j1, j2⟩ := j; simp only at q; subst q
        exact e (h.uni _ _ _ _ _ hj (by rw [w]; exact List.mem_cons_self)).1
    have kk : ∀ j g, j ∈ K st g → j.1 = i ∨ j ∈ K st' g := by
      intro j g hj
      by_cases e : g = f
      · subst e; rw [w] at hj; rcases List.mem_cons.1 hj with e | hj
        · subst e; exact .inl rfl
        · exact .inr hj
      · rw [← ho g e] at hj; exact .inr hj
    constructor
    · intro j b₁ b₂ g g' h1 h2; exact h.uni _ _ _ _ _ (ko _ _ h1).1 (ko _ _ h2).1
    · intro j g hj
      obtain ⟨a, c⟩ := ko _ _ hj
      obtain ⟨q1, q2⟩ := h.pend j g a
      refine ⟨by rw [hr]; exact q1, ?_⟩
      rw [hn]; split
      · simp only [List.mem_cons, not_or]; exact ⟨fun e => c e, q2⟩
      · exact q2
    · intro j g hj; rw [hr] at hj
      rcases h.regd j g hj with q | q
      · left; rw [hn]; split
        · exact List.mem_cons_of_mem _ q
        · exact q
      · rcases kk _ _ q with e | q'
        · simp only at e; subst e
          have := (h.uni _ _ _ _ _ q (by rw [w]; exact List.mem_cons_self : (j, b) ∈ K st f)).2
          subst this; left; rw [hn]; simp
        · exact .inr q'
    · rw [hr]; exact fun i g hi => Nat.lt_of_lt_of_le (h.regl i g hi) hnx
    · rw [hr]; exact h.regf
    · rw [hn]; split
      · rename_i e; subst e
        exact List.nodup_cons.2 ⟨(h.pend i f (by rw [w]; exact List.mem_cons_self)).2, h.rnd⟩
      · exact h.rnd
    · rw [hr, hn]; intro j hj; split at hj
      · rename_i e; subst e
        rcases List.mem_cons.1 hj with rfl | hj
        · exact ⟨f, (h.pend j f (by rw [w]; exact List.mem_cons_self)).1⟩
        · exact h.rr j hj
      · exact h.rr j hj

theorem Steps.kinv {P pol st st'} (hs : Steps P pol st st') (wf : ∀ f G, P.sg f = some G → WfFn P f G) (h : Inv P st) (hk : KInv st) : KInv st' := by
  induction hs with
  | refl => exact hk
  | head a _ ih => exact ih (h.step wf a) (hk.step h.s (h.past a).nx (h.kstep a))
theorem Reach.kinv {P pol main st} (wf : WfProg P main) (hs : Reach P pol main st) : KInv st := by
  refine Steps.kinv hs wf.fns (.init wf.main) ?_
  have k0 : ∀ g i, i ∉ K (init main) g := by
    intro g i hi; obtain ⟨G, a, e, b, _⟩ := K_mem.1 hi
    simp only [init, upd] at a; split at a
    · cases a; cases b
    · cases a
  exact ⟨fun _ _ _ g _ h => absurd h (k0 g _), fun _ g h => absurd h (k0 g _), fun _ _ h => (by cases h), fun _ _ h => (by cases h), fun _ _ _ h => (by cases h), .nil, fun _ h => (by cases h)⟩

/-- **Claim 1.** No `defer` starts twice, and once the call (or task) that reached it is gone, it has run.
    There is no assumption on how the call or its caller ended: normally, by `loan`, by a throw anywhere, by cancellation. -/
theorem defers_run_exactly_once {P pol main st} (wf : WfProg P main) (hs : Reach P pol main st) :
    st.ran.Nodup ∧ ∀ d f, (d, f) ∈ st.reg → st.fr f = none → d ∈ st.ran := by
  have h := hs.kinv wf
  refine ⟨h.rnd, fun d f hd hf => ?_⟩
  rcases h.regd d f hd with a | a
  · exact a
  · rw [K_none hf] at a; cases a

/-- **Claim 1, the order.** When the frame `f` starts its `defer` `d`, every `defer` it reached after `d` has been started,
    and no call made after `d` still has cleanup waiting. -/
theorem defers_run_newest_first {P pol main st f F σ d b es} (wf : WfProg P main) (hs : Reach P pol main st)
    (hF : st.fr f = some F) (hr : F.cur = .sg σ) (he : F.ents = .dfr d b :: es) :
    (∀ d', (d', f) ∈ st.reg → d < d' → d' ∈ st.ran) ∧ ∀ j J, st.fr j = some J → J.up = .call f → j < d := by
  have h := hs.inv wf
  have hk := hs.kinv wf
  constructor
  · intro d' hd hlt
    rcases hk.regd d' f hd with a | a
    · exact a
    · have ho := K_ord (g := f) h.s
      rw [K_some hF, he] at a ho
      simp only [sk, List.filterMap_cons, ski] at a ho
      rcases List.mem_cons.1 a with e | a
      · cases e; omega
      · have := (List.pairwise_cons.1 ho).1 _ a; simp only at this; omega
  · intro j J hJ hu
    obtain ⟨_, _, x, al, lk, dt, id, hm⟩ := h.s.kids hF (by rw [hr]; rfl) hJ hu
    have ho := h.s.ord f F hF
    rw [he] at ho hm
    rcases List.mem_cons.1 hm with e | hm
    · cases e
    · exact (List.pairwise_cons.1 ho).1 _ hm d rfl j rfl

/-! ## 12. A class's drop body runs exactly once per value -/

/-- the owner (or view) `i` in the frame `f` holds the value `v`, whose drop body hasn't started -/
def Arm (st : State) (v f i : Nat) : Prop := ∃ F, st.fr f = some F ∧ ∃ x kd al lk c pk, .nam x kd al lk (some (v, c)) i pk ∈ F.ents

/-- `fl`: a value on its way from one owner to the next, within one step -/
structure VInv (st : State) (fl : Option Nat) : Prop where
  uni  : ∀ v f i f' i', Arm st v f i → Arm st v f' i' → f = f' ∧ i = i'
  arm  : ∀ v f i, Arm st v f i → v ∈ st.made ∧ v ∉ st.dead ∧ fl ≠ some v
  fly  : ∀ v, fl = some v → v ∈ st.made ∧ v ∉ st.dead
  all  : ∀ v ∈ st.made, v ∈ st.dead ∨ fl = some v ∨ ∃ f i, Arm st v f i
  once : st.dead.Nodup
  dm   : ∀ v ∈ st.dead, v ∈ st.made
  lt   : ∀ v ∈ st.made, v < st.nx

theorem VInv.mono {st st' fl} (h : VInv st fl) (hA : ∀ v f i, Arm st' v f i ↔ Arm st v f i) (hm : st'.made = st.made) (hd : st'.dead = st.dead) (hn : st.nx ≤ st'.nx) : VInv st' fl := by
  constructor
  · simp only [hA]; exact h.uni
  · simp only [hA, hm, hd]; exact h.arm
  · rw [hm, hd]; exact h.fly
  · simp only [hA, hm, hd]; exact h.all
  · rw [hd]; exact h.once
  · rw [hm, hd]; exact h.dm
  · rw [hm]; exact fun v hv => Nat.lt_of_lt_of_le (h.lt v hv) hn

/-- the armed entries of a table -/
def Ar (es : List REnt) (v i : Nat) : Prop := ∃ x kd al lk c pk, .nam x kd al lk (some (v, c)) i pk ∈ es
theorem arm_iff {st v f i} : Arm st v f i ↔ ∃ F, st.fr f = some F ∧ Ar F.ents v i := Iff.rfl
theorem arm_upd {st st' : State} {f F F'} (hF : st.fr f = some F) (h : st'.fr = upd st.fr f (some F')) (hs : ∀ v i, Ar F'.ents v i ↔ Ar F.ents v i) : ∀ v g i, Arm st' v g i ↔ Arm st v g i := by
  intro v g i
  simp only [arm_iff, h]
  by_cases e : g = f
  · subst e; simp [upd_same, hF, hs]
  · rw [upd_ne _ _ _ e]
theorem ar_cons {e es v i} (h : ∀ x kd al lk c pk, e ≠ .nam x kd al lk (some (v, c)) i pk) : Ar (e :: es) v i ↔ Ar es v i := by
  simp only [Ar, List.mem_cons]
  constructor
  · rintro ⟨x, kd, al, lk, c, pk, a | a⟩
    · exact absurd a.symm (h _ _ _ _ _ _)
    · exact ⟨x, kd, al, lk, c, pk, a⟩
  · rintro ⟨x, kd, al, lk, c, pk, a⟩; exact ⟨x, kd, al, lk, c, pk, .inr a⟩
theorem ar_none {x kd al lk id pk es v i} : Ar (.nam x kd al lk none id pk :: es) v i ↔ Ar es v i := ar_cons (by simp)
theorem ar_mk {e es v i} (h : ∀ x kd al lk dt j pk, e ≠ .nam x kd al lk dt j pk) : Ar (e :: es) v i ↔ Ar es v i := ar_cons (fun _ _ _ _ _ _ => h _ _ _ _ _ _ _)
theorem ar_rrm {es x kd al lk dt id pk v i} (hn : es.Pairwise NmDist) (he : .nam x kd al lk dt id pk ∈ es)
    (hid : ∀ x' kd al lk dt pk, .nam x' kd al lk dt id pk ∈ es → x' = x) :
    Ar (rrm x es) v i ↔ Ar es v i ∧ ¬ (∃ c, dt = some (v, c) ∧ i = id) := by
  simp only [Ar, mem_rrm]
  constructor
  · rintro ⟨x', kd', al', lk', c, pk', a, b⟩
    refine ⟨⟨x', kd', al', lk', c, pk', a⟩, ?_⟩
    rintro ⟨_, _, rfl⟩
    rw [hid _ _ _ _ _ _ a] at b; simp [REnt.isNam] at b
  · rintro ⟨⟨x', kd', al', lk', c, pk', a⟩, b⟩
    refine ⟨x', kd', al', lk', c, pk', a, ?_⟩
    cases q : (REnt.nam x' kd' al' lk' (some (v, c)) i pk').isNam x with
    | false => rfl
    | true =>
      have := mem_dis hn he a x (by simp [REnt.isNam]) q
      cases this; exact absurd ⟨c, rfl, rfl⟩ b
theorem ar_dis {es x kd al lk dt id pk v i} (hn : es.Pairwise NmDist) (he : .nam x kd al lk dt id pk ∈ es)
    (hid : ∀ x' kd al lk dt pk, .nam x' kd al lk dt id pk ∈ es → x' = x) :
    Ar (es.map (REnt.dis x)) v i ↔ Ar es v i ∧ ¬ (∃ c, dt = some (v, c) ∧ i = id) := by
  simp only [Ar, List.mem_map]
  constructor
  · rintro ⟨x', kd', al', lk', c, pk', e, a, b⟩
    cases e <;> simp only [REnt.dis, reduceCtorEq, REnt.nam.injEq] at b
    obtain ⟨rfl, rfl, rfl, rfl, b, rfl, rfl⟩ := b
    split at b
    · cases b
    · rename_i hne; subst b
      refine ⟨⟨_, _, _, _, _, _, a⟩, ?_⟩
      rintro ⟨_, _, rfl⟩
      exact hne (hid _ _ _ _ _ _ a).symm
  · rintro ⟨⟨x', kd', al', lk', c, pk', a⟩, b⟩
    refine ⟨x', kd', al', lk', c, pk', _, a, ?_⟩
    have : x ≠ x' := by
      rintro rfl
      have := mem_dis hn he a x (by simp [REnt.isNam]) (by simp [REnt.isNam])
      cases this; exact absurd ⟨c, rfl, rfl⟩ b
    simp [REnt.dis, this]

theorem SInv.idNam {st} (h : SInv st) {f F x kd al lk dt id pk} (hF : st.fr f = some F) (he : .nam x kd al lk dt id pk ∈ F.ents) :
    ∀ x' kd al lk dt pk, .nam x' kd al lk dt id pk ∈ F.ents → x' = x := by
  intro x' _ _ _ _ _ he'
  obtain ⟨n, a, _, c, _⟩ := h.nmd f F hF _ _ _ _ _ _ _ he
  obtain ⟨n', a', _, c', _⟩ := h.nmd f F hF _ _ _ _ _ _ _ he'
  rw [a] at a'; cases a'; exact c'.symm.trans c

theorem VInv.upd {st st' fl f F F'} (h : VInv st fl) (hF : st.fr f = some F) (hf : st'.fr = Cleanup.upd st.fr f (some F')) (hs : ∀ v i, Ar F'.ents v i ↔ Ar F.ents v i)
    (hm : st'.made = st.made) (hd : st'.dead = st.dead) (hn : st.nx ≤ st'.nx) : VInv st' fl := h.mono (arm_upd hF hf hs) hm hd hn

/-- a value is taken from its owner -/
theorem VInv.take {st st' f F F' v i} (h : VInv st none) (hF : st.fr f = some F) (hf : st'.fr = Cleanup.upd st.fr f (some F')) (hv : Ar F.ents v i)
    (hs : ∀ w j, Ar F'.ents w j ↔ Ar F.ents w j ∧ ¬ (w = v ∧ j = i))
    (hm : st'.made = st.made) (hn : st.nx ≤ st'.nx) :
    (st'.dead = st.dead → VInv st' (some v)) ∧ (st'.dead = v :: st.dead → VInv st' none) := by
  have hav : Arm st v f i := ⟨F, hF, hv⟩
  have hA : ∀ w g j, Arm st' w g j ↔ Arm st w g j ∧ w ≠ v := by
    intro w g j
    by_cases e : g = f
    · subst e
      simp only [arm_iff, hf, upd_same, Option.some.injEq, exists_eq_left', hs, hF]
      constructor
      · rintro ⟨a, b⟩; refine ⟨a, fun e => b ⟨e, ?_⟩⟩; subst e; exact (h.uni _ _ _ _ _ ⟨F, hF, a⟩ hav).2
      · rintro ⟨a, b⟩; exact ⟨a, fun q => b q.1⟩
    · have e1 : Arm st' w g j ↔ Arm st w g j := by simp only [arm_iff, hf]; rw [upd_ne _ _ _ e]
      rw [e1]; refine ⟨fun a => ⟨a, fun q => ?_⟩, fun a => a.1⟩
      subst q; exact e (h.uni _ _ _ _ _ a hav).1
  have hvm := h.arm v f i hav
  constructor
  · intro hd
    constructor
    · intro w g j g' j' a b; exact h.uni _ _ _ _ _ ((hA _ _ _).1 a).1 ((hA _ _ _).1 b).1
    · intro w g j a; obtain ⟨a, b⟩ := (hA _ _ _).1 a
      rw [hm, hd]; exact ⟨(h.arm _ _ _ a).1, (h.arm _ _ _ a).2.1, fun q => by cases q; exact b rfl⟩
    · intro w q; cases q; rw [hm, hd]; exact ⟨hvm.1, hvm.2.1⟩
    · rw [hm, hd]; intro w hw
      by_cases e : w = v
      · subst e; exact .inr (.inl rfl)
      · rcases h.all w hw with a | a | ⟨g, j, a⟩
        · exact .inl a
        · cases a
        · exact .inr (.inr ⟨g, j, (hA _ _ _).2 ⟨a, e⟩⟩)
    · rw [hd]; exact h.once
    · rw [hd, hm]; exact h.dm
    · rw [hm]; exact fun w hw => Nat.lt_of_lt_of_le (h.lt w hw) hn
  · intro hd
    constructor
    · intro w g j g' j' a b; exact h.uni _ _ _ _ _ ((hA _ _ _).1 a).1 ((hA _ _ _).1 b).1
    · intro w g j a; obtain ⟨a, b⟩ := (hA _ _ _).1 a
      rw [hm, hd]; exact ⟨(h.arm _ _ _ a).1, by simp only [List.mem_cons, not_or]; exact ⟨b, (h.arm _ _ _ a).2.1⟩, by simp⟩
    · intro w q; cases q
    · rw [hm, hd]; intro w hw
      by_cases e : w = v
      · subst e; exact .inl List.mem_cons_self
      · rcases h.all w hw with a | a | ⟨g, j, a⟩
        · exact .inl (List.mem_cons_of_mem _ a)
        · cases a
        · exact .inr (.inr ⟨g, j, (hA _ _ _).2 ⟨a, e⟩⟩)
    · rw [hd]; exact List.nodup_cons.2 ⟨hvm.2.1, h.once⟩
    · rw [hd, hm]; intro w hw
      rcases List.mem_cons.1 hw with rfl | hw
      · exact hvm.1
      · exact h.dm w hw
    · rw [hm]; exact fun w hw => Nat.lt_of_lt_of_le (h.lt w hw) hn

theorem VInv.take1 {st st' f F F' v i} (h : VInv st none) (hd : st'.dead = st.dead) (hF : st.fr f = some F) (hf : st'.fr = Cleanup.upd st.fr f (some F')) (hv : Ar F.ents v i)
    (hs : ∀ w j, Ar F'.ents w j ↔ Ar F.ents w j ∧ ¬ (w = v ∧ j = i))
    (hm : st'.made = st.made) (hn : st.nx ≤ st'.nx) : VInv st' (some v) := (h.take hF hf hv hs hm hn).1 hd
theorem VInv.take2 {st st' f F F' v i} (h : VInv st none) (hd : st'.dead = v :: st.dead) (hF : st.fr f = some F) (hf : st'.fr = Cleanup.upd st.fr f (some F')) (hv : Ar F.ents v i)
    (hs : ∀ w j, Ar F'.ents w j ↔ Ar F.ents w j ∧ ¬ (w = v ∧ j = i))
    (hm : st'.made = st.made) (hn : st.nx ≤ st'.nx) : VInv st' none := (h.take hF hf hv hs hm hn).2 hd

/-- a value reaches its new owner (or is made there) -/
theorem VInv.put {st st' f F F' v c x kd al lk i pk} {fl : Option Nat} (h : VInv st fl) (hF : st.fr f = some F) (hf : st'.fr = Cleanup.upd st.fr f (some F'))
    (he : F'.ents = .nam x kd al lk (some (v, c)) i pk :: F.ents) (hd : st'.dead = st.dead) (hn : st.nx < st'.nx)
    (hc : (fl = some v ∧ st'.made = st.made) ∨ (fl = none ∧ v = st.nx ∧ st'.made = v :: st.made)) : VInv st' none := by
  have hA : ∀ w g j, Arm st' w g j ↔ Arm st w g j ∨ (w = v ∧ g = f ∧ j = i) := by
    intro w g j
    by_cases e : g = f
    · subst e
      simp only [arm_iff, hf, upd_same, Option.some.injEq, exists_eq_left', hF, he, Ar, List.mem_cons, true_and]
      constructor
      · rintro ⟨x, kd, al, lk, c, pk, a | a⟩
        · cases a; exact .inr ⟨rfl, rfl⟩
        · exact .inl ⟨x, kd, al, lk, c, pk, a⟩
      · rintro (⟨x, kd, al, lk, c, pk, a⟩ | ⟨rfl, rfl⟩)
        · exact ⟨x, kd, al, lk, c, pk, .inr a⟩
        · exact ⟨_, _, _, _, _, _, .inl rfl⟩
    · have e1 : Arm st' w g j ↔ Arm st w g j := by simp only [arm_iff, hf]; rw [upd_ne _ _ _ e]
      rw [e1]; simp [e]
  have hna : ∀ g j, ¬ Arm st v g j := by
    intro g j a
    rcases hc with ⟨q, _⟩ | ⟨_, q, _⟩
    · exact (h.arm _ _ _ a).2.2 q
    · have := h.lt v (h.arm _ _ _ a).1; omega
  have hvd : v ∈ st'.made ∧ v ∉ st.dead := by
    rcases hc with ⟨q, r⟩ | ⟨_, q, r⟩
    · rw [r]; exact h.fly v q
    · rw [r]; exact ⟨List.mem_cons_self, fun q' => by have := h.lt v (h.dm v q'); omega⟩
  have hmm : ∀ w, w ∈ st.made → w ∈ st'.made := by
    intro w hw; rcases hc with ⟨_, r⟩ | ⟨_, _, r⟩ <;> rw [r]
    · exact hw
    · exact List.mem_cons_of_mem _ hw
  have hmm' : ∀ w, w ∈ st'.made → w = v ∨ w ∈ st.made := by
    intro w hw; rcases hc with ⟨_, r⟩ | ⟨_, _, r⟩ <;> rw [r] at hw
    · exact .inr hw
    · exact List.mem_cons.1 hw
  constructor
  · intro w g j g' j' a b
    rcases (hA _ _ _).1 a with a | ⟨rfl, rfl, rfl⟩ <;> rcases (hA _ _ _).1 b with b | ⟨e, rfl, rfl⟩
    · exact h.uni _ _ _ _ _ a b
    · subst e; exact absurd a (hna _ _)
    · exact absurd b (hna _ _)
    · exact ⟨rfl, rfl⟩
  · intro w g j a; rw [hd]
    rcases (hA _ _ _).1 a with a | ⟨rfl, _⟩
    · exact ⟨hmm w (h.arm _ _ _ a).1, (h.arm _ _ _ a).2.1, by simp⟩
    · exact ⟨hvd.1, hvd.2, by simp⟩
  · intro w q; cases q
  · intro w hw; rw [hd]
    rcases hmm' w hw with rfl | hw
    · exact .inr (.inr ⟨f, i, (hA _ _ _).2 (.inr ⟨rfl, rfl, rfl⟩)⟩)
    · rcases h.all w hw with a | a | ⟨g, j, a⟩
      · exact .inl a
      · rcases hc with ⟨q, _⟩ | ⟨q, _⟩
        · rw [q] at a; cases a; exact .inr (.inr ⟨f, i, (hA _ _ _).2 (.inr ⟨rfl, rfl, rfl⟩)⟩)
        · rw [q] at a; cases a
      · exact .inr (.inr ⟨g, j, (hA _ _ _).2 (.inl a)⟩)
  · rw [hd]; exact h.once
  · rw [hd]; exact fun w hw => hmm w (h.dm w hw)
  · intro w hw
    rcases hmm' w hw with rfl | hw
    · rcases hc with ⟨q, _⟩ | ⟨_, q, _⟩
      · exact Nat.lt_trans (h.lt _ (h.fly _ q).1) hn
      · omega
    · exact Nat.lt_trans (h.lt w hw) hn

def flOf (og : Option (Var × Option (Nat × Nat))) : Option Nat := og.bind fun q => q.2.map (·.1)

theorem VInv.give {st f F gv st₁ F₁ og} (h : VInv st none) (hs : SInv st) (hF : st.fr f = some F) (hg : RGive st f F gv st₁ F₁ og) : VInv st₁ (flOf og) := by
  cases hg with
  | no => exact h
  | yes he =>
    rename_i a y al lk dt id pk
    have hr := fun v i => ar_rrm (v := v) (i := i) (hs.nms f F hF) he (hs.idNam hF he)
    cases dt with
    | none => exact h.upd hF rfl (fun v i => by simp only [hr]; simp) rfl rfl (Nat.le_refl _)
    | some q =>
      obtain ⟨v, c⟩ := q
      refine h.take1 (i := id) rfl hF rfl ⟨_, _, _, _, _, _, he⟩ (fun w j => ?_) rfl (Nat.le_refl _)
      simp only [hr, Option.some.injEq, Prod.mk.injEq]
      refine and_congr_right fun _ => not_congr ⟨fun ⟨_, ⟨a, _⟩, b⟩ => ⟨a.symm, b⟩, fun ⟨a, b⟩ => ⟨c, ⟨a.symm, rfl⟩, b⟩⟩

theorem VInv.own {st f F x dt c} (h : VInv st (dt.map (·.1))) (hF : st.fr f = some F) : VInv (ownF st f F x dt c) none := by
  cases dt with
  | none => exact h.upd hF rfl (fun v i => ar_none) rfl rfl (Nat.le_succ _)
  | some q => exact h.put hF rfl rfl rfl (Nat.lt_succ_self _) (.inl ⟨rfl, rfl⟩)

theorem VInv.lh {st : State} {f F F' args fs H og} (h : VInv st (flOf og)) (hs : SInv st) (hF : st.fr f = some F) (ha : ∀ v i, Ar F'.ents v i ↔ Ar F.ents v i)
    (hH : ∀ v i, ¬ Ar H.ents v i) : VInv (hand (launch st f F.ents F' args fs H) st.nx H og) none := by
  have hne : st.nx ≠ f := by have := hs.frN f F hF; omega
  have hA : ∀ v g i, Arm (launch st f F.ents F' args fs H) v g i ↔ Arm st v g i := by
    intro v g i
    by_cases e : g = st.nx
    · subst e
      constructor
      · rintro ⟨G, a, b⟩; simp only [launch, upd_same, Option.some.injEq] at a; subst a; exact absurd b (hH _ _)
      · rintro ⟨G, a, _⟩; exact absurd (hs.frN _ _ a) (Nat.lt_irrefl _)
    · by_cases e' : g = f
      · subst e'; simp only [arm_iff, launch]; rw [upd_ne _ _ _ e, upd_same, hF]; simp [ha]
      · simp only [arm_iff, launch]; rw [upd_ne _ _ _ e, upd_ne _ _ _ e']
  have h1 : VInv (launch st f F.ents F' args fs H) (flOf og) := h.mono hA rfl rfl (by simp only [launch]; omega)
  cases og with
  | none => exact h1
  | some q => exact h1.own (by simp [launch, upd_same])

theorem ar_sub {es es' : List REnt} (h : ∀ x kd al lk dt id pk, .nam x kd al lk dt id pk ∈ es' ↔ .nam x kd al lk dt id pk ∈ es) (v i) : Ar es' v i ↔ Ar es v i := by
  simp only [Ar, h]

/-- the state between giving and receiving is well-shaped -/
theorem give_s {P st f F s gv st₁ F₁ og} (h : Inv P st) (hF : st.fr f = some F) (hr : F.cur = .run s) (hg : RGive st f F gv st₁ F₁ og)
    (hs : (∃ x φ args k, s = .call x φ args gv k) ∨ (∃ args b k, s = .spawn args gv b k) ∨ ∃ b k, s = .detach gv b k) : SInv st₁ := by
  have hj : ∃ S' ow, SGive (ers F.ents) gv S' ow := by
    have hT := h.t f F hF
    unfold FT at hT; rw [hr] at hT; simp only at hT
    generalize F.cx = cx0 at hT
    rcases hs with ⟨x, φ, args, k, rfl⟩ | ⟨args, b, k, rfl⟩ | ⟨b, k, rfl⟩
    · cases hT with | hyp a => exact a.elim | call _ q => exact ⟨_, _, q⟩
    · cases hT with | hyp a => exact a.elim | spawn q => exact ⟨_, _, q⟩
    · cases hT with | hyp a => exact a.elim | detach q => exact ⟨_, _, q⟩
  obtain ⟨S', ow, hj⟩ := hj; exact ((h.open f).give hF hr hg hj).1.s

theorem VInv.step {P pol st st'} (h : VInv st none) (hi : Inv P st) (hs : Step P pol st st') : VInv st' none := by
  have hs0 := hi.s
  have gs : ∀ {f F gv st₁ F₁ og}, st.fr f = some F → RGive st f F gv st₁ F₁ og → st₁.fr f = some F₁ := fun hF hg => (past_give hF hg).2
  have hrp : ∀ n args v i, ¬ Ar (rpents n args) v i := by
    rintro n args v i ⟨x, kd, al, lk, c, pk, a⟩; simp only [rpents, List.mem_map] at a; obtain ⟨_, _, e⟩ := a; cases e
  have rem : ∀ {f F x kd al lk id pk}, st.fr f = some F → .nam x kd al lk none id pk ∈ F.ents → ∀ v i, Ar (rrm x F.ents) v i ↔ Ar F.ents v i := by
    intro f F x kd al lk id pk hF he v i
    rw [ar_rrm (hs0.nms f F hF) he (hs0.idNam hF he)]; simp
  cases hs with
  | loc hF hl => exact h.upd hF rfl (ar_sub fun _ _ _ _ _ _ _ => (hl.shape).1.mem rfl) rfl rfl (Nat.le_refl _)
  | own hF hr => exact h.own (dt := none) hF
  | ownB hF hr => exact h.put hF rfl rfl rfl (Nat.lt_succ_self _) (.inr ⟨rfl, rfl, rfl⟩)
  | mv hF hr hg => exact (h.give hs0 hF hg).own (gs hF hg)
  | bor hF hr hy hny =>
    rename_i f F x m y p dt k iy ny
    cases dt with
    | none => exact h.upd hF rfl (fun v i => ar_none) rfl rfl (Nat.le_succ _)
    | some c => exact h.put hF rfl rfl rfl (Nat.lt_succ_self _) (.inr ⟨rfl, rfl, rfl⟩)
  | call hF hr hG hg hH =>
    exact (h.give hs0 hF hg).lh (give_s hi hF hr hg (.inl ⟨_, _, _, _, rfl⟩)) (gs hF hg) (fun _ _ => Iff.rfl) (by subst hH; exact hrp _ _)
  | spawn hF hr hg hr' hH =>
    exact (h.give hs0 hF hg).lh (give_s hi hF hr hg (.inr (.inl ⟨_, _, _, rfl⟩))) (gs hF hg) (ar_sub (radd_ok hr' (fun _ _ => trivial)).2.2.2.2.2) (by subst hH; exact hrp _ _)
  | detach hF hr hg hH =>
    exact (h.give hs0 hF hg).lh (give_s hi hF hr hg (.inr (.inr ⟨_, _, rfl⟩))) (gs hF hg) (fun _ _ => Iff.rfl) (by subst hH; rintro v i ⟨_, _, _, _, _, _, a⟩; cases a)
  | loan hF hr hcx hup hG hw hy hny =>
    rename_i f F y p cl m g G x lk' k lk iy ny
    refine h.mono (fun v j i => ?_) rfl rfl (Nat.le_succ _)
    simp only [arm_iff]
    by_cases e : j = g
    · subst e; rw [upd_same, hG]; simp [ar_none]
    · by_cases e' : j = f
      · subst e'; rw [upd_ne _ _ _ e, upd_same, hF]; simp only [Option.some.injEq, exists_eq_left']
        constructor
        · rintro ⟨x, kd, al, lk, c, pk, a⟩; obtain ⟨al', a, _⟩ := park_nam a; exact ⟨x, kd, al', lk, c, pk, a⟩
        · rintro ⟨x, kd, al, lk, c, pk, a⟩
          refine ⟨x, kd, al, lk, c, pk, park_nam' a ?_⟩
          rintro rfl; have := (hi.x j F hF).pn _ _ _ _ _ _ a; cases this
      · rw [upd_ne _ _ _ e, upd_ne _ _ _ e']
  | dfr hF hr => exact h.upd hF rfl (fun v i => ar_mk (by simp)) rfl rfl (Nat.le_succ _)
  | scope hF hr => exact h.upd hF rfl (fun v i => (ar_mk (by simp)).trans (ar_mk (by simp))) rfl rfl (Nat.le_succ _)
  | dfrR hF hr he => exact h.upd hF rfl (fun v i => by rw [he]; exact (ar_mk (by simp)).trans (ar_mk (by simp)).symm) rfl rfl (Nat.le_refl _)
  | endB hF he hm =>
    rename_i f F x r kd al lk v c id pk
    refine h.take2 (v := v) (i := id) rfl hF rfl ⟨_, _, _, _, _, _, hm⟩ (fun w j => ?_) rfl (Nat.le_refl _)
    refine (ar_mk (by simp)).trans ((ar_dis (hs0.nms f F hF) hm (hs0.idNam hF hm)).trans ?_)
    simp only [Option.some.injEq, Prod.mk.injEq]
    exact and_congr_right fun _ => not_congr ⟨fun ⟨_, ⟨a, _⟩, b⟩ => ⟨a.symm, b⟩, fun ⟨a, b⟩ => ⟨c, ⟨a.symm, rfl⟩, b⟩⟩
  | endN hF he hm hk hc => exact h.upd hF rfl (rem hF hm) rfl rfl (Nat.le_refl _)
  | endC hF he hm hH hp =>
    rename_i f F x r kd al lk id k H lk'
    have h1 : VInv (relF st f F x id (.wait k r lk)) none := h.upd hF rfl (rem hF hm) rfl rfl (Nat.le_refl _)
    have hkf : k ≠ f := by
      rintro rfl; rw [hF] at hH; cases hH; rw [hp] at he; cases he
    exact h1.upd (f := k) (F := H) (by simp only [relF]; rw [upd_ne _ _ _ hkf]; exact hH) rfl (fun _ _ => Iff.rfl) rfl rfl (Nat.le_refl _)
  | endP hF hr he =>
    rename_i f F σ x al lk dt id pk es
    refine h.upd hF rfl (fun v i => ?_) rfl rfl (Nat.le_refl _)
    have := (hi.x f F hF).pn _ _ _ _ _ _ (by rw [he]; exact List.mem_cons_self)
    subst this; rw [he]; exact ar_none.symm
  | cancel hF hr hσ he =>
    rename_i f F σ s lk ids es
    refine h.mono (fun v j i => ?_) rfl rfl (Nat.le_refl _)
    simp only [arm_iff]
    by_cases e : j = f
    · subst e; rw [upd_same, hF]; simp only [Option.some.injEq, exists_eq_left']; rw [he]
      exact (ar_mk (by simp)).trans (ar_mk (by simp)).symm
    · rw [upd_ne _ _ _ e]; simp only [Cleanup.cancelKids, Option.map_eq_some_iff]
      constructor
      · rintro ⟨_, ⟨J, a, rfl⟩, b⟩; refine ⟨J, a, ?_⟩; split at b <;> exact b
      · rintro ⟨J, a, b⟩; refine ⟨_, ⟨J, a, rfl⟩, ?_⟩; split <;> exact b
  | scpEnd hF hr he hno hσ hτ => exact h.upd hF rfl (fun v i => by rw [he]; exact (ar_mk (by simp)).symm) rfl rfl (Nat.le_refl _)
  | ret hF hr he hup hG hw hc =>
    rename_i f F σ g G r lk c
    refine h.mono (fun v j i => ?_) rfl rfl (Nat.le_refl _)
    simp only [arm_iff]
    by_cases e : j = g
    · subst e; rw [upd_same, hG]; simp
    · by_cases e' : j = f
      · subst e'; rw [upd_ne _ _ _ e, upd_same, hF]; simp [he, Ar]
      · rw [upd_ne _ _ _ e, upd_ne _ _ _ e']
  | fin hF hr he hup =>
    rename_i f F σ
    refine h.mono (fun v j i => ?_) rfl rfl (Nat.le_refl _)
    simp only [arm_iff]
    by_cases e' : j = f
    · subst e'; rw [upd_same, hF]; simp [he, Ar]
    · rw [upd_ne _ _ _ e']
theorem Reach.vinv {P pol main st} (wf : WfProg P main) (hs : Reach P pol main st) : VInv st none := by
  have key : ∀ a b, Steps P pol a b → Inv P a → VInv a none → VInv b none := by
    intro a b hs; induction hs with
    | refl => exact fun _ h => h
    | head q _ ih => exact fun h h' => ih (h.step wf.fns q) (h'.step h q)
  refine key _ _ hs (.init wf.main) ?_
  have k0 : ∀ v g i, ¬ Arm (init main) v g i := by
    rintro v g i ⟨G, a, x, _, _, _, _, _, b⟩
    simp only [init, upd] at a; split at a
    · cases a; cases b
    · cases a
  exact ⟨fun _ _ _ _ _ a => absurd a (k0 _ _ _), fun _ _ _ a => absurd a (k0 _ _ _), fun _ h => (by cases h), fun _ h => (by cases h), .nil, fun _ h => (by cases h), fun _ h => (by cases h)⟩

/-- **Claim 5.** No drop body starts twice for one value. A value whose drop body hasn't started has exactly one owner, in a
    live frame, however often it was given away. So once no frame is left, the drop body has run exactly once for every value. -/
theorem drop_bodies_run_exactly_once {P pol main st} (wf : WfProg P main) (hs : Reach P pol main st) :
    st.dead.Nodup ∧ (∀ v ∈ st.made, v ∈ st.dead ∨ ∃ f i, Arm st v f i ∧ ∀ f' i', Arm st v f' i' → f' = f ∧ i' = i) ∧
    (∀ v f i, Arm st v f i → v ∉ st.dead) ∧ ((∀ f, st.fr f = none) → ∀ v ∈ st.made, v ∈ st.dead) := by
  have h := hs.vinv wf
  refine ⟨h.once, fun v hv => ?_, fun v f i a => (h.arm v f i a).2.1, fun hn v hv => ?_⟩
  · rcases h.all v hv with a | a | ⟨f, i, a⟩
    · exact .inl a
    · cases a
    · exact .inr ⟨f, i, a, fun f' i' b => h.uni _ _ _ _ _ b a⟩
  · rcases h.all v hv with a | a | ⟨f, i, F, a, _⟩
    · exact a
    · cases a
    · rw [hn f] at a; cases a

/-- **Claim 5, the rest.** When a name ends, and so when its drop body starts, nothing alive is borrowed from it:
    no borrow in any frame, no capture of a task, nothing a loan holds. -/
theorem drop_body_unborrowed {P pol main st f F x r kd al lk dt id pk} (wf : WfProg P main) (hs : Reach P pol main st)
    (hF : st.fr f = some F) (he : Ends F.cur F.ents x r) (hm : .nam x kd al lk dt id pk ∈ F.ents) :
    ∀ z n, st.tab z = some n → id ∉ n.ch := by
  have h := hs.inv wf
  obtain ⟨a1, a2, a3, _⟩ := ends_J h hF he hm
  obtain ⟨n, n1, n2, n3, _⟩ := h.s.nmd f F hF _ _ _ _ _ _ _ hm
  exact h.s.childless hF a3 n1 n2 (by rw [n3]; exact ers_lks (P := fun l => l.1 ≠ x) a2)

/-! ## 13. Leaving a `scope`, and cancellation -/

theorem K_scp {st g s} : (s, false) ∈ K st g ↔ ∃ G lk ids cn, st.fr g = some G ∧ .scp s lk ids cn ∈ G.ents := by
  rw [K_mem]; constructor
  · rintro ⟨G, a, e, b, c⟩; cases e <;> simp [ski] at c; subst c; exact ⟨G, _, _, _, a, b⟩
  · rintro ⟨G, lk, ids, cn, a, b⟩; exact ⟨G, a, _, b, rfl⟩

/-- everything a frame is inside of is still there -/
theorem SInv.ancOk {st} (h : SInv st) : ∀ f F, st.fr f = some F → ∀ a ∈ F.anc, (∃ G, st.fr a = some G) ∨ ∃ g, (a, false) ∈ K st g ∧ (g ∈ F.anc) := by
  intro f
  induction f using Nat.strongRecOn with
  | ind f ih =>
    intro F hF a ha
    have hu := h.up f F hF
    unfold UpOk at hu; split at hu
    · rw [hu.1] at ha; cases ha
    · rename_i g _
      obtain ⟨G, a1, a2, a3, _⟩ := hu
      rw [a2] at ha ⊢
      rcases List.mem_cons.1 ha with rfl | ha
      · exact .inl ⟨G, a1⟩
      · exact (ih g a3 G a1 a ha).imp id fun ⟨k, b, c⟩ => ⟨k, b, List.mem_cons_of_mem _ c⟩
    · rename_i g s _
      obtain ⟨G, lk, ids, cn, a1, a2, a3, a4, _⟩ := hu
      rw [a3] at ha ⊢
      rcases List.mem_cons.1 ha with rfl | ha
      · exact .inr ⟨g, K_scp.2 ⟨G, _, _, _, a1, a2⟩, by simp⟩
      · rcases List.mem_cons.1 ha with rfl | ha
        · exact .inl ⟨G, a1⟩
        · exact (ih g a4 G a1 a ha).imp id fun ⟨k, b, c⟩ => ⟨k, b, by simp [c]⟩

/-- nothing made inside something is there without a frame inside of it -/
theorem SInv.fsOk {st} (h : SInv st) {z n a} (hz : st.tab z = some n) (ha : a ∈ n.fs) : (∃ f F, st.fr f = some F ∧ (a = f ∨ a ∈ F.anc)) ∨ ∃ g, (a, false) ∈ K st g := by
  obtain ⟨f, F, hF, hh⟩ := h.hold z n hz
  rcases hh with hh | ⟨x, kd, al, lk, dt, pk, he, hk⟩ | ⟨s, lk, ids, cn, he, hi⟩
  · have hu := h.up f F hF
    unfold UpOk at hu
    split at hu
    · rw [hu.2.1] at hh; cases hh
    · obtain ⟨_, _, _, _, q, _⟩ := hu
      rw [((q z hh).2.2 n hz).2] at ha; exact .inl ⟨f, F, hF, List.mem_cons.1 ha⟩
    · obtain ⟨_, _, _, _, _, _, _, _, q, _⟩ := hu; rw [q] at hh; cases hh
  · obtain ⟨n', a1, b, c, d, e⟩ := h.nmd f F hF _ _ _ _ _ _ _ he
    rw [hz] at a1; cases a1
    have : n.fs = f :: F.anc := by
      cases kd
      · exact e.2.2.2
      · exact e.2.2
      · exact e.1
      · exact absurd rfl hk
    rw [this] at ha; exact .inl ⟨f, F, hF, List.mem_cons.1 ha⟩
  · obtain ⟨_, w⟩ := h.scp f F hF s lk ids cn he
    obtain ⟨n', a1, _, c, _⟩ := w z hi
    rw [hz] at a1; cases a1
    rw [c] at ha
    rcases List.mem_cons.1 ha with rfl | ha
    · exact .inr ⟨f, K_scp.2 ⟨F, _, _, _, hF, he⟩⟩
    · exact .inl ⟨f, F, hF, List.mem_cons.1 ha⟩

/-- **Claim 4.** In any reachable state in which the `scope` `s` is not (or no longer) open in some frame: no frame of any task started in it
    is left, at whatever depth (nested scopes, functions called there, cleanup that waits there), and no borrow made in it or
    captured by one of its tasks is alive. -/
theorem closed_scope_is_empty {P pol main st s} (wf : WfProg P main) (hs : Reach P pol main st)
    (hc : ∀ g G lk ids cn, st.fr g = some G → .scp s lk ids cn ∉ G.ents) (hf : st.fr s = none) :
    (∀ h H, st.fr h = some H → s ∉ H.anc) ∧ ∀ z n, st.tab z = some n → s ∉ n.fs := by
  have h := hs.inv wf
  have k : ∀ g, (s, false) ∉ K st g := by
    intro g hg; obtain ⟨G, lk, ids, cn, a, b⟩ := K_scp.1 hg; exact hc g G lk ids cn a b
  have a1 : ∀ h H, st.fr h = some H → s ∉ H.anc := by
    intro j J hJ hj
    rcases h.s.ancOk j J hJ s hj with ⟨G, a⟩ | ⟨g, a, _⟩
    · rw [hf] at a; cases a
    · exact k g a
  refine ⟨a1, fun z n hz hn => ?_⟩
  rcases h.s.fsOk hz hn with ⟨f, F, a, rfl | b⟩ | ⟨g, a⟩
  · rw [hf] at a; cases a
  · exact a1 f F a b
  · exact k g a

/-- **Claim 4, at the moment it matters.** The step that lets control out of the `scope` `s`, normally, by an error or by
    a cancellation: right after it nothing of `s` is left, and everything its tasks had captured is given back. An error or a cancellation gets
    there only after the tasks of `s` were told to stop. -/
theorem leaving_scope {P pol main st st' f F s lk ids cn es σ} (wf : WfProg P main) (hs : Reach P pol main st)
    (hF : st.fr f = some F) (hr : F.cur = .sg σ) (he : F.ents = .scp s lk ids cn :: es) (hst : Step P pol st st')
    (hout : ∀ F', st'.fr f = some F' → ∀ lk ids cn, .scp s lk ids cn ∉ F'.ents) :
    (σ ≠ .go → cn = true) ∧ (∀ h H, st'.fr h = some H → s ∉ H.anc) ∧ (∀ z n, st'.tab z = some n → s ∉ n.fs) ∧ ∀ z ∈ ids, st'.tab z = none := by
  have h := hs.inv wf
  have hk := hs.kinv wf
  have hreach : Reach P pol main st' := by
    have : ∀ a b, Steps P pol a b → Step P pol b st' → Steps P pol a st' := by
      intro a b q; induction q with
      | refl => exact fun w => .head w .refl
      | head a _ ih => exact fun w => .head a (ih w)
    exact this _ _ hs hst
  have hsK : (s, false) ∈ K st f := K_scp.2 ⟨F, _, _, _, hF, by rw [he]; exact List.mem_cons_self⟩
  have hsn : st.fr s = none := (h.s.scp f F hF s lk ids cn (by rw [he]; exact List.mem_cons_self)).1
  have hslt : s < st.nx := K_lt h.s hsK
  -- the step must be the end of this scope
  have ks := h.kstep hst
  have hout' : (s, false) ∉ K st' f := fun q => by obtain ⟨G, lk, ids, cn, a, b⟩ := K_scp.1 q; exact hout G a lk ids cn b
  have hpop : ∀ g, (s, false) ∉ K st' g := by
    intro g hg
    have : (s, false) ∈ K st g := by
      cases ks with
      | same w => rw [← w.1]; exact hg
      | push f' b _ w _ _ _ =>
        rw [w] at hg; split at hg
        · rename_i e; subst e
          rcases List.mem_cons.1 hg with e | hg
          · cases e; omega
          · exact hg
        · exact hg
      | pop f' i b _ w ho _ _ _ =>
        by_cases e : g = f'
        · subst e; rw [w]; exact List.mem_cons_of_mem _ hg
        · rw [← ho g e]; exact hg
    have := (hk.uni _ _ _ _ _ this hsK).1; subst this; exact hout' hg
  have hsn' : st'.fr s = none := by
    cases e : st'.fr s with
    | none => rfl
    | some G => obtain ⟨G', a, _⟩ := (h.past hst).fr s G hslt e; rw [hsn] at a; cases a
  have hcl := closed_scope_is_empty wf hreach (s := s) (fun g G lk ids cn a b => hpop g (K_scp.2 ⟨G, _, _, _, a, b⟩)) hsn'
  refine ⟨?_, hcl.1, hcl.2, fun z hz => ?_⟩
  · intro hσ
    cases ks with
    | same w => rw [← w.1] at hsK; exact absurd hsK hout'
    | push f' b _ w _ _ _ =>
      refine absurd ?_ hout'
      rw [w]; split
      · rename_i e; subst e; exact List.mem_cons_of_mem _ hsK
      · exact hsK
    | pop f' i b _ w ho _ _ hb =>
      by_cases e : f = f'
      · subst e
        have hw := w; rw [K_some hF, he] at hw; simp only [sk, List.filterMap_cons, ski, List.cons.injEq, Prod.mk.injEq] at hw
        obtain ⟨⟨rfl, e⟩, _⟩ := hw
        obtain ⟨F', σ', lk', ids', cn', es', b1, b2, b3, b4⟩ := hb e.symm
        rw [hF] at b1; cases b1; rw [hr] at b2; cases b2; rw [he] at b3; cases b3; exact b4 hσ
      · rw [← ho f e] at hsK; exact absurd hsK hout'
  · cases e : st'.tab z with
    | none => rfl
    | some n' =>
      obtain ⟨_, w⟩ := h.s.scp f F hF s lk ids cn (by rw [he]; exact List.mem_cons_self)
      obtain ⟨n, a, _, c, _⟩ := w z hz
      obtain ⟨n₂, a2, b⟩ := (h.past hst).tab z n' (h.s.tabN z n a) e
      rw [a] at a2; cases a2
      exact absurd (by rw [b.1, c]; exact List.mem_cons_self) (hcl.2 z n' e)

/-- `f` was called, directly or not, by `g` (within one task) -/
inductive Calls (st : State) : Nat → Nat → Prop
  | one {f F g} : st.fr f = some F → F.up = .call g → Calls st f g
  | more {f F g h} : st.fr f = some F → F.up = .call g → Calls st g h → Calls st f h

/-- **Cancellation never cuts a cleanup body short.** Where a cancelled task stops, neither the frame nor any of its callers is in
    a `defer` or a drop body, and none of them is cleanup that had waited for a loan. (That is what `sh` says.) -/
theorem cleanup_not_cancelled {P pol main st f F} (wf : WfProg P main) (hs : Reach P pol main st) (hF : st.fr f = some F)
    (hc : Canc st F ∨ F.cur.isCan = true) : F.sh = false ∧ NoDm F.ents ∧ ∀ g, Calls st f g → ∃ G, st.fr g = some G ∧ G.sh = false ∧ NoDm G.ents := by
  have h := hs.inv wf
  have h0 : F.sh = false ∧ NoDm F.ents := by
    rcases hc with ⟨a, b, _⟩ | a
    · exact ⟨a, b⟩
    · exact (h.x f F hF).can a
  refine ⟨h0.1, h0.2, fun g hg => ?_⟩
  have key : ∀ F, st.fr f = some F → F.sh = false → ∃ G, st.fr g = some G ∧ G.sh = false ∧ NoDm G.ents := by
    clear hF h0 hc F
    induction hg with
    | one a b =>
      rename_i f F' g
      intro F hF hsh; rw [hF] at a; cases a
      have hu := h.s.up f _ hF; unfold UpOk at hu; simp only [b] at hu
      obtain ⟨G, q, _⟩ := hu
      exact ⟨G, q, h.g.sh f _ hF hsh g b G q⟩
    | more a b _ ih =>
      rename_i f F' g k _
      intro F hF hsh; rw [hF] at a; cases a
      have hu := h.s.up f _ hF; unfold UpOk at hu; simp only [b] at hu
      obtain ⟨G, q, _⟩ := hu
      exact ih G q (h.g.sh f _ hF hsh g b G q).1
  exact key F hF h0.1

theorem Steps.scpOld {P pol st st'} (hs : Steps P pol st st') (wf : ∀ f G, P.sg f = some G → WfFn P f G) (h : Inv P st) :
    ∀ s g, s < st.nx → (s, false) ∈ K st' g → (s, false) ∈ K st g := by
  induction hs with
  | refl => exact fun _ _ _ h => h
  | head a _ ih =>
    intro s g hs hk
    have := ih (h.step wf a) s g (Nat.lt_of_lt_of_le hs (h.past a).nx) hk
    cases h.kstep a with
    | same w => rw [← w.1]; exact this
    | push f' b _ w _ _ _ =>
      rw [w] at this; split at this
      · rename_i e; subst e
        rcases List.mem_cons.1 this with e | q
        · cases e; omega
        · exact q
      · exact this
    | pop f' i b _ w ho _ _ _ =>
      by_cases e : g = f'
      · subst e; rw [w]; exact List.mem_cons_of_mem _ this
      · rw [← ho g e]; exact this

/-- **Claim 2.** The call `g` has loaned and its cleanup waits (`st₀`). Take any use, by any frame, at that time
    that doesn't go through the loan (or anything else of `g`), and any later use (`st₁`) by the cleanup of `g`, or by a function or a task
    that cleanup started. The two never overlap with one of them changing something.
    Every call of a chain of loans has its own cleanup, and the theorem holds for each of them. -/
theorem waiting_cleanup_is_undisturbed {P pol main st₀ st₁ g G lk f z n o q m} (wf : WfProg P main) (h0 : Reach P pol main st₀)
    (hG : st₀.fr g = some G) (hp : G.cur = .parked lk) (hu : Touch st₀ f z n o q m) (ho : Outside st₀ g z n)
    (h01 : Steps P pol st₀ st₁) {j J z' n' q' m'} (hJ : st₁.fr j = some J) (hj : j = g ∨ g ∈ J.anc)
    (hu' : Touch st₁ j z' n' o q' m') : ¬ Clash (q, m) (q', m') := by
  refine waiting_cleanup_undisturbed wf h0 hG hp hu ho h01 hJ hj ?_ hu'
  rcases hj with rfl | hj
  · exact ⟨J, hJ⟩
  · have h := h0.inv wf
    rcases (h01.inv wf.fns h).s.ancOk j J hJ g hj with a | ⟨k, a, _⟩
    · exact a
    · obtain ⟨G', lk, ids, cn, b, c⟩ := K_scp.1 (h01.scpOld wf.fns h g k (h.s.frN g G hG) a)
      rw [(h.s.scp k G' b g lk ids cn c).1] at hG; cases hG

/-! ## 14. Nothing hangs: cleanup that waits is always reached -/

/-- a frame that runs can take a step, unless it waits at the end of a `scope` for a task that is still there -/
theorem Inv.canStep {P pol st f F} (h : Inv P st) (hk : KInv st) (hF : st.fr f = some F) (ha : F.cur.act = true) :
    (∃ st', Step P pol st st') ∨ ∃ j J s, st.fr j = some J ∧ J.up = .task f s := by
  have hT := h.t f F hF
  have hx := h.x f F hF
  unfold FT at hT
  have hcx0 := rfl (a := F.cx)
  have ends : ∀ x r kd al lk dt id pk, Ends F.cur F.ents x r → .nam x kd al lk dt id pk ∈ F.ents → ∃ st', Step P pol st st' := by
    intro x r kd al lk dt id pk he hm
    obtain ⟨a1, a2, a3, a4, a5, a6⟩ := ends_J h hF he hm
    cases dt with
    | some q => obtain ⟨v, c⟩ := q; exact ⟨_, .endB hF he hm⟩
    | none =>
      cases pk with
      | none => obtain ⟨c, b1, _⟩ := run_or_sg a4; exact ⟨_, .endN hF he hm a1 b1⟩
      | some k =>
        obtain ⟨n, _, _, _, _, w⟩ := h.s.nmd f F hF _ _ _ _ _ _ _ hm
        cases kd <;> simp at w
        obtain ⟨_, H, a, _, lk', b, _⟩ := w
        exact ⟨_, .endC hF he hm a b⟩
  cases hc : F.cur with
  | wait _ _ _ => rw [hc] at ha; cases ha
  | parked _ => rw [hc] at ha; cases ha
  | run s =>
    rw [hc] at hT; simp only at hT
    left
    have loc : ∀ c es, LStep pol (Canc st F) (.run s) F.ents c es → ∃ st', Step P pol st st' := fun c es w => ⟨_, .loc hF (by rw [hc]; exact w)⟩
    have rg : ∀ {gv S' ow}, SGive (ers F.ents) gv S' ow → ∃ st₁ F₁ og, RGive st f F gv st₁ F₁ og ∧ ers F₁.ents = S' ∧ og.map (fun q => (q.1, q.2.map (·.2))) = ow := by
      intro gv S' ow hg
      have : ∃ st₁ F₁ og, RGive st f F gv st₁ F₁ og := by
        cases hg with
        | no => exact ⟨_, _, _, .no⟩
        | yes a b => obtain ⟨dt', id, pk, w, _⟩ := ers_nam a; exact ⟨_, _, _, .yes w⟩
      obtain ⟨st₁, F₁, og, w⟩ := this
      obtain ⟨_, _, _, e, e', _⟩ := (h.open f).give hF hc w hg
      exact ⟨st₁, F₁, og, w, e, e'⟩
    cases s with
    | done => exact loc _ _ .done
    | acc m x p k => exact loc _ _ .acc
    | own x dt k =>
      cases dt with
      | none => exact ⟨_, .own hF hc⟩
      | some c => exact ⟨_, .ownB hF hc⟩
    | mv y x k =>
      generalize hcx : F.cx = cx0 at hT
      cases hT with
      | hyp a => exact a.elim
      | mv q _ _ =>
        obtain ⟨st₁, F₁, og, w, _, e⟩ := rg q
        cases w with | yes w => exact ⟨_, .mv hF hc (.yes (a := 0) w)⟩
    | bor x m y p dt k =>
      generalize hcx : F.cx = cx0 at hT
      cases hT with
      | hyp a => exact a.elim
      | bor _ q _ => obtain ⟨iy, ny, a, b, _⟩ := ok_rt h.s hF q; exact ⟨_, .bor hF hc a b⟩
    | call x φ args gv k =>
      generalize hcx : F.cx = cx0 at hT
      cases hT with
      | hyp a => exact a.elim
      | call q1 q2 _ _ _ _ _ _ => obtain ⟨st₁, F₁, og, w, _⟩ := rg q2; exact ⟨_, .call hF hc q1 w rfl⟩
    | drop x k =>
      generalize hcx : F.cx = cx0 at hT
      cases hT with
      | hyp a => exact a.elim
      | drop q _ _ _ _ => obtain ⟨dt', id, pk, w, _⟩ := ers_nam q; exact ends x (.run k) _ _ _ _ _ _ (by rw [hc]; exact .drop) w
      | dropB q _ _ _ => obtain ⟨dt', id, pk, w, _⟩ := ers_nam q; exact ends x (.run k) _ _ _ _ _ _ (by rw [hc]; exact .drop) w
    | dfr d k => exact ⟨_, .dfr hF hc⟩
    | block b k => exact loc _ _ .block
    | tr b h k => exact loc _ _ .tr
    | throw e => exact loc _ _ .throw
    | br a b k => exact loc _ _ .brl
    | loop b k => exact loc _ _ .loopx
    | loan y p =>
      generalize hcx : F.cx = cx0 at hT
      cases hT with
      | hyp a => exact a.elim
      | loan q _ _ _ _ =>
        obtain ⟨iy, ny, a, b, _⟩ := ok_rt h.s hF q
        obtain ⟨g, G, x, lk', k, lk, e1, e2, e3, _⟩ := h.g.fn f F hF _ _ hcx
        exact ⟨_, .loan hF hc hcx e1 e2 e3 a b⟩
    | scope b k => exact ⟨_, .scope hF hc⟩
    | spawn args gv b k =>
      generalize hcx : F.cx = cx0 at hT
      cases hT with
      | hyp a => exact a.elim
      | spawn q1 _ q3 _ _ _ =>
        obtain ⟨st₁, F₁, og, w, e, _⟩ := rg q1
        rw [← e] at q3
        obtain ⟨s, es', w'⟩ := ers_radd' (pidsOf (st₁.nx + 1) args) q3
        exact ⟨_, .spawn hF hc w w' rfl⟩
    | detach gv b k =>
      generalize hcx : F.cx = cx0 at hT
      cases hT with
      | hyp a => exact a.elim
      | detach q _ _ => obtain ⟨st₁, F₁, og, w, _⟩ := rg q; exact ⟨_, .detach hF hc w rfl⟩
    | chk k =>
      by_cases hz : Canc st F
      · exact loc _ _ (.chkCan hz)
      · exact loc _ _ (.chkOk hz)
  | sg σ =>
    rw [hc] at hT; simp only at hT
    have loc : ∀ c es, LStep pol (Canc st F) (.sg σ) F.ents c es → ∃ st', Step P pol st st' := fun c es w => ⟨_, .loc hF (by rw [hc]; exact w)⟩
    cases he : F.ents with
    | nil =>
      left
      cases hu : F.up with
      | root => exact ⟨_, .fin hF hc he (by rw [hu]; simp)⟩
      | task g s => exact ⟨_, .fin hF hc he (by rw [hu]; simp)⟩
      | call g =>
        have hup := h.s.up f F hF
        unfold UpOk at hup; simp only [hu] at hup
        obtain ⟨G, a1, _, _, _, ⟨_, r, lk, b, _⟩ | ⟨b, _⟩⟩ := hup
        · have hw := h.g.wt g G a1 f r lk b F hF
          have : ∃ c, resume pol r σ = some c := by
            cases r with
            | bind x m l k =>
              cases σ with
              | go =>
                obtain ⟨cl, e⟩ := hw.1 _ _ _ _ rfl
                rw [e, he] at hT
                cases hT with | nil q => exact absurd rfl (q _ _ rfl)
              | err l => exact ⟨_, rfl⟩
              | can l => exact ⟨_, rfl⟩
            | sig τ =>
              cases σ with
              | go => exact ⟨_, rfl⟩
              | err l => exact ⟨_, rfl⟩
              | can l => have := (hx.can (by rw [hc]; rfl)).1; rw [(hw.2 (by simp)).2] at this; cases this
            | run k =>
              cases σ with
              | go => exact ⟨_, rfl⟩
              | err l => exact ⟨_, rfl⟩
              | can l => have := (hx.can (by rw [hc]; rfl)).1; rw [(hw.2 (by simp)).2] at this; cases this
          obtain ⟨c, w⟩ := this
          exact ⟨_, .ret hF hc he hu a1 b w⟩
        · rw [act_parked ha] at b; cases b
    | cons e es =>
      cases e with
      | nam x kd al lk dt id pk =>
        left
        by_cases hk : kd = .par
        · subst hk; exact ⟨_, .endP hF hc he⟩
        · exact ends x (.sig σ) _ _ _ _ _ _ (by rw [hc, he]; exact .pop hk) (by rw [he]; exact List.mem_cons_self)
      | dfr i d => exact .inl ⟨_, .dfrR hF hc he⟩
      | scp s lk ids cn =>
        by_cases hno : ∃ j J g, st.fr j = some J ∧ J.up = .task g s
        · obtain ⟨j, J, g, a, b⟩ := hno
          have hu := h.s.up j J a
          unfold UpOk at hu; simp only [b] at hu
          obtain ⟨G, lk', ids', cn', c1, c2, _⟩ := hu
          have := (hk.uni s false false g f (K_scp.2 ⟨G, _, _, _, c1, c2⟩) (K_scp.2 ⟨F, _, _, _, hF, by rw [he]; exact List.mem_cons_self⟩)).1
          subst this; exact .inr ⟨j, J, s, a, b⟩
        · have hno' : ∀ h H g, st.fr h = some H → H.up ≠ .task g s := fun j J g a b => hno ⟨j, J, g, a, b⟩
          by_cases hσ : σ ≠ .go → cn = true
          · exact .inl ⟨_, .scpEnd hF hc he hno' hσ (.inl rfl)⟩
          · cases cn with
            | true => exact absurd (fun _ => rfl) hσ
            | false => exact .inl ⟨_, .cancel hF hc (fun e => hσ fun q => absurd e q) he⟩
      | blk k =>
        by_cases hσ : σ = .go
        · subst hσ; exact .inl (loc _ _ (by rw [he]; exact .blkGo))
        · exact .inl (loc _ _ (by rw [he]; exact .blkUp hσ))
      | tr h k =>
        cases σ with
        | go => exact .inl (loc _ _ (by rw [he]; exact .trGo))
        | err l => exact .inl (loc _ _ (by rw [he]; exact .trErr))
        | can l => exact .inl (loc _ _ (by rw [he]; exact .trCan))
      | dm r =>
        cases σ with
        | go =>
          have := hx.nb r (by rw [he]; exact List.mem_cons_self)
          obtain ⟨c, w⟩ := Option.ne_none_iff_exists'.1 this
          exact .inl (loc _ _ (by rw [he]; exact .dmGo w))
        | err l => exact .inl (loc _ _ (by rw [he]; exact .dmErr))
        | can l => have := (hx.can (by rw [hc]; rfl)).2 (.dm r) (by rw [he]; exact List.mem_cons_self); cases this

/-- **Nothing gets stuck.** As long as any frame is left, waiting cleanup included, some step is possible. Together with claims 1 and 5:
    a run that can't go on has run every `defer` it reached and every drop body. (Whether a body ever ends is another matter: loops may run forever.) -/
theorem no_deadlock {P pol main st f F} (wf : WfProg P main) (hs : Reach P pol main st) (hF : st.fr f = some F) : ∃ st', Step P pol st st' := by
  have h := hs.inv wf
  -- some frame isn't parked
  have h1 : ∀ f F, st.fr f = some F → ∃ g G, st.fr g = some G ∧ G.cur.isParked = false := by
    intro f
    induction f using Nat.strongRecOn with
    | ind f ih =>
      intro F hF
      cases hp : F.cur.isParked with
      | false => exact ⟨f, F, hF, hp⟩
      | true =>
        have hu := h.s.up f F hF; unfold UpOk at hu; split at hu
        · rw [hu.2.2] at hp; cases hp
        · obtain ⟨G, a, _, b, _⟩ := hu; exact ih _ b G a
        · obtain ⟨_, _, _, _, _, _, _, _, _, q⟩ := hu; rw [q] at hp; cases hp
  -- take the newest
  have h2 : ∀ n f F, st.nx - f ≤ n → st.fr f = some F → F.cur.isParked = false → ∃ st', Step P pol st st' := by
    intro n
    induction n with
    | zero => intro f F hn hF _; have := h.s.frN f F hF; omega
    | succ n ih =>
      intro f F hn hF hp
      have hf := h.s.frN f F hF
      cases hc : F.cur with
      | parked _ => rw [hc] at hp; cases hp
      | wait k r lk =>
        obtain ⟨H, a, b, c, _⟩ := h.s.wait f F hF k r lk hc
        have hu := h.s.up k H a; unfold UpOk at hu; simp only [b] at hu
        obtain ⟨_, _, _, d, _⟩ := hu
        exact ih k H (by omega) a c
      | run s =>
        rcases h.canStep (pol := pol) (hs.kinv wf) hF (by rw [hc]; rfl) with a | ⟨j, J, s, a, b⟩
        · exact a
        · have hu := h.s.up j J a; unfold UpOk at hu; simp only [b] at hu
          obtain ⟨_, _, _, _, _, _, _, d, _, e⟩ := hu
          exact ih j J (by omega) a e
      | sg s =>
        rcases h.canStep (pol := pol) (hs.kinv wf) hF (by rw [hc]; rfl) with a | ⟨j, J, s, a, b⟩
        · exact a
        · have hu := h.s.up j J a; unfold UpOk at hu; simp only [b] at hu
          obtain ⟨_, _, _, _, _, _, _, d, _, e⟩ := hu
          exact ih j J (by omega) a e
  obtain ⟨g, G, a, b⟩ := h1 f F hF
  exact h2 _ g G (Nat.le_refl _) a b

/-! ## 15. The short rule: check a `defer` where it is written, and keep the names it uses

  `J` walks the way out at every point that can fail. The proposed rule looks at a `defer` once, at its own line, and from
  there on forbids giving away or dropping a name it uses. This section shows when the second is enough for the first. -/

/-- `s` doesn't mention the name `y` -/
def Un (y : Var) : Stmt → Prop
  | .done => True
  | .acc _ x _ k => y ≠ x ∧ Un y k
  | .own x _ k => y ≠ x ∧ Un y k
  | .mv a b k => y ≠ a ∧ y ≠ b ∧ Un y k
  | .bor x _ z _ _ k => y ≠ x ∧ y ≠ z ∧ Un y k
  | .call x _ args gv k => y ≠ x ∧ (∀ A ∈ args, y ≠ A.y) ∧ (∀ q, gv = some q → y ≠ q.2) ∧ Un y k
  | .drop x k => y ≠ x ∧ Un y k
  | .dfr d k => Un y d ∧ Un y k
  | .block b k => Un y b ∧ Un y k
  | .tr b h k => Un y b ∧ Un y h ∧ Un y k
  | .throw _ => True
  | .br a b k => Un y a ∧ Un y b ∧ Un y k
  | .loop b k => Un y b ∧ Un y k
  | .loan z _ => y ≠ z
  | .scope b k => Un y b ∧ Un y k
  | .spawn args gv _ k => (∀ A ∈ args, y ≠ A.y) ∧ (∀ q, gv = some q → y ≠ q.2) ∧ Un y k
  | .detach gv _ k => (∀ q, gv = some q → y ≠ q.2) ∧ Un y k
  | .chk k => Un y k

/-- nothing that may still run from this table mentions `y`, and nothing is borrowed from it.
    `g`: the code after the blocks may run too (no error is on its way). -/
def Qt (y : Var) : Bool → Tbl → Prop
  | _, [] => True
  | g, .nam x _ _ lk dt :: S => (y = x → dt = none) ∧ (∀ l ∈ lk, l.1 ≠ y) ∧ Qt y g S
  | g, .dfr d :: S => Un y d ∧ Qt y g S
  | g, .scp lk :: S => (∀ l ∈ lk, l.1 ≠ y) ∧ Qt y g S
  | g, .blk k :: S => (g = true → Un y k) ∧ Qt y g S
  | _, .tr h k :: S => Un y h ∧ Un y k ∧ Qt y true S
  | _, .dm (.sig .go) :: S => Qt y true S
  | _, .dm (.sig _) :: S => Qt y false S
  | _, .dm (.run k) :: S => Un y k ∧ Qt y true S

theorem Qt.low {y S} : ∀ {g}, Qt y true S → Qt y g S := by
  intro g; cases g
  · induction S with
    | nil => exact fun h => h
    | cons e S ih =>
      cases e with
      | dm r => cases r with
        | sig σ => cases σ <;> exact fun h => h
        | run k => exact fun h => h
      | nam | scp | dfr | tr | blk => simp only [Qt]; grind
  · exact fun h => h
theorem Qt.lock {y S} : ∀ {g}, Qt y g S → NoLock y S := by
  induction S with
  | nil => intro g _ e he; cases he
  | cons e S ih =>
    intro g h
    have : (∀ l ∈ e.lks, l.1 ≠ y) ∧ ∃ g', Qt y g' S := by
      cases e with
      | dm r => cases r with
        | sig σ => cases σ <;> exact ⟨by simp [SEnt.lks], _, h⟩
        | run k => exact ⟨by simp [SEnt.lks], _, h.2⟩
      | nam => exact ⟨h.2.1, _, h.2.2⟩
      | scp => exact ⟨h.1, _, h.2⟩
      | dfr => exact ⟨by simp [SEnt.lks], _, h.2⟩
      | blk => exact ⟨by simp [SEnt.lks], _, h.2⟩
      | tr => exact ⟨by simp [SEnt.lks], _, h.2.2⟩
    obtain ⟨a, g', b⟩ := this
    intro e' he; rcases List.mem_cons.1 he with rfl | he
    · exact a
    · exact ih b e' he
theorem Qt.rm {y x S} : ∀ {g}, Qt y g S → Qt y g (rm x S) := by
  induction S with
  | nil => exact fun h => h
  | cons e S ih =>
    intro g h
    unfold Cleanup.rm at *; rw [List.filter_cons]; split
    · cases e with
      | dm r => cases r with
        | sig σ => cases σ <;> exact ih h
        | run k => exact ⟨h.1, ih h.2⟩
      | nam => exact ⟨h.1, h.2.1, ih h.2.2⟩
      | scp => exact ⟨h.1, ih h.2⟩
      | dfr => exact ⟨h.1, ih h.2⟩
      | blk => exact ⟨h.1, ih h.2⟩
      | tr => exact ⟨h.1, h.2.1, ih h.2.2⟩
    · cases e with
      | nam => exact ih h.2.2
      | _ => rename_i q; simp [SEnt.isNam] at q
theorem Qt.dis {y x S} : ∀ {g}, Qt y g S → Qt y g (S.map (SEnt.dis x)) := by
  induction S with
  | nil => exact fun h => h
  | cons e S ih =>
    intro g h
    cases e with
    | dm r => cases r with
      | sig σ => cases σ <;> exact ih h
      | run k => exact ⟨h.1, ih h.2⟩
    | nam => refine ⟨fun e => ?_, h.2.1, ih h.2.2⟩; split; rfl; exact h.1 e
    | scp => exact ⟨h.1, ih h.2⟩
    | dfr => exact ⟨h.1, ih h.2⟩
    | blk => exact ⟨h.1, ih h.2⟩
    | tr => exact ⟨h.1, h.2.1, ih h.2.2⟩

theorem rm_cons (y e) (S : Tbl) : rm y (e :: S) = if e.isNam y then rm y S else e :: rm y S := by
  unfold rm; rw [List.filter_cons]; cases e.isNam y <;> simp
theorem rm_keep {y e} {S : Tbl} (h : e.isNam y = false) : rm y (e :: S) = e :: rm y S := by rw [rm_cons, h]; rfl
theorem nam_ne {x y kd al lk dt} (h : y ≠ x) : (SEnt.nam x kd al lk dt).isNam y = false := by simpa [SEnt.isNam] using h
theorem rm_comm (x y) (S : Tbl) : rm y (rm x S) = rm x (rm y S) := by
  unfold rm; rw [List.filter_filter, List.filter_filter]; congr 1; funext e; exact Bool.and_comm _ _
theorem rm_dis (x y) (S : Tbl) : rm y (S.map (SEnt.dis x)) = (rm y S).map (SEnt.dis x) := by
  unfold rm; rw [List.filter_map]; congr 1
  apply List.filter_congr; intro e _; cases e <;> rfl
theorem parkE_nam (cl x kd al lk dt) : parkE cl (.nam x kd al lk dt) = none ∨ ∃ al', parkE cl (.nam x kd al lk dt) = some (.nam x kd al' lk dt) := by
  simp only [parkE]; split <;> (try split)
  · exact .inl rfl
  · exact .inr ⟨_, rfl⟩
  · exact .inr ⟨_, rfl⟩
theorem rm_park (cl y) (S : Tbl) : rm y (S.filterMap (parkE cl)) = (rm y S).filterMap (parkE cl) := by
  induction S with
  | nil => rfl
  | cons e S ih =>
    rw [rm_cons, List.filterMap_cons]
    cases e with
    | nam x kd al lk dt =>
      have hc : ∀ al', (SEnt.nam x kd al' lk dt).isNam y = (y == x) := fun _ => rfl
      rcases parkE_nam cl x kd al lk dt with e | ⟨al', e⟩ <;> rw [e, hc] <;> cases q : y == x <;>
        simp [rm_cons, List.filterMap_cons, e, hc, q, ih]
    | dfr | scp | blk | tr | dm => simp only [SEnt.isNam, parkE, Bool.false_eq_true, if_false, List.filterMap_cons, rm_cons, ih]
theorem Qt.park {y cl S} (hp : Parkable S) : Qt y true S → Qt y true (S.filterMap (parkE cl)) := by
  induction S with
  | nil => exact fun h => h
  | cons e S ih =>
    intro h
    have hp' : Parkable S := fun e he => hp e (List.mem_cons_of_mem _ he)
    have h0 := hp e List.mem_cons_self
    rw [List.filterMap_cons]
    cases e with
    | nam x kd al lk dt =>
      rcases parkE_nam cl x kd al lk dt with e | ⟨al', e⟩ <;> rw [e]
      · exact ih hp' h.2.2
      · exact ⟨h.1, h.2.1, ih hp' h.2.2⟩
    | dfr => exact ⟨h.1, ih hp' h.2⟩
    | scp => exact h0.elim
    | dm => exact h0.elim
    | blk => exact ih hp' h.2
    | tr => exact ih hp' h.2.2
theorem rm_sadd {lk y} : ∀ {S S' : Tbl}, sadd lk S = some S' → sadd lk (rm y S) = some (rm y S') := by
  intro S; induction S with
  | nil => intro S' h; simp [sadd] at h
  | cons e S ih =>
    intro S' h
    cases e <;> simp only [sadd, Option.some.injEq, Option.map_eq_some_iff, reduceCtorEq] at h
    case scp => subst h; rfl
    all_goals
      obtain ⟨a, h1, rfl⟩ := h
      rw [rm_cons, rm_cons]; split
      · exact ih h1
      · simp only [sadd, ih h1, Option.map_some]
theorem Qt.sadd {y lk} (hl : ∀ l ∈ lk, l.1 ≠ y) : ∀ {S S' g}, Cleanup.sadd lk S = some S' → Qt y g S → Qt y g S' := by
  intro S; induction S with
  | nil => intro S' g h; simp [Cleanup.sadd] at h
  | cons e S ih =>
    intro S' g h q
    cases e <;> simp only [Cleanup.sadd, Option.some.injEq, Option.map_eq_some_iff, reduceCtorEq] at h
    case scp =>
      subst h; refine ⟨fun l hl' => ?_, q.2⟩
      simp only [addl, List.mem_append, List.mem_filter] at hl'
      exact hl'.elim (q.1 l) (fun w => hl l w.1)
    all_goals obtain ⟨a, h1, rfl⟩ := h
    · exact ⟨q.1, q.2.1, ih h1 q.2.2⟩
    · exact ⟨q.1, ih h1 q.2⟩
    · exact ⟨q.1, ih h1 q.2⟩
    · exact ⟨q.1, q.2.1, ih h1 q.2.2⟩

theorem Ok.rm {S x p m y} (h : Ok S x p m) (hy : y ≠ x) : Ok (rm y S) x p m := by
  obtain ⟨⟨kd, al, lk, dt, a, b⟩, c⟩ := h
  exact ⟨⟨kd, al, lk, dt, List.mem_filter.2 ⟨a, by rw [nam_ne hy]; rfl⟩, b⟩, fun e he => c e (List.mem_filter.1 he).1⟩
theorem OkArgs.rm {S y} : ∀ {args}, OkArgs S args → (∀ A ∈ args, y ≠ A.y) → OkArgs (rm y S) args
  | [], _, _ => trivial
  | A :: as, ⟨a, b, c⟩, h => ⟨a.rm (h A List.mem_cons_self), b, OkArgs.rm c fun B hB => h B (List.mem_cons_of_mem _ hB)⟩
theorem NoLock.rm {S x y} (h : NoLock x S) : NoLock x (rm y S) := fun e he => h e (List.mem_filter.1 he).1
theorem Fresh.rm {S x y} (h : Fresh x S) : Fresh x (rm y S) := fun e he => h e (List.mem_filter.1 he).1
theorem mem_rm {S : Tbl} {x kd al lk dt y} (h : .nam x kd al lk dt ∈ S) (hy : y ≠ x) : .nam x kd al lk dt ∈ rm y S :=
  List.mem_filter.2 ⟨h, by rw [nam_ne hy]; rfl⟩
theorem SGive.rm {S gv S' ow y g} (h : SGive S gv S' ow) (hy : ∀ q, gv = some q → y ≠ q.2) (hq : Qt y g S) : SGive (rm y S) gv (rm y S') ow ∧ Qt y g S' := by
  cases h with
  | no => exact ⟨.no, hq⟩
  | yes a b => rw [rm_comm]; exact ⟨.yes (mem_rm a (hy _ rfl)) b.rm, hq.rm⟩

def Cond (y : Var) : SCur → Tbl → Prop
  | .run s, S => Un y s ∧ Qt y true S
  | .sg .go, S => Qt y true S
  | .sg _, S => Qt y false S
def Img (y : Var) (H : Hyp) : Hyp := fun cx s T' => ∃ T, T' = rm y T ∧ H cx s T

theorem Cond.up {y σ S} (h : Qt y true S) : Cond y (.sg σ) S := by cases σ <;> first | exact h | exact h.low
theorem Cond.dn {y σ S} (h : Cond y (.sg σ) S) : Qt y false S := by cases σ <;> first | exact h | exact Qt.low h
theorem Cond.cmb {y σ S} (h : Cond y (.sg σ) S) : Cond y (.sg σ.cmb) S := by cases σ <;> first | exact h | exact Qt.low h
theorem Cond.tl {y σ S S'} (h : Cond y (.sg σ) S) (w : ∀ g, Qt y g S → Qt y g S') : Cond y (.sg σ) S' := by cases σ <;> exact w _ h
theorem Cond.ex {y σ S} {A : Prop} (h : Cond y (.sg σ) S) (w : ∀ g, Qt y g S → A) : A := by cases σ <;> exact w _ h
theorem Qt.dm {y g σ S} : Qt y g (.dm (.sig σ) :: S) ↔ Cond y (.sg σ) S := by cases σ <;> exact Iff.rfl

/-- **Taking an unused name away breaks no waiting cleanup.** If code is accepted in a table, it is still accepted when a name is gone that
    nothing still to come mentions and nothing is borrowed from. (`hD`: a drop body mentions only its own `self`. The name has no drop body of its own.) -/
theorem J.forget {P : Prog} (hD : ∀ c x y, y ≠ x → Un y (P.dtor c x)) {H cx c S} (h : J P H cx c S) : ∀ {y}, Cond y c S → J P (Img y H) cx c (rm y S) := by
  have pmem : ∀ {S : Tbl} {y : Var}, Parkable S → Parkable (rm y S) := fun h e he => h e (List.mem_filter.1 he).1
  have bot : ∀ {y cx c S}, J P (Img y (fun _ _ _ => False)) cx c S → J P (fun _ _ _ => False) cx c S :=
    fun h => h.weaken fun _ _ _ ⟨_, _, w⟩ => w
  induction h with
  | hyp a => intro y q; exact .hyp ⟨_, rfl, a⟩
  | done _ a => intro y q; exact .done (a q.2)
  | acc p _ a => intro y q; exact .acc (p.rm q.1.1) (a ⟨q.1.2, q.2⟩)
  | own p _ a =>
    intro y q; have := a (y := y) ⟨q.1.2, fun e => absurd e q.1.1, by simp, q.2⟩
    rw [ownE, rm_keep (nam_ne q.1.1)] at this; exact .own p.rm this
  | mv p r _ a =>
    intro y q
    obtain ⟨g1, g2⟩ := p.rm (y := y) (by intro _ e; cases e; exact q.1.2.1) q.2
    have := a (y := y) ⟨q.1.2.2, fun e => absurd e q.1.1, by simp, g2⟩
    rw [ownE, rm_keep (nam_ne q.1.1)] at this; exact .mv g1 r.rm this
  | bor p r _ a =>
    intro y q; have := a (y := y) ⟨q.1.2.2, fun e => absurd e q.1.1, by simpa using fun e => q.1.2.1 e.symm, q.2⟩
    rw [rm_keep (nam_ne q.1.1)] at this; exact .bor p.rm (r.rm q.1.2.1) this
  | call p r s t u _ _ _ a b c =>
    intro y q
    obtain ⟨⟨h1, h2, h3, h4⟩, h5⟩ := q
    obtain ⟨g1, g2⟩ := r.rm h3 h5
    have := a (y := y) ⟨h4, fun e => absurd e h1, by
      intro l hl; simp only [clLk, List.mem_flatMap, List.mem_map] at hl; obtain ⟨A, hA, _, _, rfl⟩ := hl; exact fun e => h2 A hA e.symm, g2⟩
    rw [rm_keep (nam_ne h1)] at this
    exact .call p g1 s.rm (t.rm h2) u this (b g2.low) (c g2.low)
  | drop p r s _ _ a b =>
    intro y q
    have a' := a (y := y) ⟨q.1.2, q.2.rm⟩
    rw [rm_comm] at a'
    refine .drop (mem_rm p q.1.1) r s.rm a' fun e => ?_
    have b' := b e (y := y) (Qt.low q.2.rm); rw [rm_comm] at b'; exact b'
  | dropB p r s _ a =>
    intro y q
    have := a (y := y) ⟨hD _ _ _ q.1.1, q.1, q.2.dis⟩
    rw [rm_keep rfl, rm_dis] at this
    exact .dropB (mem_rm p q.1.1) r s.rm this
  | dfr _ a => intro y q; exact .dfr (a (y := y) ⟨q.1.2, q.1.1, q.2⟩)
  | block _ a => intro y q; exact .block (a (y := y) ⟨q.1.1, fun _ => q.1.2, q.2⟩)
  | tr _ a => intro y q; exact .tr (a (y := y) ⟨q.1.1, q.1.2.1, q.1.2.2, q.2⟩)
  | throw _ a => intro y q; exact .throw (a q.2.low)
  | br _ _ a b => intro y q; exact .br (a (y := y) ⟨q.1.1, fun _ => q.1.2.2, q.2⟩) (b (y := y) ⟨q.1.2.1, fun _ => q.1.2.2, q.2⟩)
  | loop _ _ a b =>
    intro y q
    have w : ∀ {H : Hyp} {cx₀ s₀ S₀}, ∀ cx s S, Img y (fun c s T => H c s T ∨ (c = cx₀ ∧ s = s₀ ∧ T = S₀)) cx s S → (Img y H cx s S ∨ (cx = cx₀ ∧ s = s₀ ∧ S = rm y S₀)) := by
      rintro H cx₀ s₀ S₀ cx s S ⟨T, rfl, h | ⟨rfl, rfl, rfl⟩⟩
      · exact .inl ⟨T, rfl, h⟩
      · exact .inr ⟨rfl, rfl, rfl⟩
    exact .loop ((a (y := y) ⟨q.1.2, q.2⟩).weaken w) ((b (y := y) ⟨q.1.1, fun _ => q.1, q.2⟩).weaken w)
  | loan p r s t _ a =>
    intro y q
    have hl := Qt.lock q.2
    refine .loan (p.rm q.1) (pmem r) ?_ ?_ ?_
    · rw [← rm_park]
      intro e he l hle
      obtain ⟨kd, al, lk, dt, w1, w2⟩ := s e (List.mem_filter.1 he).1 l hle
      exact ⟨kd, al, lk, dt, mem_rm w1 (fun e' => (q.2.park (cl := _) r).lock e (List.mem_filter.1 he).1 l hle e'.symm), w2⟩
    · obtain ⟨kd, al, lk, dt, w1, w2⟩ := t
      rw [← rm_park]; exact ⟨kd, al, lk, dt, mem_rm w1 q.1, w2⟩
    · rw [← rm_park]; exact bot (a (y := y) (q.2.park r))
  | scope _ a => intro y q; exact .scope (a (y := y) ⟨q.1.1, by simp, fun _ => q.1.2, q.2⟩)
  | spawn p r s t _ u a _ =>
    intro y q
    obtain ⟨g1, g2⟩ := p.rm q.1.2.1 q.2
    refine .spawn g1 (r.rm q.1.1) (rm_sadd s) t (a (y := y) ⟨q.1.2.2, g2.sadd ?_ s⟩) u
    intro l hl; simp only [argLk, List.mem_map] at hl; obtain ⟨A, hA, rfl⟩ := hl; exact fun e => q.1.1 A hA e.symm
  | detach p _ t a _ =>
    intro y q
    obtain ⟨g1, g2⟩ := p.rm q.1.1 q.2
    exact .detach g1 (a (y := y) ⟨q.1.2, g2⟩) t
  | chk _ _ _ a b c => intro y q; exact .chk (a q) (b q.2.low) (c q.2.low)
  | nil p => intro y q; exact .nil p
  | nam p _ _ a b =>
    intro y q
    have hS := Cond.tl q fun g (w : Qt y g (.nam _ _ _ _ _ :: _)) => w.2.2
    rw [rm_cons]; split
    · exact a hS
    · exact .nam (by rename_i hn; have := p.rm (y := y); rwa [rm_keep (by simpa using hn)] at this) (a hS) fun e => b e hS.cmb
  | namB p _ a =>
    intro y q
    rename_i H cx σ x kd al lk c S _
    have hS := Cond.tl q fun g (w : Qt y g (.nam _ _ _ _ _ :: _)) => w.2.2
    have hy : y ≠ x := fun e => by have := Cond.ex q fun g (w : Qt y g (.nam _ _ _ _ _ :: _)) => w.1 e; cases this
    have hlk := Cond.ex q fun g (w : Qt y g (.nam _ _ _ _ _ :: _)) => w.2.1
    have := a (y := y) ⟨hD _ _ _ hy, Qt.dm.2 (Cond.tl hS fun g w => ⟨fun _ => rfl, hlk, w⟩)⟩
    rw [rm_keep rfl, rm_keep (nam_ne hy)] at this
    rw [rm_keep (nam_ne hy)]
    exact .namB (by have := p.rm (y := y); rwa [rm_keep (nam_ne hy)] at this) this
  | dfrR _ a =>
    intro y q
    have hS := Cond.tl q fun g (w : Qt y g (.dfr _ :: _)) => w.2
    exact .dfrR (a (y := y) ⟨Cond.ex q fun g (w : Qt y g (.dfr _ :: _)) => w.1, Qt.dm.2 hS⟩)
  | scp _ _ _ a b c =>
    intro y q
    have hS := Cond.tl q fun g (w : Qt y g (.scp _ :: _)) => w.2
    exact .scp (a hS) (fun e => b e hS.dn) (fun e => c e hS.dn)
  | blkGo _ a => intro y q; exact .blkGo (a ⟨q.1 rfl, q.2⟩)
  | blkUp p _ a => intro y q; exact .blkUp p (a (Cond.tl q fun g (w : Qt y g (.blk _ :: _)) => w.2))
  | trGo _ a => intro y q; exact .trGo (a ⟨q.2.1, q.2.2⟩)
  | trErr _ a => intro y q; exact .trErr (a (y := y) ⟨q.1, fun _ => q.2.1, q.2.2⟩)
  | trCan _ a => intro y q; exact .trCan (a (Qt.low q.2.2))
  | dmGo _ a =>
    intro y q; refine .dmGo (a ?_)
    rename_i r _ _
    cases r with
    | sig σ => exact Qt.dm.1 q
    | run k => exact q
  | dmErr _ a =>
    intro y q; refine .dmErr (a ?_)
    rename_i r _ _
    cases r with
    | sig σ => exact (Qt.dm.1 q).cmb
    | run k => exact Qt.low q.2
  | dmCan => intro y q; exact .dmCan

/-- a stretch of the table without waiting cleanup: plain names and block ends. `lk` borrows none of these names. -/
def Quiet (lk : List Lk) (pre : Tbl) : Prop := ∀ e ∈ pre, match e with
  | .nam x _ _ _ dt => dt = none ∧ ∀ l ∈ lk, l.1 ≠ x
  | .blk _ => True
  | _ => False

/-- The tables that code obeying the short rule can have open. Each cleanup body is walked once, at the line that makes it wait
    (`dfr`, `armed`). After that, a name can end only if nothing that may still run mentions it (`gone`). -/
inductive Kept (P : Prog) (cx : Ctx) : Tbl → Prop
  | nil : Kept P cx []
  /-- a new name -/
  | name {x kd al lk S} : Kept P cx S → NoLock x (.nam x kd al lk none :: S) → Kept P cx (.nam x kd al lk none :: S)
  /-- a new name whose class has a drop body -/
  | armed {x kd al lk c S} : Kept P cx S → NoLock x (.nam x kd al lk (some c) :: S) →
      (∀ σ, σ ≠ .go → J0 P cx (.run (P.dtor c x)) (.dm (.sig σ) :: .nam x kd al lk none :: S)) → Kept P cx (.nam x kd al lk (some c) :: S)
  | dfr {d S} : Kept P cx S → (∀ σ, σ ≠ .go → J0 P cx (.run d) (.dm (.sig σ) :: S)) → Kept P cx (.dfr d :: S)
  | blk {k S} : Kept P cx S → Kept P cx (.blk k :: S)
  | tr {h k S} : Kept P cx S → J0 P cx (.run h) (.blk k :: S) → Kept P cx (.tr h k :: S)
  | scope {S} : Kept P cx S → Kept P cx (.scp [] :: S)
  /-- the newest entry is over -/
  | pop {e S} : Kept P cx (e :: S) → Kept P cx S
  /-- `y` is given away or dropped -/
  | gone {y S} : Kept P cx S → Qt y false S → Kept P cx (rm y S)
  /-- a new task's captures, when no cleanup waits that is newer than the `scope` -/
  | spawn {lk l pre S} : Kept P cx (pre ++ .scp l :: S) → Quiet lk pre → Kept P cx (pre ++ .scp (addl l lk) :: S)

theorem Qt.tail {y e S g} (h : Qt y g (e :: S)) : ∃ g', Qt y g' S := by
  cases e with
  | dm r => cases r with
    | sig σ => cases σ <;> exact ⟨_, h⟩
    | run k => exact ⟨_, h.2⟩
  | nam => exact ⟨_, h.2.2⟩
  | tr => exact ⟨_, h.2.2⟩
  | _ => exact ⟨_, h.2⟩

theorem ways_out {P : Prog} (hD : ∀ c x y, y ≠ x → Un y (P.dtor c x)) {cx S} (h : Kept P cx S) :
    ∀ pre T, S = pre ++ T → ∀ σ, σ ≠ .go → J0 P cx (.sg σ) T := by
  -- a suffix is the whole thing or a suffix of the rest
  have suf : ∀ {e : SEnt} {S : Tbl} {C : Tbl → Prop}, C (e :: S) → (∀ pre T, S = pre ++ T → C T) → ∀ pre T, e :: S = pre ++ T → C T := by
    intro e S C a b pre T h
    cases pre with
    | nil => simp only [List.nil_append] at h; subst h; exact a
    | cons e' pre => simp only [List.cons_append, List.cons.injEq] at h; exact b pre T h.2
  induction h with
  | nil => intro pre T h σ hσ; simp only [List.nil_eq, List.append_eq_nil_iff] at h; rw [h.2]; exact .nil fun _ _ _ => hσ
  | name _ a ih => exact suf (C := fun T => ∀ σ, σ ≠ .go → J0 P cx (.sg σ) T) (fun σ hσ => .nam a (ih [] _ rfl σ hσ) fun _ => ih [] _ rfl _ (by cases σ <;> simp [SSig.cmb])) ih
  | armed _ a b ih => exact suf (C := fun T => ∀ σ, σ ≠ .go → J0 P cx (.sg σ) T) (fun σ hσ => .namB a (b σ hσ)) ih
  | dfr _ b ih => exact suf (C := fun T => ∀ σ, σ ≠ .go → J0 P cx (.sg σ) T) (fun σ hσ => .dfrR (b σ hσ)) ih
  | blk _ ih => exact suf (C := fun T => ∀ σ, σ ≠ .go → J0 P cx (.sg σ) T) (fun σ hσ => .blkUp hσ (ih [] _ rfl σ hσ)) ih
  | tr _ b ih =>
    refine suf (C := fun T => ∀ σ, σ ≠ .go → J0 P cx (.sg σ) T) (fun σ hσ => ?_) ih
    cases σ with
    | go => exact absurd rfl hσ
    | err => exact .trErr b
    | can => exact .trCan (ih [] _ rfl _ hσ)
  | scope _ ih => exact suf (C := fun T => ∀ σ, σ ≠ .go → J0 P cx (.sg σ) T) (fun σ hσ => .scp (ih [] _ rfl σ hσ) (fun e => absurd e hσ) (fun e => absurd e hσ)) ih
  | pop _ ih => intro pre T h; exact ih (_ :: pre) T (by rw [h]; rfl)
  | gone _ q ih =>
    rename_i y S _
    have key : ∀ (S : Tbl) pre T, rm y S = pre ++ T → ∀ g, Qt y g S → ∃ pre' T' g', S = pre' ++ T' ∧ T = rm y T' ∧ Qt y g' T' := by
      intro S; induction S with
      | nil => intro pre T h g q; simp only [rm, List.filter_nil, List.nil_eq, List.append_eq_nil_iff] at h; exact ⟨[], [], g, rfl, by rw [h.2]; rfl, q⟩
      | cons e S ih =>
        intro pre T h g q
        obtain ⟨g', q'⟩ := q.tail
        rw [rm_cons] at h; split at h
        · obtain ⟨p, T', g₂, a, b, c⟩ := ih pre T h g' q'; exact ⟨e :: p, T', g₂, by rw [a]; rfl, b, c⟩
        · cases pre with
          | nil => rename_i hn; exact ⟨[], e :: S, g, rfl, by rw [rm_cons, if_neg hn]; exact h.symm, q⟩
          | cons e' pre =>
            simp only [List.cons_append, List.cons.injEq] at h
            obtain ⟨p, T', g₂, a, b, c⟩ := ih pre T h.2 g' q'; exact ⟨e :: p, T', g₂, by rw [a]; rfl, b, c⟩
    intro pre T h σ hσ
    obtain ⟨p, T', g', a, b, c⟩ := key S pre T h false q
    have hc : Cond y (.sg σ) T' := by
      have : Qt y false T' := by cases g'; exact c; exact Qt.low c
      cases σ
      · exact absurd rfl hσ
      · exact this
      · exact this
    rw [b]; exact ((ih p T' a σ hσ).forget hD hc).weaken fun _ _ _ ⟨_, _, w⟩ => w
  | spawn _ hq ih =>
    rename_i lk l pre S _
    have key : ∀ pre, Quiet lk pre → (∀ p T, pre ++ .scp l :: S = p ++ T → ∀ σ, σ ≠ .go → J0 P cx (.sg σ) T) →
        ∀ p T, pre ++ .scp (addl l lk) :: S = p ++ T → ∀ σ, σ ≠ .go → J0 P cx (.sg σ) T := by
      intro pre; induction pre with
      | nil =>
        intro _ ih
        have ih' : ∀ p T, S = p ++ T → ∀ σ, σ ≠ .go → J0 P cx (.sg σ) T := fun p T h => ih (.scp l :: p) T (by rw [h]; rfl)
        exact suf (C := fun T => ∀ σ, σ ≠ .go → J0 P cx (.sg σ) T) (fun σ hσ => .scp (ih' [] _ rfl σ hσ) (fun e => absurd e hσ) (fun e => absurd e hσ)) ih'
      | cons e pre ihp =>
        intro hq ih
        have ih' := ihp (fun e he => hq e (List.mem_cons_of_mem _ he)) fun p T h => ih (e :: p) T (by rw [List.cons_append, h]; rfl)
        refine suf (C := fun T => ∀ σ, σ ≠ .go → J0 P cx (.sg σ) T) (fun σ hσ => ?_) ih'
        have h0 := ih [] _ rfl σ hσ
        have hqe := hq e List.mem_cons_self
        cases e with
        | nam x kd al lk' dt =>
          obtain ⟨rfl, hx⟩ := hqe
          refine .nam ?_ (ih' [] _ rfl σ hσ) fun _ => ih' [] _ rfl _ (by cases σ <;> simp [SSig.cmb])
          intro e he l' hl'
          have hn := (J.nam' h0).1
          simp only [List.cons_append, List.mem_cons, List.mem_append] at he
          rcases he with rfl | he | rfl | he
          · exact hn _ (by simp) l' hl'
          · exact hn e (by simp [he]) l' hl'
          · simp only [SEnt.lks, addl, List.mem_append, List.mem_filter] at hl'
            rcases hl' with a | a
            · exact hn (.scp l) (by simp) l' a
            · exact hx l' a.1
          · exact hn e (by simp [he]) l' hl'
        | blk k => exact .blkUp hσ (ih' [] _ rfl σ hσ)
        | dfr | scp | tr | dm => exact hqe.elim
    exact key pre hq ih

/-- **The short rule is enough at every point where a function can be stopped.** With the table that is open at that point, the whole way out
    is accepted, for an error and for a cancellation: these are the premises that `J` asks for at each call, checkpoint and `throw`.
    What the short rule doesn't give: `spawn` into a `scope` that is older than a waiting `defer` (`Ex5` shows why), and `loan`,
    where the parameters shrink to the clause. There, waiting cleanup has to be walked again. -/
theorem defer_stays_valid {P : Prog} (hD : ∀ c x y, y ≠ x → Un y (P.dtor c x)) {cx S} (h : Kept P cx S) :
    J0 P cx (.sg .err) S ∧ J0 P cx (.sg .can) S :=
  ⟨ways_out hD h [] S rfl _ (by simp), ways_out hD h [] S rfl _ (by simp)⟩

/-! ## 16. The rule as a program, to run it on examples

  `jb` says yes only if `J` holds (`jb_sound`). It gives up on loops, and when `n` runs out. -/

instance (x S) : Decidable (Fresh x S) := by unfold Fresh; infer_instance
instance (x S) : Decidable (NoLock x S) := by unfold NoLock; infer_instance

def hasB (S : Tbl) (x : Var) (r : Rt) : Bool := S.any fun e => match e with
  | .nam y _ al _ _ => decide (x = y) && decide (Cov al r)
  | _ => false
theorem hasB_ok {S x r} (h : hasB S x r = true) : ∃ kd al lk dt, .nam x kd al lk dt ∈ S ∧ Cov al r := by
  simp only [hasB, List.any_eq_true] at h
  obtain ⟨e, he, h⟩ := h
  cases e <;> simp at h
  obtain ⟨rfl, h⟩ := h; exact ⟨_, _, _, _, he, h⟩
def okB (S : Tbl) (x : Var) (p : Path) (m : Mode) : Bool := hasB S x (p, m) && S.all fun e => e.lks.all fun l => decide (l.1 = x → ¬ Clash (p, m) l.2)
theorem okB_ok {S x p m} (h : okB S x p m = true) : Ok S x p m := by
  simp only [okB, Bool.and_eq_true, List.all_eq_true, decide_eq_true_eq] at h
  exact ⟨hasB_ok h.1, h.2⟩
def okAB (S : Tbl) : List Arg → Bool
  | [] => true
  | a :: as => okB S a.y a.p a.m && (as.all fun b => decide (a.y = b.y → ¬ Clash (a.p, a.m) (b.p, b.m))) && okAB S as
theorem okAB_ok {S} : ∀ {as}, okAB S as = true → OkArgs S as
  | [], _ => trivial
  | a :: as, h => by
    simp only [okAB, Bool.and_eq_true, List.all_eq_true, decide_eq_true_eq] at h
    exact ⟨okB_ok h.1.1, h.1.2, okAB_ok h.2⟩
def wfB (S : Tbl) : Bool := S.all fun e => e.lks.all fun l => hasB S l.1 l.2
theorem wfB_ok {S} (h : wfB S = true) : Wf S := by
  simp only [wfB, List.all_eq_true] at h; exact fun e he l hl => hasB_ok (h e he l hl)
def pkB (S : Tbl) : Bool := S.all fun e => match e with | .scp _ => false | .dm _ => false | _ => true
theorem pkB_ok {S} (h : pkB S = true) : Parkable S := by
  simp only [pkB, List.all_eq_true] at h; intro e he; have := h e he; cases e <;> simp_all
def names : Tbl → List Var := List.filterMap fun e => match e with | .nam x .. => some x | _ => none
theorem names_ok {S : Tbl} (h : (names S).Nodup) : S.Pairwise (fun a b => ∀ x, a.isNam x = true → b.isNam x = false) := by
  induction S with
  | nil => exact .nil
  | cons e S ih =>
    unfold names at *; rw [List.filterMap_cons] at h
    cases e with
    | nam x =>
      simp only [List.nodup_cons, List.mem_filterMap, not_exists, not_and] at h
      refine List.pairwise_cons.2 ⟨fun e he y hy => ?_, ih h.2⟩
      have := h.1 e he
      cases e <;> simp_all [SEnt.isNam]
      rintro rfl; exact this rfl
    | _ => exact List.pairwise_cons.2 ⟨fun e he y hy => (by cases hy), ih h⟩

/-- find the owner `y`; its class -/
def giveE (y : Var) : SEnt → Option (Option Nat)
  | .nam x .own _ _ dt => if y = x then some dt else none
  | _ => none
def giveB (S : Tbl) (y : Var) : Option (Option Nat) := S.findSome? (giveE y)
theorem giveB_ok {S y dt} (h : giveB S y = some dt) : ∃ al lk, .nam y .own al lk dt ∈ S := by
  obtain ⟨e, he, h⟩ := List.exists_of_findSome?_eq_some h
  unfold giveE at h; split at h
  · split at h
    · rename_i e; subst e; cases h; exact ⟨_, _, he⟩
    · cases h
  · cases h
def sgB (S : Tbl) : Option (Var × Var) → Option (Tbl × Option (Var × Option Nat))
  | none => some (S, none)
  | some (a, y) => if NoLock y S then (giveB S y).map fun dt => (rm y S, some (a, dt)) else none
theorem sgB_ok {S gv S' ow} (h : sgB S gv = some (S', ow)) : SGive S gv S' ow := by
  cases gv with
  | none => cases h; exact .no
  | some q =>
    obtain ⟨a, y⟩ := q; simp only [sgB] at h; split at h
    · simp only [Option.map_eq_some_iff, Prod.mk.injEq] at h
      obtain ⟨dt, h1, rfl, rfl⟩ := h
      obtain ⟨al, lk, h2⟩ := giveB_ok h1
      exact .yes h2 (by assumption)
    · cases h
def findE (y : Var) : SEnt → Option (Kind × Option Nat)
  | .nam x kd _ _ dt => if y = x then some (kd, dt) else none
  | _ => none
def findB (S : Tbl) (y : Var) : Option (Kind × Option Nat) := S.findSome? (findE y)
theorem findB_ok {S y kd dt} (h : findB S y = some (kd, dt)) : ∃ al lk, .nam y kd al lk dt ∈ S := by
  obtain ⟨e, he, h⟩ := List.exists_of_findSome?_eq_some h
  unfold findE at h; split at h
  · split at h
    · rename_i e; subst e; cases h; exact ⟨_, _, he⟩
    · cases h
  · cases h

def isGo : SSig → Bool | .go => true | _ => false
def jb (P : Prog) : Nat → Ctx → SCur → Tbl → Bool
  | 0, _, _, _ => false
  | n + 1, cx, .run s, S => match s with
    | .done => jb P n cx (.sg .go) S
    | .acc m x p k => okB S x p m && jb P n cx (.run k) S
    | .own x dt k => decide (Fresh x S) && jb P n cx (.run k) (ownE x dt :: S)
    | .mv y x k => match sgB S (some (0, x)) with
      | some (S', some (_, dt)) => decide (Fresh y S') && jb P n cx (.run k) (ownE y dt :: S')
      | _ => false
    | .bor x m y p dt k => decide (Fresh x S) && okB S y p m && jb P n cx (.run k) (.nam x .bor [([], m)] [(y, (p, m))] dt :: S)
    | .call x f args gv k => match P.sg f, sgB S gv with
      | some G, some (S', ow) => decide (ow = G.ow) && decide (Fresh x S') && okAB S' args && decide (args.map (fun A => (A.a, A.m)) = G.ps) &&
          jb P n cx (.run k) (.nam x .call [([], G.rm)] (clLk G.cl args) none :: S') && jb P n cx (.sg .err) S' && jb P n cx (.sg .can) S'
      | _, _ => false
    | .drop x k => match findB S x with
      | some (kd, none) => decide (kd ≠ .par) && decide (NoLock x S) && jb P n cx (.run k) (rm x S) && jb P n cx (.sg .err) (rm x S)
      | some (kd, some c) => decide (kd ≠ .par) && decide (NoLock x S) && jb P n cx (.run (P.dtor c x)) (.dm (.run (.drop x k)) :: S.map (SEnt.dis x))
      | none => false
    | .dfr d k => jb P n cx (.run k) (.dfr d :: S)
    | .block b k => jb P n cx (.run b) (.blk k :: S)
    | .tr b h k => jb P n cx (.run b) (.tr h k :: S)
    | .throw _ => jb P n cx (.sg .err) S
    | .br a b k => jb P n cx (.run a) (.blk k :: S) && jb P n cx (.run b) (.blk k :: S)
    | .loop _ _ => false
    | .loan y p => match cx with
      | .fn cl m => okB S y p m && pkB S && wfB (S.filterMap (parkE cl)) && hasB (S.filterMap (parkE cl)) y (p, m) && jb P n .top (.sg .go) (S.filterMap (parkE cl))
      | .top => false
    | .scope b k => jb P n cx (.run b) (.scp [] :: .blk k :: S)
    | .spawn args gv b k => match sgB S gv with
      | some (S', ow) => match sadd (argLk args) S' with
        | some S'' => okAB S' args && decide (names (entry ow (args.map fun A => (A.a, A.m)))).Nodup && jb P n cx (.run k) S'' &&
            jb P n .top (.run b) (entry ow (args.map fun A => (A.a, A.m)))
        | none => false
      | none => false
    | .detach gv b k => match sgB S gv with
      | some (S', ow) => jb P n cx (.run k) S' && jb P n .top (.run b) (entry ow [])
      | none => false
    | .chk k => jb P n cx (.run k) S && jb P n cx (.sg .err) S && jb P n cx (.sg .can) S
  | n + 1, cx, .sg σ, S => match S with
    | [] => match cx with | .top => true | .fn _ _ => !isGo σ
    | .nam x kd al lk none :: S => decide (NoLock x (.nam x kd al lk none :: S)) && jb P n cx (.sg σ) S && jb P n cx (.sg σ.cmb) S
    | .nam x kd al lk (some c) :: S => decide (NoLock x (.nam x kd al lk (some c) :: S)) && jb P n cx (.run (P.dtor c x)) (.dm (.sig σ) :: .nam x kd al lk none :: S)
    | .dfr d :: S => jb P n cx (.run d) (.dm (.sig σ) :: S)
    | .scp _ :: S => jb P n cx (.sg σ) S && jb P n cx (.sg .err) S && jb P n cx (.sg .can) S
    | .blk k :: S => match σ with | .go => jb P n cx (.run k) S | σ => jb P n cx (.sg σ) S
    | .tr h k :: S => match σ with | .go => jb P n cx (.run k) S | .err => jb P n cx (.run h) (.blk k :: S) | .can => jb P n cx (.sg .can) S
    | .dm r :: S => match σ with | .go => jb P n cx r.out S | .err => jb P n cx r.bad S | .can => true

theorem jb_sound {P : Prog} : ∀ {n cx c S}, jb P n cx c S = true → J0 P cx c S := by
  intro n; induction n with
  | zero => intro cx c S h; cases h
  | succ n ih =>
    intro cx c S h
    cases c with
    | run s =>
      cases s <;> simp only [jb, Bool.and_eq_true, decide_eq_true_eq] at h
      case done => exact .done (ih h)
      case acc => exact .acc (okB_ok h.1) (ih h.2)
      case own => exact .own h.1 (ih h.2)
      case mv =>
        split at h
        · rename_i e; simp only [Bool.and_eq_true, decide_eq_true_eq] at h
          have := sgB_ok e
          cases this; exact .mv (a := 0) (.yes (by assumption) (by assumption)) h.1 (ih h.2)
        · cases h
      case bor => exact .bor h.1.1 (okB_ok h.1.2) (ih h.2)
      case call =>
        split at h
        · rename_i e e'; simp only [Bool.and_eq_true, decide_eq_true_eq] at h
          obtain ⟨⟨⟨⟨⟨⟨rfl, b⟩, c⟩, d⟩, e1⟩, e2⟩, e3⟩ := h
          exact .call e (sgB_ok e') b (okAB_ok c) d (ih e1) (ih e2) (ih e3)
        · cases h
      case drop =>
        split at h <;> (try simp only [Bool.and_eq_true, decide_eq_true_eq] at h)
        · rename_i e; obtain ⟨_, _, a⟩ := findB_ok e; exact .drop a h.1.1.1 h.1.1.2 (ih h.1.2) fun _ => ih h.2
        · rename_i e; obtain ⟨_, _, a⟩ := findB_ok e; exact .dropB a h.1.1 h.1.2 (ih h.2)
        · cases h
      case dfr => exact .dfr (ih h)
      case block => exact .block (ih h)
      case tr => exact .tr (ih h)
      case throw => exact .throw (ih h)
      case br => exact .br (ih h.1) (ih h.2)
      case loop => cases h
      case loan =>
        split at h
        · simp only [Bool.and_eq_true] at h
          exact .loan (okB_ok h.1.1.1.1) (pkB_ok h.1.1.1.2) (wfB_ok h.1.1.2) (hasB_ok h.1.2) (ih h.2)
        · cases h
      case scope => exact .scope (ih h)
      case spawn =>
        split at h
        · split at h
          · rename_i e _ _ e'; simp only [Bool.and_eq_true, decide_eq_true_eq] at h
            exact .spawn (sgB_ok e) (okAB_ok h.1.1.1) e' (names_ok h.1.1.2) (ih h.1.2) (ih h.2)
          · cases h
        · cases h
      case detach =>
        split at h
        · rename_i e; simp only [Bool.and_eq_true] at h; exact .detach (sgB_ok e) (ih h.1) (ih h.2)
        · cases h
      case chk => exact .chk (ih h.1.1) (ih h.1.2) (ih h.2)
    | sg σ =>
      cases S with
      | nil =>
        cases cx with
        | top => exact .nil (by simp)
        | fn => refine .nil fun _ _ _ e => ?_; subst e; simp [jb, isGo] at h
      | cons e S =>
        cases e with
        | nam x kd al lk dt =>
          cases dt <;> simp only [jb, Bool.and_eq_true, decide_eq_true_eq] at h
          · exact .nam h.1.1 (ih h.1.2) fun _ => ih h.2
          · exact .namB h.1 (ih h.2)
        | dfr d => simp only [jb] at h; exact .dfrR (ih h)
        | scp lk => simp only [jb, Bool.and_eq_true] at h; exact .scp (ih h.1.1) (fun _ => ih h.1.2) fun _ => ih h.2
        | blk k => cases σ <;> simp only [jb] at h; exact .blkGo (ih h); exact .blkUp (by simp) (ih h); exact .blkUp (by simp) (ih h)
        | tr h' k => cases σ <;> simp only [jb] at h; exact .trGo (ih h); exact .trErr (ih h); exact .trCan (ih h)
        | dm r => cases σ <;> simp only [jb] at h; exact .dmGo (ih h); exact .dmErr (ih h); exact .dmCan

/-- check the functions `0 .. k-1` and the main program -/
def fnB (P : Prog) (n f : Nat) : Bool := match P.sg f with
  | none => true
  | some G => decide (names (entry G.ow G.ps)).Nodup && (G.cl.all fun c => G.ps.all fun q => decide (q.1 = c.1 → MLe c.2.2 q.2)) &&
      jb P n (.fn G.cl G.rm) (.run (P.body f)) (entry G.ow G.ps)
theorem accepted {P : Prog} {main : Stmt} (n k : Nat) (hk : ∀ f, k ≤ f → P.sg f = none) (h1 : (List.range k).all (fnB P n) = true)
    (h2 : jb P n .top (.run main) [] = true) : WfProg P main := by
  refine ⟨fun f G hG => ?_, jb_sound h2⟩
  have hf : f < k := by
    rcases Nat.lt_or_ge f k with h | h
    · exact h
    · rw [hk f h] at hG; cases hG
  have := List.all_eq_true.1 h1 f (List.mem_range.2 hf)
  simp only [fnB, hG, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true] at this
  exact ⟨names_ok this.1.1, this.1.2, jb_sound this.2⟩

/-! ### The machine as a program: the frame `f` takes a step, `ch` picks one where there is a choice -/

def isCanc (st : State) (F : Frame) : Bool := !F.sh && F.ents.all (fun e => !e.isDm) && (match st.fr F.tid with | some R => R.cf | none => false)
theorem isCanc_iff (st F) : isCanc st F = true ↔ Canc st F := by
  simp only [isCanc, Canc, NoDm, Bool.and_eq_true, Bool.not_eq_true', List.all_eq_true]
  constructor
  · rintro ⟨⟨a, b⟩, c⟩
    refine ⟨a, b, ?_⟩; split at c
    · exact ⟨_, by assumption, c⟩
    · cases c
  · rintro ⟨a, b, R, c, d⟩; rw [c]; exact ⟨⟨a, b⟩, d⟩

def lstp (pol : Pol) (cz : Bool) (ch : Nat) : RCur → List REnt → Option (RCur × List REnt)
  | .run .done, es => some (.sg .go, es)
  | .run (.acc _ _ _ k), es => some (.run k, es)
  | .run (.block b k), es => some (.run b, .blk k :: es)
  | .run (.tr b h k), es => some (.run b, .tr h k :: es)
  | .run (.throw e), es => some (.sg (.err [e]), es)
  | .run (.br a b k), es => some (if ch = 0 then .run a else .run b, .blk k :: es)
  | .run (.loop b k), es => if ch = 0 then some (.run k, es) else some (.run b, .blk (.loop b k) :: es)
  | .run (.chk k), es => if cz then some (.sg (.can []), es) else if ch = 0 then some (.run k, es) else some (.sg (.err [ch]), es)
  | .sg .go, .blk k :: es => some (.run k, es)
  | .sg σ, .blk k :: es => some (.sg σ, es)
  | .sg .go, .tr h k :: es => some (.run k, es)
  | .sg (.err l), .tr h k :: es => some (.run h, .blk k :: es)
  | .sg (.can l), .tr h k :: es => some (.sg (.can l), es)
  | .sg .go, .dm r :: es => r.out.map fun c => (c, es)
  | .sg (.err l), .dm r :: es => some (r.bad pol l, es)
  | _, _ => none
theorem lstp_ok {pol st F ch c es c' es'} (h : lstp pol (isCanc st F) ch c es = some (c', es')) : LStep pol (Canc st F) c es c' es' := by
  unfold lstp at h
  split at h <;> (try (simp only [Option.some.injEq, Prod.mk.injEq] at h; obtain ⟨rfl, rfl⟩ := h))
  case h_6 => split; exact .brl; exact .brr
  case h_7 => split at h <;> cases h; exact .loopx; exact .loopi
  case h_8 =>
    split at h
    · cases h; exact .chkCan ((isCanc_iff st F).1 (by assumption))
    · have hz : ¬ Canc st F := fun q => by rename_i hn; exact hn ((isCanc_iff st F).2 q)
      split at h <;> cases h
      · exact .chkOk hz
      · exact .chkErr _ hz
  case h_10 => rename_i σ k es hn; exact .blkUp fun e => by subst e; exact hn rfl
  case h_14 => simp only [Option.map_eq_some_iff, Prod.mk.injEq] at h; obtain ⟨a, b, rfl, rfl⟩ := h; exact .dmGo b
  all_goals first | cases h | constructor

def findR (es : List REnt) (x : Var) : Option REnt := es.find? fun e => e.isNam x
theorem findR_ok {es x y kd al lk dt id pk} (h : findR es x = some (.nam y kd al lk dt id pk)) : .nam x kd al lk dt id pk ∈ es := by
  have a := List.mem_of_find?_eq_some h
  have b := List.find?_some h
  simp only [REnt.isNam, beq_iff_eq] at b; subst b; exact a

/-- the name `x` ends -/
def endS (P : Prog) (st : State) (f : Nat) (F : Frame) (x : Var) (r : RRet) : Option State :=
  match findR F.ents x with
  | some (.nam _ kd al lk (some (v, c)) id pk) => some { st with
        fr := upd st.fr f (some { F with cur := .run (P.dtor c x), ents := .dm (r.again x) :: F.ents.map (REnt.dis x) }), dead := v :: st.dead }
  | some (.nam _ kd al lk none id none) => if kd = .par then none else r.out.map fun c => relF st f F x id c
  | some (.nam _ kd al lk none id (some h)) => match st.fr h with
    | some H => match H.cur with
      | .parked _ => some (setF (relF st f F x id (.wait h r lk)) h { H with cur := .sg .go })
      | _ => none
    | none => none
  | _ => none
theorem endS_ok {P pol st f F x r st'} (hF : st.fr f = some F) (he : Ends F.cur F.ents x r) (h : endS P st f F x r = some st') : Step P pol st st' := by
  unfold endS at h; split at h
  · rename_i e; cases h; exact .endB hF he (findR_ok e)
  · rename_i e; split at h
    · cases h
    · simp only [Option.map_eq_some_iff] at h; obtain ⟨c, a, rfl⟩ := h; exact .endN hF he (findR_ok e) (by assumption) a
  · rename_i e; split at h
    · split at h
      · cases h; exact .endC hF he (findR_ok e) (by assumption) (by assumption)
      · cases h
    · cases h
  · cases h

def giveS (st : State) (f : Nat) (F : Frame) : Option (Var × Var) → Option (State × Frame × Option (Var × Option (Nat × Nat)))
  | none => some (st, F, none)
  | some (a, y) => match findR F.ents y with
    | some (.nam _ .own al lk dt id pk) => some (relF st f F y id F.cur, { F with ents := rrm y F.ents }, some (a, dt))
    | _ => none
theorem giveS_ok {st f F gv st₁ F₁ og} (h : giveS st f F gv = some (st₁, F₁, og)) : RGive st f F gv st₁ F₁ og := by
  unfold giveS at h; split at h
  · cases h; exact .no
  · split at h
    · rename_i e; cases h; exact .yes (findR_ok e)
    · cases h

/-- one step of the frame `f`, for building examples. It doesn't cover every `Step`: leaving a scope and
    starting a background task give `none`. The theorems are about `Step`. -/
def stp (P : Prog) (pol : Pol) (f ch : Nat) (st : State) : Option State :=
  match st.fr f with
  | none => none
  | some F => match F.cur with
    | .run (.own x none k) => some (ownF st f F x none (.run k))
    | .run (.own x (some c) k) => some { ownF st f F x (some (st.nx, c)) (.run k) with made := st.nx :: st.made }
    | .run (.mv y x k) => match giveS st f F (some (0, x)) with
      | some (st₁, F₁, some (a, dt)) => some (ownF st₁ f F₁ y dt (.run k))
      | _ => none
    | .run (.bor x m y p dt k) => match look F.ents y with
      | none => none
      | some iy => match st.tab iy with
        | none => none
        | some ny => some { st with
            fr := upd st.fr f (some { F with cur := .run k, ents := .nam x .bor [([], m)] [(y, (p, m))] (dt.map (st.nx, ·)) st.nx none :: F.ents })
            tab := upd st.tab st.nx (some (kid iy ny p m f x (f :: F.anc))), nx := st.nx + 1
            made := if dt.isSome then st.nx :: st.made else st.made }
    | .run (.call x φ args gv k) => match P.sg φ, giveS st f F gv with
      | some G, some (st₁, F₁, og) =>
        let H : Frame := { cur := .run (P.body φ), ents := rpents (st₁.nx + 1) args, cx := .fn G.cl G.rm, up := .call f, anc := f :: F.anc, tid := F.tid, cf := false,
                           sh := F.sh || F.ents.any REnt.isDm, pids := pidsOf (st₁.nx + 1) args }
        some (hand (launch st₁ f F₁.ents { F₁ with cur := .wait st₁.nx (.bind x G.rm (clLk G.cl args) k) (argLk args) } args (st₁.nx :: f :: F.anc) H) st₁.nx H og)
      | _, _ => none
    | .run (.loan y p) => match F.cx, F.up with
      | .fn cl m, .call g => match st.fr g with
        | none => none
        | some G => match G.cur with
          | .wait f' (.bind x m' lk' k) lk => if f' = f ∧ m' = m then match look F.ents y with
              | none => none
              | some iy => match st.tab iy with
                | none => none
                | some ny => some { st with
                    fr := upd (upd st.fr f (some { F with cur := .parked [(y, (p, m))], ents := F.ents.filterMap (rparkE cl), cx := .top, sh := true }))
                            g (some { G with cur := .run k, ents := .nam x .call [([], m)] lk' none st.nx (some f) :: G.ents })
                    tab := upd (shrink st F.pids cl) st.nx (some (kid iy ny p m g x (g :: G.anc)))
                    nx := st.nx + 1 } else none
          | _ => none
      | _, _ => none
    | .run (.dfr d k) => some { st with fr := upd st.fr f (some { F with cur := .run k, ents := .dfr st.nx d :: F.ents }), nx := st.nx + 1, reg := (st.nx, f) :: st.reg }
    | .run (.drop x k) => endS P st f F x (.run k)
    | .run (.scope b k) => some { st with fr := upd st.fr f (some { F with cur := .run b, ents := .scp st.nx [] [] false :: .blk k :: F.ents }), nx := st.nx + 1 }
    | .run (.spawn args gv b k) => match giveS st f F gv with
      | none => none
      | some (st₁, F₁, og) => match radd (argLk args) (pidsOf (st₁.nx + 1) args) F₁.ents with
        | none => none
        | some (s, es) =>
          let H : Frame := { cur := .run b, ents := rpents (st₁.nx + 1) args, cx := .top, up := .task f s, anc := s :: f :: F.anc, tid := st₁.nx, cf := false, sh := false, pids := [] }
          some (hand (launch st₁ f F₁.ents { F₁ with cur := .run k, ents := es } args (s :: f :: F.anc) H) st₁.nx H og)
    | .sg σ => match F.ents with
      | .nam x .par al lk dt id pk :: es => some (setF st f { F with ents := es })
      | .nam x kd al lk dt id pk :: es => if kd = .par then none else endS P st f F x (.sig σ)
      | .dfr i d :: es => some { st with fr := upd st.fr f (some { F with cur := .run d, ents := .dm (.sig σ) :: es }), ran := i :: st.ran }
      | .scp s lk ids false :: es => if σ = .go then none else some { st with fr := upd (cancelKids st f s) f (some { F with ents := .scp s lk ids true :: es }) }
      | [] => match F.up with
        | .call g => match st.fr g with
          | none => none
          | some G => match G.cur with
            | .wait f' r lk => if f' = f then (resume pol r σ).map fun c =>
                { st with fr := upd (upd st.fr f none) g (some { G with cur := c }), tab := fun z => if z ∈ F.pids then none else st.tab z } else none
            | _ => none
        | _ => some { st with fr := upd st.fr f none }
      | _ => (lstp pol (isCanc st F) ch F.cur F.ents).map fun q => setF st f { F with cur := q.1, ents := q.2 }
    | _ => (lstp pol (isCanc st F) ch F.cur F.ents).map fun q => setF st f { F with cur := q.1, ents := q.2 }

theorem stp_ok {P pol f ch st st'} (h : stp P pol f ch st = some st') : Step P pol st st' := by
  unfold stp at h
  split at h
  · cases h
  rename_i F hF
  have loc : ∀ {st'}, (lstp pol (isCanc st F) ch F.cur F.ents).map (fun q => setF st f { F with cur := q.1, ents := q.2 }) = some st' → Step P pol st st' := by
    intro st' h; simp only [Option.map_eq_some_iff] at h; obtain ⟨⟨c, es⟩, a, rfl⟩ := h; exact .loc hF (lstp_ok a)
  split at h
  · cases h; exact .own hF (by assumption)
  · cases h; exact .ownB hF (by assumption)
  · split at h
    · rename_i e; cases h; exact .mv hF (by assumption) (by have := giveS_ok e; cases this; exact .yes (a := 0) (by assumption))
    · cases h
  · split at h
    · cases h
    · split at h
      · cases h
      · cases h; exact .bor hF (by assumption) (by assumption) (by assumption)
  · split at h
    · rename_i e; cases h; exact .call hF (by assumption) (by assumption) (giveS_ok e) rfl
    · cases h
  · split at h
    · split at h
      · cases h
      · split at h
        · split at h
          · rename_i q; obtain ⟨rfl, rfl⟩ := q
            split at h
            · cases h
            · split at h
              · cases h
              · cases h; exact .loan hF (by assumption) (by assumption) (by assumption) (by assumption) (by assumption) (by assumption) (by assumption)
          · cases h
        · cases h
    · cases h
  · cases h; exact .dfr hF (by assumption)
  · rename_i e; exact endS_ok hF (by rw [e]; exact .drop) h
  · cases h; exact .scope hF (by assumption)
  · split at h
    · cases h
    · rename_i e; split at h
      · cases h
      · cases h; exact .spawn hF (by assumption) (giveS_ok e) (by assumption) rfl
  · rename_i σ hc
    split at h
    · cases h; exact .endP hF hc (by assumption)
    · rename_i e; split at h
      · cases h
      · exact endS_ok hF (by rw [hc, e]; exact .pop (by assumption)) h
    · cases h; exact .dfrR hF hc (by assumption)
    · split at h
      · cases h
      · cases h; exact .cancel hF hc (by assumption) (by assumption)
    · rename_i e
      split at h
      · split at h
        · cases h
        · split at h
          · split at h
            · rename_i q; subst q
              simp only [Option.map_eq_some_iff] at h; obtain ⟨c, a, rfl⟩ := h
              exact .ret hF hc e (by assumption) (by assumption) (by assumption) a
            · cases h
          · cases h
      · rename_i hn; cases h; exact .fin hF hc e hn
    · exact loc h
  · exact loc h

def runS (P : Prog) (pol : Pol) : List (Nat × Nat) → State → Option State
  | [], st => some st
  | (f, ch) :: as, st => (stp P pol f ch st).bind (runS P pol as)
theorem runS_ok {P pol} : ∀ {as st st'}, runS P pol as st = some st' → Steps P pol st st'
  | [], st, st', h => by cases h; exact .refl
  | (f, ch) :: as, st, st', h => by
    simp only [runS, Option.bind_eq_some_iff] at h; obtain ⟨a, b, c⟩ := h; exact .head (stp_ok b) (runS_ok c)
/-- the frame `f` takes `n` steps -/
abbrev go (f n : Nat) : List (Nat × Nat) := List.replicate n (f, 0)
theorem Steps.trans {P pol a b c} (h : Steps P pol a b) (h' : Steps P pol b c) : Steps P pol a c := by
  induction h with
  | refl => exact h'
  | head a _ ih => exact .head a (ih h')

/-! ## 17. Examples: the theorems are not about nothing

  Names: `1` is `foo` in the caller, `2` the borrow a call returns, `3` the parameter. Fields: `0` is `items`, `7` is `open`. -/

/-- the design's policy: the new error goes on, and the old one is attached to it as its cause -/
def newestGoesOn : Pol := fun old new => new ++ old

/-- run a list of moves and look at the state -/
theorem runs {P pol a} (as) (h : (runS P pol as a).isSome = true) {Q : State → Prop} (q : Q ((runS P pol as a).get h)) : ∃ st, Steps P pol a st ∧ Q st :=
  ⟨_, runS_ok (Option.some_get h).symm, q⟩

/-- the state after a list of moves -/
def after (P : Prog) (pol : Pol) (as : List (Nat × Nat)) (a : State) : State := (runS P pol as a).getD a
theorem after_ok {P pol as a} (h : (runS P pol as a).isSome = true) : Steps P pol a (after P pol as a) := by
  unfold after; obtain ⟨b, e⟩ := Option.isSome_iff_exists.1 h; rw [e]; exact runS_ok e

def noDtor : Nat → Var → Stmt := fun _ _ => .done
def one (G : Sig) : Nat → Option Sig := fun f => if f = 0 then some G else none
theorem one_end {G} : ∀ f, 1 ≤ f → one G f = none := fun f h => by simp only [one]; rw [if_neg]; omega

/-- What goes wrong in a rejected program: while the cleanup of the call `g` waits, `foo` is used outside the loan, and later that cleanup
    uses the same place, and one of the two changes it. An accepted program never gets there (`waiting_cleanup_is_undisturbed`). -/
def Disturbed (P : Prog) (pol : Pol) (main : Stmt) : Prop :=
  ∃ st₀ st₁ g G lk f z n o q m z' n' q' m', Reach P pol main st₀ ∧ Steps P pol st₀ st₁ ∧ st₀.fr g = some G ∧ G.cur = .parked lk ∧
    Touch st₀ f z n o q m ∧ Outside st₀ g z n ∧ Touch st₁ g z' n' o q' m' ∧ Clash (q, m) (q', m')
theorem Disturbed.rejected {P pol main} (h : Disturbed P pol main) : ¬ WfProg P main := by
  rintro wf
  obtain ⟨st₀, st₁, g, G, lk, f, z, n, o, q, m, z', n', q', m', h1, h2, h3, h4, h5, h6, h7, h8⟩ := h
  obtain ⟨J, _, _, _, hJ, _⟩ := h7.ex
  exact waiting_cleanup_is_undisturbed wf h1 h3 h4 h5 h6 h2 hJ (.inl rfl) h7 h8
/-- two frames that can both go on use the same place, and one of the two changes it -/
def Race (P : Prog) (pol : Pol) (main : Stmt) : Prop :=
  ∃ st f g z z' n n' o q q' m m', Reach P pol main st ∧ f ≠ g ∧ Touch st f z n o q m ∧ Touch st g z' n' o q' m' ∧ Clash (q, m) (q', m')
theorem Race.rejected {P pol main} (h : Race P pol main) : ¬ WfProg P main := by
  rintro wf
  obtain ⟨st, f, g, z, z', n, n', o, q, q', m, m', h1, h2, h3, h4, h5⟩ := h
  exact no_race wf h1 h2 h3 h4 h5

/-- a use of an owner that nothing was borrowed for is outside every call -/
theorem outside_owner {st g z n} (hz : st.tab z = some n) (hc : n.ch = []) (hf : g ∉ n.fs) : Outside st g z n := by
  intro y ny h hy
  rw [hc] at h; rcases h with rfl | h
  · rw [hz] at hy; cases hy; exact hf
  · cases h

namespace Ex1
/-- `function open(mut f) loans { mut f } { defer { f.open = false; throw 9 } loan f.items }` -/
def P : Prog := { sg := one { ps := [(3, .mut)], ow := none, cl := [(3, ([], .mut))], rm := .mut }
                  body := fun _ => .dfr (.acc .mut 3 [7] (.throw 9)) (.loan 3 [0]), dtor := noDtor }
/-- `own foo = ..;  { borrow mut c = open(mut foo);  c.push(..); } catch { print(foo.open); }` -/
def main : Stmt := .own 1 none (.tr (.call 2 0 [⟨3, 1, [], .mut⟩] none (.acc .mut 2 [] .done)) (.acc .shr 1 [7] .done) .done)

/-- **Accepted**, with a `defer` that waits for the caller and then throws. -/
theorem ok : WfProg P main := accepted 40 1 one_end rfl rfl
/-- The cleanup waits while the caller uses the loan. -/
theorem waits (pol) : ∃ st, Reach P pol main st ∧ ∃ F G lk k, st.fr 0 = some F ∧ F.cur = .run (.acc .mut 2 [] k) ∧
    st.fr 2 = some G ∧ G.cur = .parked lk ∧ K st 2 = [(4, true)] ∧ st.ran = [] :=
  runs (go 0 3 ++ go 2 2) rfl ⟨_, _, _, _, rfl, rfl, rfl, rfl, rfl, rfl⟩
/-- The error of the cleanup surfaces where the borrow ends, and the block around the borrow catches it: the `defer` has run, the loan is
    over, and the caller is in its `catch`, about to look at `foo.open`. -/
theorem caught (pol) : ∃ st, Reach P pol main st ∧ ∃ F, st.fr 0 = some F ∧ F.cur = .run (.acc .shr 1 [7] .done) ∧ st.fr 2 = none ∧ st.ran = [4] :=
  runs (go 0 3 ++ go 2 2 ++ go 0 3 ++ go 2 6 ++ go 0 1) rfl ⟨_, rfl, rfl, rfl, rfl⟩
end Ex1

namespace Ex2
/-- As before, but the clause is `loans { mut f.items }`: it hides that cleanup changes `f.open`. -/
def P : Prog := { sg := one { ps := [(3, .mut)], ow := none, cl := [(3, ([0], .mut))], rm := .mut }
                  body := fun _ => .dfr (.acc .mut 3 [7] .done) (.loan 3 [0]), dtor := noDtor }
/-- `own foo = ..;  borrow mut c = open(mut foo);  print(foo.open);  c.push(..);` -/
def main : Stmt := .own 1 none (.call 2 0 [⟨3, 1, [], .mut⟩] none (.acc .shr 1 [7] (.acc .mut 2 [] .done)))
/-- **It really goes wrong**: the caller reads `foo.open` while the cleanup that changes it waits. -/
theorem bad (pol) : Disturbed P pol main :=
  ⟨after P pol (go 0 2 ++ go 2 2) (init main), after P pol (go 0 4 ++ go 2 1) (after P pol (go 0 2 ++ go 2 2) (init main)), 2, _, _, 0, 1, _, 1, [7], .shr, 3, _, [7], .mut,
    after_ok rfl, after_ok rfl, rfl, rfl, ⟨_, _, 1, [7], rfl, rfl, .acc, rfl, rfl, rfl, rfl⟩, outside_owner (n := _) rfl rfl (by decide),
    ⟨_, _, 3, [7], rfl, rfl, .acc, rfl, rfl, rfl, rfl⟩, by decide⟩
/-- so the rule can't accept it, and it doesn't -/
theorem rejected : ¬ WfProg P main := (bad newestGoesOn).rejected
end Ex2

namespace Ex3
/-- `function g(mut f) loans { mut f } { defer { f.items.push(..); } loan f.items }` -/
def P : Prog := { sg := one { ps := [(3, .mut)], ow := none, cl := [(3, ([], .mut))], rm := .mut }
                  body := fun _ => .dfr (.acc .mut 3 [0] .done) (.loan 3 [0]), dtor := noDtor }
/-- `own foo = ..;  borrow mut c = g(mut foo);  defer { print(foo.items); }  log("may throw");  drop c;`
    Looking only at the normal end, this is fine: `c` is dropped before the `defer` runs. -/
def main : Stmt := .own 1 none (.call 2 0 [⟨3, 1, [], .mut⟩] none (.dfr (.acc .shr 1 [0] .done) (.chk (.drop 2 .done))))
/-- **If `log` throws, it goes wrong**: the `defer` reads `foo.items` while the cleanup that changes it waits. -/
theorem bad (pol) : Disturbed P pol main :=
  ⟨after P pol (go 0 2 ++ go 2 2 ++ go 0 1 ++ [(0, 1)] ++ go 0 1) (init main),
    after P pol (go 0 4 ++ go 2 1) (after P pol (go 0 2 ++ go 2 2 ++ go 0 1 ++ [(0, 1)] ++ go 0 1) (init main)), 2, _, _, 0, 1, _, 1, [0], .shr, 3, _, [0], .mut,
    after_ok rfl, after_ok rfl, rfl, rfl, ⟨_, _, 1, [0], rfl, rfl, .acc, rfl, rfl, rfl, rfl⟩, outside_owner (n := _) rfl rfl (by decide),
    ⟨_, _, 3, [0], rfl, rfl, .acc, rfl, rfl, rfl, rfl⟩, by decide⟩
theorem rejected : ¬ WfProg P main := (bad newestGoesOn).rejected
end Ex3

namespace Ex4
/-- `class View { borrow mut h: Flag;  function drop(self) { h.set(false); } }`
    `function f(mut file) loans { mut file.items } { borrow v = View { h: mut file.open };  loan file.items }`
    The clause doesn't count the drop body of the view that is waiting. -/
def P : Prog := { sg := one { ps := [(3, .mut)], ow := none, cl := [(3, ([0], .mut))], rm := .mut }
                  body := fun _ => .bor 5 .mut 3 [7] (some 0) (.loan 3 [0]), dtor := fun _ x => .acc .mut x [] .done }
/-- `own foo = ..;  borrow mut c = f(mut foo);  print(foo.open);` -/
def main : Stmt := .own 1 none (.call 2 0 [⟨3, 1, [], .mut⟩] none (.acc .shr 1 [7] .done))
/-- **So the clause must count it, as it counts a `defer`**: the caller reads `foo.open`, and the waiting drop body changes it. -/
theorem bad (pol) : Disturbed P pol main :=
  ⟨after P pol (go 0 2 ++ go 2 2) (init main), after P pol (go 0 3 ++ go 2 1) (after P pol (go 0 2 ++ go 2 2) (init main)), 2, _, _, 0, 1, _, 1, [7], .shr, 4, _, [7], .mut,
    after_ok rfl, after_ok rfl, rfl, rfl, ⟨_, _, 1, [7], rfl, rfl, .acc, rfl, rfl, rfl, rfl⟩, outside_owner (n := _) rfl rfl (by decide),
    ⟨_, _, 5, [], rfl, rfl, .acc, rfl, rfl, rfl, rfl⟩, by decide⟩
theorem rejected : ¬ WfProg P main := (bad newestGoesOn).rejected
/-- the same with the honest clause `loans { mut file.items, mut file.open }`, and a caller that stays away from `foo.open` -/
def P' : Prog := { P with sg := one { ps := [(3, .mut)], ow := none, cl := [(3, ([0], .mut)), (3, ([7], .mut))], rm := .mut } }
theorem ok : WfProg P' (.own 1 none (.call 2 0 [⟨3, 1, [], .mut⟩] none (.acc .mut 2 [] .done))) := accepted 40 1 one_end rfl rfl
end Ex4

namespace Ex5
def P : Prog := { sg := fun _ => none, body := fun _ => .done, dtor := noDtor }
/-- `own xs = ..;  scope { defer { xs.push(1); }  spawn { print(xs); };  throw 1; }` -/
def main : Stmt := .own 1 none (.scope (.dfr (.acc .mut 1 [] .done) (.spawn [⟨3, 1, [], .shr⟩] none (.acc .shr 3 [] .done) (.throw 1))) .done)
/-- **"Later borrows and scopes end before the `defer` runs" has a hole.** The scope is older than the `defer`, but the task is newer. The
    `defer` runs before the scope waits for its tasks, so it changes `xs` while the task reads it. -/
theorem bad (pol) : Race P pol main :=
  ⟨after P pol (go 0 6) (init main), 0, 4, 1, 5, _, _, 1, [], [], .mut, .shr, after_ok rfl, by decide,
    ⟨_, _, 1, [], rfl, rfl, .acc, rfl, rfl, rfl, rfl⟩, ⟨_, _, 3, [], rfl, rfl, .acc, rfl, rfl, rfl, rfl⟩, by decide⟩
theorem rejected : ¬ WfProg P main := (bad newestGoesOn).rejected
/-- The short rule has nothing against the table before the `spawn`: the `defer` was valid where it was written ... -/
theorem before : Kept P .top [.dfr (.acc .mut 1 [] .done), .scp [], .blk .done, .nam 1 .own [([], .mut)] [] none] :=
  .dfr (.scope (.blk (.name .nil (by decide)))) fun σ hσ => by cases σ; exact absurd rfl hσ; exact jb_sound (n := 20) rfl; exact jb_sound (n := 20) rfl
/-- ... and no name was given away. But with the task's capture, the way out is not valid any more. So `spawn` must look again
    at the cleanup that waits inside the scope. -/
theorem later : ¬ J0 P .top (.sg .err) [.dfr (.acc .mut 1 [] .done), .scp [(1, ([], .shr))], .blk .done, .nam 1 .own [([], .mut)] [] none] := by
  intro h
  cases h with
  | dfrR h =>
    cases h with
    | hyp h => exact h
    | acc h _ => exact h.2 (.scp [(1, ([], .shr))]) (by simp) (1, ([], .shr)) (by simp [SEnt.lks]) rfl (by decide)
/-- With the `defer` outside the scope it is fine. -/
theorem ok : WfProg P (.own 1 none (.dfr (.acc .mut 1 [] .done) (.scope (.spawn [⟨3, 1, [], .shr⟩] none (.acc .shr 3 [] .done) (.throw 1)) .done))) :=
  accepted 40 0 (fun _ _ => rfl) rfl rfl
end Ex5

namespace Ex6
def P : Prog := { sg := fun _ => none, body := fun _ => .done, dtor := fun _ x => .acc .mut x [] .done }
/-- `own a = Car {};  if (..) { own b = own a; }` -/
def main : Stmt := .own 1 (some 0) (.br (.mv 2 1 .done) .done .done)
/-- **Given away on one branch only**: accepted, and on both ways the drop body has run once when the program is over. -/
theorem ok : WfProg P main := accepted 40 0 (fun _ _ => rfl) rfl rfl
theorem given (pol) : ∃ st, Reach P pol main st ∧ st.fr 0 = none ∧ st.made = [1] ∧ st.dead = [1] := runs (go 0 12) rfl ⟨rfl, rfl, rfl⟩
theorem kept (pol) : ∃ st, Reach P pol main st ∧ st.fr 0 = none ∧ st.made = [1] ∧ st.dead = [1] := runs ((0, 0) :: (0, 1) :: go 0 9) rfl ⟨rfl, rfl, rfl⟩
end Ex6

namespace Ex7
def P : Prog := { sg := fun _ => none, body := fun _ => .done, dtor := noDtor }
/-- `own xs = ..;  scope { spawn { defer { print(xs); }  sleep(); };  throw 1; }` -/
def main : Stmt := .own 1 none (.scope (.spawn [⟨3, 1, [], .shr⟩] none (.dfr (.acc .shr 3 [] .done) (.chk .done)) (.throw 1)) .done)
theorem ok : WfProg P main := accepted 40 0 (fun _ _ => rfl) rfl rfl
/-- **Cancelled**: the scope is left by the error, the task is stopped at its `sleep`, and its own `defer` is running while the scope waits. -/
theorem stopping (pol) : ∃ st, Reach P pol main st ∧ ∃ F G k, st.fr 0 = some F ∧ F.ents.head? = some (.scp 2 [(1, ([], .shr))] [4] true) ∧
    st.fr 3 = some G ∧ G.cf = true ∧ G.cur = .run k ∧ G.ents.head? = some (.dm (.sig (.can []))) ∧ st.ran = [5] :=
  runs (go 0 3 ++ go 3 1 ++ go 0 2 ++ go 3 2) rfl ⟨_, _, _, rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩
end Ex7

namespace Ex8
def G : Sig := { ps := [(3, .mut)], ow := none, cl := [(3, ([], .mut))], rm := .mut }
/-- `open` as in the first example but without the `throw`, and
    `function outer(mut f) loans { mut f } { defer { f.open = false; }  borrow mut c = open(mut f);  loan c }` -/
def P : Prog := { sg := fun f => if f = 0 ∨ f = 1 then some G else none, dtor := noDtor
                  body := fun f => if f = 0 then .dfr (.acc .mut 3 [7] .done) (.loan 3 [0]) else .dfr (.acc .mut 3 [7] .done) (.call 4 0 [⟨3, 3, [], .mut⟩] none (.loan 4 [])) }
def main : Stmt := .own 1 none (.call 2 1 [⟨3, 1, [], .mut⟩] none (.acc .mut 2 [] .done))
/-- **A chain**: accepted, and two calls wait while the caller uses the loan. -/
theorem ok : WfProg P main := accepted 60 2 (fun f h => by simp only [P]; rw [if_neg]; omega) rfl rfl
theorem waits (pol) : ∃ st, Reach P pol main st ∧ ∃ F k g₁ g₂ G₁ G₂ l₁ l₂, st.fr 0 = some F ∧ F.cur = .run (.acc .mut 2 [] k) ∧
    st.fr g₁ = some G₁ ∧ G₁.cur = .parked l₁ ∧ st.fr g₂ = some G₂ ∧ G₂.cur = .parked l₂ ∧ g₁ ≠ g₂ ∧ st.reg.length = 2 ∧ st.ran = [] :=
  runs (go 0 2 ++ go 2 2 ++ go 5 2 ++ go 2 1) rfl ⟨_, _, 2, 5, _, _, _, _, rfl, rfl, rfl, rfl, rfl, rfl, by decide, rfl, rfl⟩
end Ex8

/-- The short rule on a real table: `borrow mut c = open(mut foo)` is open, then a `defer` that uses `foo` is not `Kept`-able (`Ex3`), but one that uses only
    another name is. -/
theorem kept_example : Kept Ex5.P .top [.dfr (.acc .shr 6 [] .done), .nam 2 .call [([], .mut)] [(1, ([], .mut))] none, .nam 6 .own [([], .mut)] [] none, .nam 1 .own [([], .mut)] [] none] :=
  .dfr (.name (.name (.name .nil (by decide)) (by decide)) (by decide)) fun σ hσ => by
    cases σ; exact absurd rfl hσ; exact jb_sound (n := 20) rfl; exact jb_sound (n := 20) rfl

end Cleanup

open Cleanup
#print axioms Cleanup.use_is_safe
#print axioms Cleanup.no_race
#print axioms Cleanup.names_alive
#print axioms Cleanup.waiting_cleanup_is_undisturbed
#print axioms Cleanup.defers_run_exactly_once
#print axioms Cleanup.defers_run_newest_first
#print axioms Cleanup.drop_bodies_run_exactly_once
#print axioms Cleanup.drop_body_unborrowed
#print axioms Cleanup.closed_scope_is_empty
#print axioms Cleanup.leaving_scope
#print axioms Cleanup.cleanup_not_cancelled
#print axioms Cleanup.no_deadlock
#print axioms Cleanup.J.forget
#print axioms Cleanup.defer_stays_valid
#print axioms Cleanup.jb_sound
#print axioms Cleanup.Disturbed.rejected
#print axioms Cleanup.Race.rejected
#print axioms Cleanup.Ex1.ok
#print axioms Cleanup.Ex1.waits
#print axioms Cleanup.Ex1.caught
#print axioms Cleanup.Ex2.bad
#print axioms Cleanup.Ex2.rejected
#print axioms Cleanup.Ex3.bad
#print axioms Cleanup.Ex3.rejected
#print axioms Cleanup.Ex4.bad
#print axioms Cleanup.Ex4.rejected
#print axioms Cleanup.Ex4.ok
#print axioms Cleanup.Ex5.bad
#print axioms Cleanup.Ex5.rejected
#print axioms Cleanup.Ex5.before
#print axioms Cleanup.Ex5.later
#print axioms Cleanup.Ex5.ok
#print axioms Cleanup.Ex6.ok
#print axioms Cleanup.Ex6.given
#print axioms Cleanup.Ex6.kept
#print axioms Cleanup.Ex7.ok
#print axioms Cleanup.Ex7.stopping
#print axioms Cleanup.Ex8.ok
#print axioms Cleanup.Ex8.waits
#print axioms Cleanup.kept_example
