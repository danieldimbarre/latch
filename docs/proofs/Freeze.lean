/-!
# Freezing a clip while the recording goes on

Model of `Ring::freeze`, `Frozen::index` and `Ring::push` (`crates/core/src/ring.rs`). A clip needs
a list of its samples. The recording has to wait while the buffer is locked, so `freeze` only takes
references to the GOPs, and `index` makes the list later. Only the open GOP still grows. If a clip
holds it, `push` copies it and goes on with the copy (`Arc::make_mut`).

Proven:

* `same_samples`: the list is the one of the moment of the freeze, even if the recording goes on,
  drops old GOPs or starts again before the list is made, and whatever other clips do.
* `copied_once`: after the first packet the recording never touches a GOP of the clip again, so a
  clip costs it one copy of one GOP.
* `one_step_each`: `freeze` takes one reference for each GOP, and the list has an entry for each of
  their samples.

This is about the list. The data lies in blocks that are shared the same way, and a full block never
changes. So `freeze` also takes one reference for each block of 1 MB and copies the open one.

The model takes every GOP and every sample. The program takes only the GOPs that the clip needs, and
`index` leaves out samples that it does not need. What it leaves out depends only on what was
frozen.
-/

namespace Latch.Freeze

/-- A sample in the list of a GOP. -/
structure Entry where
  track : Nat
  dts : Int
  len : Nat
  deriving DecidableEq, Repr

/-- Every GOP has an address, and `fresh` is one that nobody has used. The list goes from the oldest
GOP to the newest. Only the last one gets samples. -/
structure Ring where
  heap : Nat → List Entry
  fresh : Nat
  gops : List Nat

/-- What the recording does with the buffer. -/
inductive Op where
  /-- A sample for the open GOP. `held` tells which GOPs a clip holds. -/
  | push (e : Entry) (held : Nat → Bool)
  /-- A key frame, which opens a GOP. -/
  | key (e : Entry)
  /-- The `n` oldest GOPs leave. -/
  | evict (n : Nat)
  /-- The recording starts again. -/
  | clear

def store (heap : Nat → List Entry) (at_ : Nat) (gop : List Entry) : Nat → List Entry :=
  fun a => if a = at_ then gop else heap a

def step (r : Ring) : Op → Ring
  | .push e held =>
    match r.gops.getLast? with
    | none => r
    | some a =>
      if held a then
        ⟨store r.heap r.fresh (r.heap a ++ [e]), r.fresh + 1, r.gops.dropLast ++ [r.fresh]⟩
      else { r with heap := store r.heap a (r.heap a ++ [e]) }
  | .key e => ⟨store r.heap r.fresh [e], r.fresh + 1, r.gops ++ [r.fresh]⟩
  | .evict n => { r with gops := r.gops.drop n }
  | .clear => { r with gops := [] }

def run (r : Ring) : List Op → Ring
  | [] => r
  | op :: ops => run (step r op) ops

/-- All samples of the buffer. -/
def samples (r : Ring) : List Entry := r.gops.flatMap r.heap

/-- What a clip takes while the buffer is locked. -/
def freeze (r : Ring) : List Nat := r.gops

/-- The list that is made later from the GOPs of the clip. -/
def index (clip : List Nat) (later : Ring) : List Entry := clip.flatMap later.heap

/-- The addresses of the buffer have been used. -/
def Good (r : Ring) : Prop := ∀ a ∈ r.gops, a < r.fresh

/-- The recording knows that the clip holds its GOPs. That is what `Arc` counts. -/
def Knows (clip : List Nat) : Op → Prop
  | .push _ held => ∀ a ∈ clip, held a = true
  | _ => True

theorem store_other {heap : Nat → List Entry} {at_ a : Nat} {gop : List Entry} (h : a ≠ at_) :
    store heap at_ gop a = heap a := by
  simp [store, h]

/-- The recording never leaves the state that the other proofs ask for. An empty buffer is in it. -/
theorem good_step (r : Ring) (op : Op) (good : Good r) : Good (step r op) := by
  intro a ma
  cases op with
  | push e held =>
    cases open_ : r.gops.getLast? with
    | none => simp only [step, open_] at ma ⊢; exact good a ma
    | some last =>
      by_cases taken : held last = true
      · simp only [step, open_, taken, ite_true, List.mem_append, List.mem_singleton] at ma ⊢
        rcases ma with ma | rfl
        · have := good a (List.dropLast_subset _ ma); omega
        · omega
      · simp only [step, open_, taken] at ma ⊢; exact good a ma
  | key e =>
    simp only [step, List.mem_append, List.mem_singleton] at ma ⊢
    rcases ma with ma | rfl
    · have := good a ma; omega
    · omega
  | evict n => exact good a (List.mem_of_mem_drop ma)
  | clear => simp [step] at ma

