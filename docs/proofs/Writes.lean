/-!
# How much the buffer writes to the drive

Model of the choice in `Ring::seal` (`crates/core/src/ring.rs`): a full block stays in memory if the
memory of the buffer has room for it, and stays there until it expires. Otherwise it goes to the
disk. The window has `w` blocks, and there is memory for `m` of them.

Proven:

* `writes_ge`: every algorithm that keeps each block whole, in memory or on the disk, and that can
  save the whole window at any time, writes at least `w - m` of every `w` blocks.
* `latch_writes`: Latch writes exactly that many. `latch` shows that its rule is such an algorithm,
  so no other choice of blocks writes less.

So only four things reduce the writes: more memory, a shorter replay if there is memory for a part
of it, fewer bytes per second, and less time of recording.

The model has a window with a fixed number of blocks and memory that does not change. In mixed mode
the memory changes with what other programs use, and Latch writes more whenever it shrinks.
-/

namespace Latch.Writes

/-- How many of `l` have `p`. -/
def count (p : Nat → Bool) : List Nat → Nat
  | [] => 0
  | i :: l => (if p i then 1 else 0) + count p l

theorem count_append (p : Nat → Bool) (a b : List Nat) :
    count p (a ++ b) = count p a + count p b := by
  induction a with
  | nil => simp [count]
  | cons i a ih => simp only [List.cons_append, count, ih]; omega

theorem count_mono {p q : Nat → Bool} (l : List Nat) (h : ∀ i ∈ l, p i → q i) :
    count p l ≤ count q l := by
  induction l with
  | nil => simp [count]
  | cons i l ih =>
    have here := h i (by simp)
    have rest := ih fun j mj => h j (by simp [mj])
    simp only [count]
    split <;> split <;> simp_all <;> omega

theorem count_congr {p q : Nat → Bool} (l : List Nat) (h : ∀ i ∈ l, p i = q i) :
    count p l = count q l :=
  Nat.le_antisymm (count_mono l fun i mi hp => by rw [← h i mi]; exact hp)
    (count_mono l fun i mi hq => by rw [h i mi]; exact hq)

/-- The `n` blocks from `a` on. -/
def from_ (a : Nat) : Nat → List Nat
  | 0 => []
  | n + 1 => from_ a n ++ [a + n]

theorem mem_from {a n i : Nat} : i ∈ from_ a n ↔ a ≤ i ∧ i < a + n := by
  induction n with
  | zero => simp [from_]
  | succ n ih => simp only [from_, List.mem_append, ih, List.mem_singleton]; omega

theorem from_length (a n : Nat) : (from_ a n).length = n := by
  induction n with
  | zero => rfl
  | succ n ih => simp [from_, ih]

theorem from_add (a n m : Nat) : from_ a (n + m) = from_ a n ++ from_ (a + n) m := by
  induction m with
  | zero => simp [from_]
  | succ m ih => rw [← Nat.add_assoc]; simp only [from_, ih, List.append_assoc, Nat.add_assoc]

/-! ## The least that has to be written -/

/-- Any algorithm. When block `t` is full, `ram t i` tells whether block `i` is in memory, and
`disk t i` whether it was written. -/
structure Algorithm (w m : Nat) where
  ram : Nat → Nat → Bool
  disk : Nat → Nat → Bool
  /-- At most `m` blocks of the window are in memory. -/
  room : ∀ a, count (ram (a + w - 1)) (from_ a w) ≤ m
  /-- The last `w` blocks can be saved at any time. -/
  alive : ∀ t i, i ≤ t → t < i + w → ram t i ∨ disk t i
  /-- What was written stays written. -/
  stays : ∀ t u i, t ≤ u → disk t i → disk u i

theorem covered (p q : Nat → Bool) (l : List Nat) (h : ∀ i ∈ l, p i ∨ q i) :
    l.length ≤ count p l + count q l := by
  induction l with
  | nil => simp
  | cons i l ih =>
    have here := h i (by simp)
    have rest := ih fun j mj => h j (by simp [mj])
    simp only [count, List.length_cons]
    rcases here with here | here <;> simp only [here, ite_true] <;> omega

/-- **No algorithm of this kind writes less.** After `n` windows at least `n * (w - m)` different
blocks were written. -/
theorem writes_ge {w m : Nat} (alg : Algorithm w m) (n : Nat) :
    n * (w - m) ≤ count (alg.disk (n * w - 1)) (from_ 0 (n * w)) := by
  induction n with
  | zero => simp
  | succ n ih =>
    rw [Nat.succ_mul, Nat.succ_mul, from_add, count_append, Nat.zero_add]
    have old : count (alg.disk (n * w - 1)) (from_ 0 (n * w)) ≤
        count (alg.disk (n * w + w - 1)) (from_ 0 (n * w)) :=
      count_mono _ fun i _ h => alg.stays _ _ i (by omega) h
    have live := covered (alg.ram (n * w + w - 1)) (alg.disk (n * w + w - 1)) (from_ (n * w) w)
      fun i mi => by
        have := mem_from.1 mi
        exact alg.alive _ i (by omega) (by omega)
    rw [from_length] at live
    have := alg.room (n * w)
    omega

/-! ## What Latch does -/

/-- The rule of `seal`: block `i` stays in memory if fewer than `m` of the other blocks of the
window did. -/
def Rule (w m : Nat) (keeps : Nat → Bool) : Prop :=
  ∀ i, keeps i = decide (count keeps (from_ (i + 1 - w) (min i (w - 1))) < m)

/-- What comes out: the first `m` of every `w` blocks stay. -/
def cycle (w m : Nat) (i : Nat) : Bool := decide (i % w < m)

