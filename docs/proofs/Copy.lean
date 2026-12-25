/-!
# Copying a clip on the drive that holds the buffer

Model of `Snapshot::for_each_piece` (`crates/core/src/ring.rs`). A clip is copied in pieces of 4 MB.
The drive serves one request at a time, in the order of a list, and loses time whenever it changes
from reading to writing or back.

Only pieces that are read from the drive count. Those that are still in memory need no read. The
header of the MP4 is written first and adds one change to every order.

Proven, with memory for `k` pieces and `n` pieces to read:

* `floor`: no order takes less than the time to read everything and to write everything.
* `changes_ge`: every order has at least `2 * ⌈n / k⌉ - 1` changes.
* `turns_optimal`: to read `k` pieces and then to write them, again and again, has exactly that
  many, so no order with the same memory ends earlier.
* `today_changes`: Latch has memory for two pieces, so it changes at least `n - 1` times.

This is about one kind of drive. A drive that serves several requests at once can do better than
the model allows. Turns were measured too: they gain a little on a SATA drive and lose on an NVMe
drive, so Latch does not use them. See `docs/decisions.md`.
-/

namespace Latch.Copy

inductive Op where
  | load
  | store
  deriving DecidableEq, Repr

open Op

/-- Pieces that are read. -/
def reads : List Op → Nat
  | [] => 0
  | load :: l => reads l + 1
  | store :: l => reads l

/-- Pieces that are written. -/
def writes : List Op → Nat
  | [] => 0
  | load :: l => writes l
  | store :: l => writes l + 1

/-- How often the drive changes from reading to writing. The first argument is the last request. -/
def toWrite : Op → List Op → Nat
  | _, [] => 0
  | load, load :: l => toWrite load l
  | load, store :: l => toWrite store l + 1
  | store, load :: l => toWrite load l
  | store, store :: l => toWrite store l

/-- How often the drive changes from writing to reading. -/
def toRead : Op → List Op → Nat
  | _, [] => 0
  | load, load :: l => toRead load l
  | load, store :: l => toRead store l
  | store, load :: l => toRead load l + 1
  | store, store :: l => toRead store l

/-- Changes of a whole copy, from its first read on. -/
def changes (l : List Op) : Nat := toWrite load l + toRead load l

/-- The order `l` fits in memory for `k` pieces if `held` are already there. Only what was read can
be written, and nothing is left at the end. -/
def Fits (k : Nat) : Nat → List Op → Prop
  | held, [] => held = 0
  | held, load :: l => held < k ∧ Fits k (held + 1) l
  | held, store :: l => 0 < held ∧ Fits k (held - 1) l

/-- Time of an order: `r` for a read, `w` for a write and `s` for a change. -/
def time (r w s : Nat) : Op → List Op → Nat
  | _, [] => 0
  | load, load :: l => r + time r w s load l
  | load, store :: l => s + w + time r w s store l
  | store, load :: l => s + r + time r w s load l
  | store, store :: l => w + time r w s store l

theorem time_eq (r w s : Nat) (l : List Op) : ∀ last,
    time r w s last l = reads l * r + writes l * w + (toWrite last l + toRead last l) * s := by
  induction l with
  | nil => intro last; simp [time, reads, writes, toWrite, toRead]
  | cons o l ih =>
    intro last
    cases last <;> cases o <;>
      simp only [time, reads, writes, toWrite, toRead, ih, Nat.add_mul, Nat.one_mul] <;> omega

/-- The floor: to read everything and to write everything. -/
theorem floor (r w s : Nat) (last : Op) (l : List Op) :
    reads l * r + writes l * w ≤ time r w s last l := by
  rw [time_eq]
  exact Nat.le_add_right _ _

/-- All that is read is written. -/
theorem balance (k : Nat) (l : List Op) : ∀ held, Fits k held l → reads l + held = writes l := by
  induction l with
  | nil => intro held h; simpa [reads, writes, Fits] using h
  | cons o l ih =>
    intro held h
    cases o with
    | load => have := ih _ h.2; simp only [reads, writes]; omega
    | store => have := ih _ h.2; have := h.1; simp only [reads, writes]; omega