/-- No step changes a GOP of the clip. -/
theorem step_keeps {clip : List Nat} {r : Ring} (op : Op) (used : ∀ a ∈ clip, a < r.fresh)
    (knows : Knows clip op) :
    (∀ a ∈ clip, a < (step r op).fresh) ∧ ∀ a ∈ clip, (step r op).heap a = r.heap a := by
  cases op with
  | push e held =>
    simp only [step]
    split
    · exact ⟨used, fun _ _ => rfl⟩
    · rename_i last _
      split
      · refine ⟨fun a ma => ?_, fun a ma => store_other ?_⟩
        · have := used a ma; simp only; omega
        · have := used a ma; omega
      · rename_i free
        refine ⟨used, fun a ma => store_other ?_⟩
        rintro rfl
        exact free (knows a ma)
  | key e =>
    refine ⟨fun a ma => ?_, fun a ma => store_other ?_⟩
    · have := used a ma; simp only [step]; omega
    · have := used a ma; omega
  | evict n => exact ⟨used, fun _ _ => rfl⟩
  | clear => exact ⟨used, fun _ _ => rfl⟩

theorem run_keeps {clip : List Nat} (ops : List Op) : ∀ {r : Ring}, (∀ a ∈ clip, a < r.fresh) →
    (∀ op ∈ ops, Knows clip op) → ∀ a ∈ clip, (run r ops).heap a = r.heap a := by
  induction ops with
  | nil => intro r _ _ a _; rfl
  | cons op ops ih =>
    intro r used knows a ma
    have ⟨next, same⟩ := step_keeps op used (knows op (by simp))
    simp only [run]
    rw [ih next (fun o mo => knows o (by simp [mo])) a ma, same a ma]

/-- **The list is the same**, whatever the recording does before it is made. -/
theorem same_samples (r : Ring) (good : Good r) (ops : List Op)
    (knows : ∀ op ∈ ops, Knows (freeze r) op) : index (freeze r) (run r ops) = samples r := by
  have keep := run_keeps ops good knows
  have : ∀ l : List Nat, (∀ a ∈ l, a ∈ r.gops) → l.flatMap (run r ops).heap = l.flatMap r.heap := by
    intro l sub
    induction l with
    | nil => rfl
    | cons a l ih =>
      simp only [List.flatMap_cons]
      rw [keep a (sub a (by simp)), ih fun b mb => sub b (by simp [mb])]
  exact this r.gops fun _ h => h

/-! ## What it costs -/

/-- The open GOP is not one of the clip. -/
def Free (clip : List Nat) (r : Ring) : Prop := ∀ a, r.gops.getLast? = some a → a ∉ clip

/-- After one packet or one key frame the open GOP is not one of the clip. -/
theorem free_after {clip : List Nat} {r : Ring} (op : Op) (used : ∀ a ∈ clip, a < r.fresh)
    (knows : Knows clip op)
    (before : Free clip r ∨ (∃ e held, op = .push e held) ∨ ∃ e, op = .key e) :
    Free clip (step r op) := by
  intro a eq mem
  have new : a ≠ r.fresh := by have := used a mem; omega
  cases op with
  | push e held =>
    simp only [step] at eq
    split at eq
    · rename_i none; rw [none] at eq; simp at eq
    · rename_i last some_
      split at eq
      · simp at eq; exact new eq.symm
      · rename_i free
        rw [some_] at eq
        simp only [Option.some.injEq] at eq
        subst eq
        exact free (knows _ mem)
  | key e => simp [step] at eq; exact new eq.symm
  | evict n =>
    rcases before with before | ⟨_, _, h⟩ | ⟨_, h⟩
    · simp only [step, List.getLast?_drop] at eq
      split at eq
      · simp at eq
      · exact before a eq mem
    · simp at h
    · simp at h
  | clear => simp [step] at eq

theorem free_run {clip : List Nat} (ops : List Op) : ∀ {r : Ring}, (∀ a ∈ clip, a < r.fresh) →
    (∀ op ∈ ops, Knows clip op) → Free clip r → Free clip (run r ops) := by
  induction ops with
  | nil => intro r _ _ free; exact free
  | cons op ops ih =>
    intro r used knows free
    have now := knows op (by simp)
    exact ih (step_keeps op used now).1 (fun o mo => knows o (by simp [mo]))
      (free_after op used now (.inl free))

/-- **One copy.** From the first packet on, the GOP that the recording writes to is not one of the
clip, so no later packet copies a GOP because of it. -/
theorem copied_once (r : Ring) (good : Good r) (e : Entry) (held : Nat → Bool) (more : List Op)
    (knows : ∀ op ∈ Op.push e held :: more, Knows (freeze r) op) :
    Free (freeze r) (run r (.push e held :: more)) := by
  have now := knows (.push e held) (by simp)
  exact free_run more (step_keeps _ good now).1 (fun o mo => knows o (by simp [mo]))
    (free_after _ good now (.inr (.inl ⟨e, held, rfl⟩)))

/-- `freeze` takes one reference for each GOP. The list has one entry for each of their samples. -/
theorem one_step_each (r : Ring) :
    (freeze r).length = r.gops.length ∧
      (samples r).length = ((freeze r).map fun a => (r.heap a).length).sum :=
  ⟨rfl, by simp [samples, freeze, List.length_flatMap]⟩

/-- Twenty minutes with 60 pictures per second and four tracks are 603 GOPs of 2 s. Each has 120
pictures and about 94 packets of sound per track. The list has about 299,000 samples. -/
example : 603 * (120 + 4 * 94) = 299088 := by decide

end Latch.Freeze

#print axioms Latch.Freeze.same_samples
#print axioms Latch.Freeze.good_step
#print axioms Latch.Freeze.copied_once
#print axioms Latch.Freeze.one_step_each
