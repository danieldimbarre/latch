/-!
# Where a frame ends

Model of `end_of` and `collect` (`crates/intel/src/lib.rs`). The card writes a frame to the start of
a buffer that held only zeros. To ask the driver for the size costs a call, so the program looks for
the end itself: for the first block of 16 zeros, and then back over the zeros before it. It clears
what it has taken, so the buffer is ready for the next frame.

Proven for frames and buffers of any size:

* `finds_the_end`: the place that is found is the end of the data, if the data have no 16 zeros in a
  row and do not end with a zero.
* `frame_quiet`: units by the rules of H.264 and H.265 have at most three zeros in a row, those of a
  start code, and none at the end.
* `frame_end`: so the end of every frame is found if at least 15 zeros follow it.
* `nothing_written`: the program finds 0 exactly if the card wrote nothing.
* `every_frame`: many frames in one buffer all come out as they went in, if each fits into the whole
  blocks of 16 bytes. It does if it leaves 15 bytes. If the size of the buffer is a multiple of 16,
  a frame may fill it.
* `zeros_behind`: 16 zeros at any place are behind the data. So any other way to search is right
  too.
* `same_code`: to look for the start code of the next unit at many places together finds the same
  one as to look at one place after the other (`start_code` in `crates/mux/src/bitstream.rs`).

The examples at the end show that the zeros behind the data and the clearing are needed.

What the program has to do for that:

* Clear the whole buffer once after creating it. Direct3D does not promise that it holds zeros.
* Treat a frame of 0 bytes as a failure of the card.

What the card writes is not part of the model. It has to follow the standard and must not write
behind the data. The standard would allow zeros between two units, but 16 of them hide the unit
behind them. Zeros behind the last unit do no harm. A frame that the card breaks off is not noticed,
and neither is one that does not fit. AV1 has other rules, so there the size has to be asked for.
-/

namespace Latch.Scan

def zeros (n : Nat) : List UInt8 := List.replicate n 0

/-- The first loop: the first block of 16 zeros at a step of 16. `turns` is the number of whole
blocks that are left. -/
def forward (b : List UInt8) : Nat → Nat → Nat
  | 0, i => i
  | turns + 1, i => if (b.drop i).take 16 = zeros 16 then i else forward b turns (i + 16)

/-- The second loop: back over the zeros before. -/
def back (b : List UInt8) : Nat → Nat
  | 0 => 0
  | i + 1 => if b[i]? = some 0 then back b i else i + 1

def endOf (b : List UInt8) : Nat := back b (forward b (b.length / 16) 0)

/-- **16 zeros at any place mean that the data end before it**, and the other way round. -/
theorem zeros_behind {data : List UInt8} {k i : Nat} (quiet : ¬zeros 16 <:+: data)
    (last : data.getLast? ≠ some 0) (inside : i + 16 ≤ data.length + k) :
    ((data ++ zeros k).drop i).take 16 = zeros 16 ↔ data.length ≤ i := by
  constructor
  · intro h
    refine Nat.le_of_not_lt fun low => ?_
    rw [List.drop_append_of_le_length (by omega)] at h
    by_cases long : 16 ≤ (data.drop i).length
    · rw [List.take_append_of_le_length long] at h
      exact quiet (h ▸ ((List.take_prefix 16 _).isInfix.trans (List.drop_suffix i _).isInfix))
    · have short : data.drop i = zeros (data.drop i).length := by
        have := congrArg (List.take (data.drop i).length) h
        rw [List.take_take, Nat.min_eq_left (by omega), List.take_left', zeros,
          List.take_replicate, Nat.min_eq_left (by omega)] at this
        · exact this
        · rfl
      have same : (data.drop i).getLast? = data.getLast? := by
        rw [List.getLast?_drop, ite_eq_right (by omega)]
      rw [short, zeros, List.getLast?_replicate, ite_eq_right (by simp; omega)] at same
      exact last same.symm
  · intro h
    rw [List.drop_append, List.drop_eq_nil_of_le h, List.nil_append, zeros, List.drop_replicate,
      List.take_replicate, Nat.min_eq_left (by omega)]
    rfl