/-- At most `k` writes fit between two reads, because only `k` pieces fit in memory. -/
theorem writes_le (k : Nat) (l : List Op) : ∀ held, held ≤ k → Fits k held l →
    writes l ≤ k * toWrite load l ∧ writes l ≤ held + k * toWrite store l := by
  induction l with
  | nil => intro held _ _; simp [writes]
  | cons o l ih =>
    intro held room h
    cases o with
    | load =>
      have ⟨a, _⟩ := ih (held + 1) h.1 h.2
      simp only [writes, toWrite]
      omega
    | store =>
      have := h.1
      have ⟨_, b⟩ := ih (held - 1) (by omega) h.2
      simp only [writes, toWrite, Nat.mul_add, Nat.mul_one]
      omega

/-- The drive has to go back to reading before it can start to write again. -/
theorem toWrite_le (l : List Op) :
    toWrite load l ≤ toRead load l + 1 ∧ toWrite store l ≤ toRead store l := by
  induction l with
  | nil => simp [toWrite]
  | cons o l ih => cases o <;> simp only [toWrite, toRead] <;> omega

/-- Turns that `n` pieces need: `n / k`, rounded up. -/
def rounds (k n : Nat) : Nat := (n + k - 1) / k

theorem rounds_le {k n t : Nat} (hk : 0 < k) (h : n ≤ k * t) : rounds k n ≤ t := by
  have : rounds k n < t + 1 := by
    unfold rounds
    rw [Nat.div_lt_iff_lt_mul hk, Nat.add_mul, Nat.one_mul, Nat.mul_comm t k]
    omega
  omega

theorem rounds_step {k n : Nat} (hk : 0 < k) (hn : 0 < n) :
    rounds k n = rounds k (n - k) + 1 := by
  unfold rounds
  by_cases h : k ≤ n
  · have : n + k - 1 = (n - k + k - 1) + k := by omega
    rw [this, Nat.add_div_right _ hk]
  · have zero : (n - k + k - 1) / k = 0 := Nat.div_eq_of_lt (by omega)
    have one : n + k - 1 = (n - 1) + k := by omega
    rw [zero, one, Nat.add_div_right _ hk, Nat.div_eq_of_lt (by omega)]

/-- **The fewest changes.** Holds for every order that passes each piece through the memory. -/
theorem changes_ge {k n : Nat} {l : List Op} (hk : 0 < k) (fits : Fits k 0 l) (all : writes l = n) :
    2 * rounds k n - 1 ≤ changes l := by
  have ⟨a, _⟩ := writes_le k l 0 (Nat.zero_le _) fits
  have ⟨b, _⟩ := toWrite_le l
  have := rounds_le hk (all ▸ a)
  unfold changes
  omega

/-- **What Latch does.** With memory for two pieces there are at least `n - 1` changes. -/
theorem today_changes {n : Nat} {l : List Op} (fits : Fits 2 0 l) (all : writes l = n) :
    n - 1 ≤ changes l := by
  have := changes_ge (by omega) fits all
  have : n ≤ 2 * rounds 2 n := by unfold rounds; omega
  omega

/-- A copy in turns: reads up to `k` pieces, writes them and starts again. -/
def turns (k n : Nat) : List Op :=
  if n = 0 ∨ k = 0 then []
  else List.replicate (min k n) load ++ (List.replicate (min k n) store ++ turns k (n - k))
termination_by n
decreasing_by omega

theorem fits_reads {k : Nat} {l : List Op} (m : Nat) : ∀ held, held + m ≤ k →
    Fits k (held + m) l → Fits k held (List.replicate m load ++ l) := by
  induction m with
  | zero => intro held _ h; simpa using h
  | succ m ih =>
    intro held room h
    refine ⟨by omega, ih (held + 1) (by omega) ?_⟩
    have : held + 1 + m = held + (m + 1) := by omega
    rwa [this]

theorem fits_writes {k : Nat} {l : List Op} (m : Nat) : ∀ held, m ≤ held →
    Fits k (held - m) l → Fits k held (List.replicate m store ++ l) := by
  induction m with
  | zero => intro held _ h; simpa using h
  | succ m ih =>
    intro held room h
    refine ⟨by omega, ih (held - 1) (by omega) ?_⟩
    have : held - 1 - m = held - (m + 1) := by omega
    rwa [this]