theorem count_first {w m : Nat} (n : Nat) (h : n ≤ w) :
    count (cycle w m) (from_ 0 n) = min m n := by
  induction n with
  | zero => simp [from_, count]
  | succ n ih =>
    simp only [from_, count_append, ih (by omega), count, cycle, Nat.zero_add,
      Nat.mod_eq_of_lt (show n < w by omega), decide_eq_true_eq]
    split <;> omega

/-- Any `w` blocks in a row have the same `m` in memory. -/
theorem count_cycle {w m : Nat} (fits : m ≤ w) (a : Nat) : count (cycle w m) (from_ a w) = m := by
  induction a with
  | zero => rw [count_first w (Nat.le_refl w)]; omega
  | succ a ih =>
    by_cases empty : w = 0
    · subst empty; simp [from_, count]; omega
    · have left := from_add a 1 (w - 1)
      have right := from_add (a + 1) (w - 1) 1
      rw [show 1 + (w - 1) = w by omega] at left
      rw [show w - 1 + 1 = w by omega] at right
      rw [left, count_append] at ih
      rw [right, count_append]
      have same : cycle w m (a + w) = cycle w m a := by simp [cycle]
      simp only [from_, List.nil_append, Nat.add_zero, count] at ih ⊢
      rw [show a + 1 + (w - 1) = a + w by omega, same]
      omega

/-- The cycle follows the rule. -/
theorem cycle_rule {w m : Nat} (pos : 0 < w) (fits : m ≤ w) : Rule w m (cycle w m) := by
  intro i
  by_cases early : i < w
  · rw [show i + 1 - w = 0 by omega, show min i (w - 1) = i by omega, count_first i (by omega)]
    simp only [cycle, Nat.mod_eq_of_lt early, decide_eq_decide]
    omega
  · have whole := count_cycle (m := m) fits (i + 1 - w)
    have split_ := from_add (i + 1 - w) (w - 1) 1
    rw [show w - 1 + 1 = w by omega] at split_
    rw [split_, count_append] at whole
    simp only [from_, List.nil_append, Nat.add_zero, count] at whole
    rw [show i + 1 - w + (w - 1) = i by omega] at whole
    rw [show min i (w - 1) = w - 1 by omega]
    by_cases stays : cycle w m i = true
    · rw [stays] at whole ⊢
      simp only [ite_true] at whole
      symm; rw [decide_eq_true_eq]; omega
    · simp only [Bool.not_eq_true] at stays
      rw [stays] at whole ⊢
      simp only [Bool.false_eq_true, ite_false] at whole
      symm; rw [decide_eq_false_iff_not]; omega

/-- And nothing else follows it. -/
theorem rule_cycle {w m : Nat} (pos : 0 < w) (fits : m ≤ w) {keeps : Nat → Bool}
    (rule : Rule w m keeps) : ∀ i, keeps i = cycle w m i := by
  intro i
  induction i using Nat.strongRecOn with
  | _ i ih =>
    rw [rule i, cycle_rule pos fits i]
    rw [count_congr _ fun j mj => ih j (by have := mem_from.1 mj; omega)]

theorem count_not (p : Nat → Bool) (l : List Nat) :
    count p l + count (fun i => !p i) l = l.length := by
  induction l with
  | nil => rfl
  | cons i l ih =>
    simp only [count, List.length_cons]
    by_cases h : p i = true <;> simp [h] <;> omega

/-- The rule is an algorithm in the sense above. A block that does not stay in memory is written as
soon as it is full. -/
def latch {w m : Nat} (pos : 0 < w) (fits : m ≤ w) {keeps : Nat → Bool} (rule : Rule w m keeps) :
    Algorithm w m where
  ram _ i := keeps i
  disk t i := !keeps i && decide (i ≤ t)
  room a := by
    rw [count_congr _ fun i _ => rule_cycle pos fits rule i, count_cycle fits]
    exact Nat.le_refl m
  alive t i old _ := by cases h : keeps i <;> simp [old]
  stays t u i le h := by
    simp only [Bool.and_eq_true, decide_eq_true_eq] at h ⊢
    exact ⟨h.1, by omega⟩

/-- **Latch writes the least.** After `n` windows it has written exactly `n * (w - m)` blocks. -/
theorem latch_writes {w m : Nat} (pos : 0 < w) (fits : m ≤ w) {keeps : Nat → Bool}
    (rule : Rule w m keeps) (n : Nat) :
    count ((latch pos fits rule).disk (n * w - 1)) (from_ 0 (n * w)) = n * (w - m) := by
  rw [count_congr (q := fun i => !keeps i) _ fun i mi => by
    have := mem_from.1 mi
    simp only [latch, Bool.and_eq_left_iff_imp, decide_eq_true_eq]
    omega]
  induction n with
  | zero => simp [from_, count]
  | succ n ih =>
    rw [Nat.succ_mul, Nat.succ_mul, from_add, count_append, ih, Nat.zero_add]
    have all := count_not keeps (from_ (n * w) w)
    rw [from_length, count_congr _ fun i _ => rule_cycle pos fits rule i, count_cycle fits] at all
    omega

/-- At 15.7 Mbps and with four sound tracks, the buffer for twenty minutes has about 2,349 blocks.
With memory for 256 of them 2,093 of 2,349 are written, which is 89 %. For ten minutes it is
78 %. -/
example : (2349 - 256, (2349 - 256) * 100 / 2349) = (2093, 89) ∧
    ((1175 - 256) * 100 / 1175) = 78 := by decide

end Latch.Writes

#print axioms Latch.Writes.writes_ge
#print axioms Latch.Writes.latch_writes