theorem forward_stops {data : List UInt8} {k : Nat} (quiet : ¬zeros 16 <:+: data)
    (last : data.getLast? ≠ some 0) (turns i : Nat) (low : data.length ≤ i + 16 * turns)
    (high : i + 16 * turns ≤ data.length + k) :
    data.length ≤ forward (data ++ zeros k) turns i ∧
      forward (data ++ zeros k) turns i ≤ data.length + k := by
  induction turns generalizing i with
  | zero => exact ⟨low, high⟩
  | succ turns ih =>
    rw [forward]
    split
    · next h => exact ⟨(zeros_behind quiet last (by omega)).mp h, by omega⟩
    · exact ih (i + 16) (by omega) (by omega)

theorem back_stops {data : List UInt8} {k i : Nat} (last : data.getLast? ≠ some 0)
    (low : data.length ≤ i) (high : i ≤ data.length + k) :
    back (data ++ zeros k) i = data.length := by
  induction i with
  | zero => rw [back]; omega
  | succ i ih =>
    rw [back]
    by_cases h : data.length ≤ i
    · have zero : (data ++ zeros k)[i]? = some 0 := by
        rw [List.getElem?_append_right h, zeros, List.getElem?_replicate, ite_eq_left (by omega)]
      rw [ite_eq_left zero]
      exact ih h (by omega)
    · have e : data.length = i + 1 := by omega
      rw [List.getElem?_append_left (by omega)]
      rw [List.getLast?_eq_getElem?, e, Nat.add_sub_cancel] at last
      rw [ite_eq_right last, e]

/-- **The place that is found is the end of the data.** `room`: the data end before the last block
that is not whole. -/
theorem finds_the_end {data : List UInt8} {k : Nat} (quiet : ¬zeros 16 <:+: data)
    (last : data.getLast? ≠ some 0) (room : data.length ≤ (data.length + k) / 16 * 16) :
    endOf (data ++ zeros k) = data.length := by
  have size : (data ++ zeros k).length = data.length + k := by simp [zeros]
  have h := forward_stops (k := k) quiet last ((data.length + k) / 16) 0 (by omega) (by omega)
  rw [endOf, size]
  exact back_stops last h.1 h.2

/-! ## Frames by the rules of the standard -/

/-- A unit by the rules of H.264 and H.265 (annex B and 7.4.1 or 7.4.2): a start code, then no three
zeros in a row and no zero at the end. -/
def Proper (u : List UInt8) : Prop :=
  ∃ body, (u = [0, 0, 1] ++ body ∨ u = [0, 0, 0, 1] ++ body) ∧
    ¬zeros 3 <:+: body ∧ body.getLast? ≠ some 0

/-- The longest row of zeros in a list that follows `n` zeros. -/
def longest : Nat → List UInt8 → Nat
  | n, [] => n
  | n, b :: rest => if b = 0 then longest (n + 1) rest else max n (longest 0 rest)

theorem longest_ge (n : Nat) (l : List UInt8) : n ≤ longest n l := by
  induction l generalizing n with
  | nil => exact Nat.le_refl n
  | cons b l ih =>
    rw [longest]
    split
    · have := ih (n + 1); omega
    · omega

/-- A row of zeros is found. -/
theorem longest_of_infix {k n : Nat} {l : List UInt8} (h : zeros k <:+: l) : k ≤ longest n l := by
  obtain ⟨s, t, rfl⟩ := h
  have run (k n : Nat) : n + k ≤ longest n (zeros k ++ t) := by
    induction k generalizing n with
    | zero => exact longest_ge n t
    | succ k ih =>
      have := ih (n + 1)
      rw [zeros, List.replicate_succ, List.cons_append, longest, ite_eq_left rfl]
      exact Nat.le_trans (by omega) this
  rw [List.append_assoc]
  induction s generalizing n with
  | nil => have := run k n; simp only [List.nil_append]; omega
  | cons b s ih =>
    rw [List.cons_append, longest]
    split
    · exact ih
    · have := ih (n := 0); omega