/-- Turns fit in the memory they promise to use. -/
theorem turns_fits (k n : Nat) : Fits k 0 (turns k n) := by
  induction n using Nat.strongRecOn with
  | _ n ih =>
    unfold turns
    split
    · simp [Fits]
    · rename_i h
      apply fits_reads _ _ (by omega)
      apply fits_writes _ _ (by omega)
      have : 0 + min k n - min k n = 0 := by omega
      rw [this]
      exact ih _ (by omega)

theorem writes_replicate (m : Nat) (l : List Op) :
    writes (List.replicate m load ++ l) = writes l ∧
    writes (List.replicate m store ++ l) = m + writes l := by
  induction m with
  | zero => simp
  | succ m ih => simp only [List.replicate_succ, List.cons_append, writes]; omega

/-- Turns copy everything. -/
theorem turns_writes {k : Nat} (hk : 0 < k) (n : Nat) : writes (turns k n) = n := by
  induction n using Nat.strongRecOn with
  | _ n ih =>
    unfold turns
    split
    · simp only [writes]; omega
    · rename_i h
      rw [(writes_replicate _ _).1, (writes_replicate _ _).2, ih _ (by omega)]
      omega

/-- Reads in a row cost at most one change, and so do writes. -/
theorem runs (m : Nat) (l : List Op) :
    toWrite load (List.replicate m load ++ l) = toWrite load l ∧
    toRead load (List.replicate m load ++ l) = toRead load l ∧
    toWrite store (List.replicate m store ++ l) = toWrite store l ∧
    toRead store (List.replicate m store ++ l) = toRead store l := by
  induction m with
  | zero => simp
  | succ m ih => simpa only [List.replicate_succ, List.cons_append, toWrite, toRead] using ih

theorem turns_changes_from {k : Nat} (hk : 0 < k) (n : Nat) :
    toWrite load (turns k n) = rounds k n ∧ toRead load (turns k n) = rounds k n - 1 ∧
    toWrite store (turns k n) = rounds k n ∧ toRead store (turns k n) = rounds k n := by
  induction n using Nat.strongRecOn with
  | _ n ih =>
    unfold turns
    split
    · have : n = 0 := by omega
      subst this
      have : rounds k 0 = 0 := by unfold rounds; exact Nat.div_eq_of_lt (by omega)
      simp [toWrite, toRead, this]
    · rename_i h
      have ⟨_, _, c, d⟩ := ih (n - k) (by omega)
      have step := rounds_step hk (show 0 < n by omega)
      obtain ⟨m, hm⟩ : ∃ m, min k n = m + 1 := ⟨min k n - 1, by omega⟩
      have ⟨r1, r2, _, _⟩ := runs m (List.replicate (m + 1) store ++ turns k (n - k))
      have ⟨_, _, w1, w2⟩ := runs m (turns k (n - k))
      rw [hm]
      simp only [List.replicate_succ, List.cons_append, toWrite, toRead] at r1 r2 ⊢
      rw [r1, r2, w1, w2, c, d]
      omega

theorem turns_changes {k n : Nat} (hk : 0 < k) : changes (turns k n) = 2 * rounds k n - 1 := by
  have ⟨a, b, _, _⟩ := turns_changes_from hk n
  unfold changes
  omega

/-- **On such a drive, turns are the best order** for the memory they use, whatever a read, a write
and a change cost. -/
theorem turns_optimal {k n : Nat} {l : List Op} (hk : 0 < k) (r w s : Nat)
    (fits : Fits k 0 l) (all : writes l = n) :
    time r w s load (turns k n) ≤ time r w s load l := by
  have hl := balance k l 0 fits
  have ht := balance k _ 0 (turns_fits k n)
  have hw := turns_writes hk n
  have hc := Nat.mul_le_mul_right s (changes_ge hk fits all)
  rw [← turns_changes hk] at hc
  unfold changes at hc
  rw [time_eq, time_eq, show reads (turns k n) = n by omega, show reads l = n by omega, hw, all]
  omega

/-- A clip of 2,200 MB has 550 pieces. If all of them are on the drive, memory for 8 MB means at
least 549 changes, 16 MB at least 275 and 64 MB at least 69. -/
example : (550 - 1, 2 * rounds 4 550 - 1, 2 * rounds 16 550 - 1) = (549, 275, 69) := by decide

end Latch.Copy

#print axioms Latch.Copy.floor
#print axioms Latch.Copy.changes_ge
#print axioms Latch.Copy.today_changes
#print axioms Latch.Copy.turns_optimal