theorem zeros_infix {a b : Nat} (h : a ≤ b) : zeros a <:+: zeros b :=
  ⟨[], zeros (b - a), by
    simp only [zeros, List.nil_append, List.replicate_append_replicate, Nat.add_sub_cancel' h]⟩

theorem zeros_append (n : Nat) (l : List UInt8) : zeros (n + 1) ++ l = zeros n ++ 0 :: l := by
  simp [zeros, List.replicate_succ']

/-- What is found is there. -/
theorem infix_longest (n : Nat) (l : List UInt8) : zeros (longest n l) <:+: zeros n ++ l := by
  induction l generalizing n with
  | nil => simp [longest]
  | cons b l ih =>
    rw [longest]
    split
    · next zero =>
      rw [zero, ← zeros_append]
      exact ih (n + 1)
    · rcases Nat.le_total n (longest 0 l) with h | h
      · rw [Nat.max_eq_right h]
        exact (ih 0).trans ⟨zeros n ++ [b], [], by simp [zeros]⟩
      · rw [Nat.max_eq_left h]
        exact ⟨[], b :: l, by simp⟩

/-- A byte that is not zero ends every row. -/
theorem longest_append (n : Nat) (a b : List UInt8) {x : UInt8} (h : x ≠ 0) :
    longest n (a ++ x :: b) = max (longest n (a ++ [x])) (longest 0 b) := by
  induction a generalizing n with
  | nil => simp [longest, h]
  | cons c a ih =>
    simp only [List.cons_append, longest]
    split
    · exact ih _
    · rw [ih]; omega

/-- **A frame has at most three zeros in a row**, those of a start code, and none at its end. -/
theorem frame_quiet {units : List (List UInt8)} (h : ∀ u ∈ units, Proper u) :
    ¬zeros 4 <:+: units.flatten ∧ units.flatten.getLast? ≠ some 0 := by
  have all : longest 0 units.flatten ≤ 3 ∧ units.flatten.getLast? ≠ some 0 := by
    induction units with
    | nil => simp [longest]
    | cons u units ih =>
      obtain ⟨few, last⟩ := ih fun u hu => h u (by simp [hu])
      obtain ⟨body, code, quiet, end_⟩ := h u (by simp)
      have short : longest 0 body ≤ 2 := by
        exact Nat.le_of_not_lt fun long => quiet ((zeros_infix long).trans (infix_longest 0 body))
      have here : longest 0 u ≤ 3 := by
        rcases code with rfl | rfl <;> simp [longest] <;> omega
      have tail : u.getLast? ≠ some 0 := by
        rcases code with rfl | rfl <;> cases body <;> simp_all
      have some_ : u ≠ [] := by rcases code with rfl | rfl <;> simp
      have split_ := List.dropLast_concat_getLast some_
      rw [List.getLast?_eq_some_getLast some_] at tail
      constructor
      · rw [List.flatten_cons, ← split_, List.append_assoc, List.singleton_append,
          longest_append _ _ _ fun zero => tail (congrArg some zero), split_]
        omega
      · rw [List.flatten_cons, List.getLast?_append]
        cases e : units.flatten.getLast? with
        | none => simpa [List.getLast?_eq_some_getLast some_] using tail
        | some x => simpa [e] using last
  exact ⟨fun h => by have := longest_of_infix (n := 0) h; omega, all.2⟩

/-- **The end of a frame is found**, whatever its units contain, if at least 15 zeros follow it. -/
theorem frame_end {units : List (List UInt8)} (h : ∀ u ∈ units, Proper u) {k : Nat}
    (room : 15 ≤ k) : endOf (units.flatten ++ zeros k) = units.flatten.length := by
  obtain ⟨quiet, last⟩ := frame_quiet h
  exact finds_the_end (fun long => quiet ((zeros_infix (by decide)).trans long)) last (by omega)

/-- **The program finds 0 exactly if the card wrote nothing.** So it can tell such a failure from a
frame. -/
theorem nothing_written {units : List (List UInt8)} (h : ∀ u ∈ units, Proper u) {k : Nat}
    (room : 15 ≤ k) : endOf (units.flatten ++ zeros k) = 0 ↔ units = [] := by
  rw [frame_end h room, List.length_eq_zero_iff]
  refine ⟨fun e => ?_, fun e => by simp [e]⟩
  cases units with
  | nil => rfl
  | cons u units =>
    obtain ⟨body, code, _⟩ := h u (by simp)
    rcases code with rfl | rfl <;> simp at e

/-! ## One buffer for many frames -/

/-- The card writes to the start of the buffer. -/
def write (b data : List UInt8) : List UInt8 := data ++ b.drop data.length

/-- What the program takes out of the buffer when the card writes one frame after the other. It
clears the bytes that it has taken. -/
def deliver (b : List UInt8) : List (List UInt8) → List (List UInt8)
  | [] => []
  | data :: frames =>
    let b := write b data
    let n := endOf b
    b.take n :: deliver (zeros n ++ b.drop n) frames

/-- **Every frame comes out as it went in**, whatever their sizes, if each fits into the whole
blocks of 16 bytes. It does if it leaves 15 bytes, or if the size of the buffer is a multiple of
16. -/
theorem every_frame {size : Nat} {frames : List (List (List UInt8))}
    (proper : ∀ units ∈ frames, ∀ u ∈ units, Proper u)
    (room : ∀ units ∈ frames, units.flatten.length ≤ size / 16 * 16) :
    deliver (zeros size) (frames.map List.flatten) = frames.map List.flatten := by
  induction frames with
  | nil => rfl
  | cons units frames ih =>
    have fits := room units (by simp)
    obtain ⟨quiet, last⟩ := frame_quiet (proper units (by simp))
    have rest := ih (fun u hu => proper u (by simp [hu])) fun u hu => room u (by simp [hu])
    rw [List.map_cons]
    generalize units.flatten = data at fits quiet last
    have whole : write (zeros size) data = data ++ zeros (size - data.length) := by
      rw [write, zeros, List.drop_replicate, zeros]
    have found : endOf (data ++ zeros (size - data.length)) = data.length :=
      finds_the_end (fun long => quiet ((zeros_infix (by decide)).trans long)) last (by omega)
    have clear : zeros data.length ++ zeros (size - data.length) = zeros size := by
      rw [zeros, zeros, List.replicate_append_replicate, Nat.add_sub_cancel' (by omega), zeros]
    simp only [deliver, whole, found, List.take_left, List.drop_left, clear, rest]

/-! ## Where a unit begins -/

/-- Whether a start code begins at place `i`. -/
def begins (b : List UInt8) (i : Nat) : Bool := (b.drop i).take 3 = [0, 0, 1]

/-- The places where one fits. -/
def places (b : List UInt8) : Nat := b.length - 2

/-- One place after the other, `left` of them from `i` on. -/
def plain (b : List UInt8) : Nat → Nat → Option Nat
  | 0, _ => none
  | left + 1, i => if begins b i then some i else plain b left (i + 1)

/-- `many` places together, as long as so many are left and no start code begins there. Then, or
after `turns`, one after the other. -/
def together (b : List UInt8) (many : Nat) : Nat → Nat → Option Nat
  | 0, i => plain b (places b - i) i
  | turns + 1, i =>
    if i + many ≤ places b ∧ ∀ k < many, begins b (i + k) = false then
      together b many turns (i + many)
    else plain b (places b - i) i

theorem plain_skips {b : List UInt8} {many i : Nat} (left : Nat)
    (none_ : ∀ k < many, begins b (i + k) = false) :
    plain b (many + left) i = plain b left (i + many) := by
  induction many generalizing i with
  | zero => simp
  | succ many ih =>
    have here : begins b i = false := none_ 0 (by omega)
    have rest := ih (i := i + 1) fun k hk => by
      have := none_ (k + 1) (by omega)
      rwa [show i + 1 + k = i + (k + 1) by omega]
    rw [show many + 1 + left = many + left + 1 by omega, plain, here]
    simp only [Bool.false_eq_true, ite_false, rest]
    rw [show i + 1 + many = i + (many + 1) by omega]

/-- **Both ways find the same start code**, the first one, however many places are looked at
together. -/
theorem same_code (b : List UInt8) (many turns : Nat) :
    together b many turns 0 = plain b (places b) 0 := by
  have (i : Nat) : together b many turns i = plain b (places b - i) i := by
    induction turns generalizing i with
    | zero => rfl
    | succ turns ih =>
      rw [together]
      split
      · next h =>
        rw [ih, ← plain_skips _ h.2]
        rw [show many + (places b - (i + many)) = places b - i by omega]
      · rfl
  exact this 0

/-! ## Nothing of that can be left out -/

/-- With 14 zeros behind the data, their last byte can be lost. -/
example : endOf (List.replicate 17 1 ++ zeros 14) = 16 := by decide +kernel

/-- If the buffer is not clear, a short frame gets the end of what was there before. -/
example : endOf (write (write (zeros 64) (List.replicate 40 1)) [1]) = 40 := by decide +kernel

/-- Zeros between two units, which the standard allows, would hide the second one. -/
example : endOf ([1] ++ zeros 40 ++ [1] ++ zeros 16) = 1 := by decide +kernel

end Latch.Scan

#print axioms Latch.Scan.zeros_behind
#print axioms Latch.Scan.finds_the_end
#print axioms Latch.Scan.frame_quiet
#print axioms Latch.Scan.frame_end
#print axioms Latch.Scan.nothing_written
#print axioms Latch.Scan.every_frame
#print axioms Latch.Scan.same_code
