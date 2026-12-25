/-!
# What leaves the buffer, and when

Model of `Ring::push` and `Ring::evict` (`crates/core/src/ring.rs`). With every key frame the
buffer drops the GOPs that no clip needs any more, or the oldest ones if it holds more bytes than
its limit. A clip that waits for its last picture and sound can end before the new key frame, so the
last key frame counts as the present. It waits for less than a second and key frames are two seconds
apart, so it never ends before that one.

Proven:

* `long_enough`: if the limit in bytes is not reached, dropping never shortens a clip that ends at
  the last key frame or later. The GOP that starts it and two more before it are still there. Sound
  can lie in those two, because it can run ahead of the picture, on a still screen by more than one
  GOP.
* `one_was_missing`: up to version 0.1.4 the new key frame counted as the present. Then a clip that
  ends just before it could be left with one GOP instead of two.
* `bounded`: after dropping, the bytes are within the limit, or only three GOPs are left.
* `overshoot`: until the next key frame the buffer passes the limit by at most the open GOP, unless
  only three closed GOPs are left. Those always stay, whatever their size.
* `passes_the_limit`: an example in which it does pass the limit.

Bytes are those of the log. Blocks that a clip still holds while it is written, and the rounding to
whole blocks, come on top.
-/

namespace Latch.Limit

structure Gop where
  /-- Position of the first byte. -/
  base : Nat
  /-- Time of the key frame. -/
  start : Int
  deriving DecidableEq, Repr

/-- The loop of `evict`, with `LEAD = 2`. `head` is the position of the next byte. -/
def evict (window : Int) (max head : Nat) (now : Int) : List Gop → List Gop
  | a :: b :: c :: d :: rest =>
    if window ≤ now - d.start ∨ max < head - a.base then
      evict window max head now (b :: c :: d :: rest)
    else a :: b :: c :: d :: rest
  | l => l

/-- Time of the last key frame, or `now` without one. -/
def last (now : Int) (l : List Gop) : Int := (l.getLast?.map Gop.start).getD now

/-- A key frame at `now`: drops, opens a GOP and takes `size` bytes until the next one. -/
def record (window : Int) (max head : Nat) (now : Int) (size : Nat) (l : List Gop) :
    Nat × List Gop :=
  (head + size, evict window max head (last now l) l ++ [⟨head, now⟩])

/-- Bytes of the log. -/
def used (head : Nat) : List Gop → Nat
  | [] => 0
  | g :: _ => head - g.base

/-- Either nothing is dropped, or the third GOP that is left is old enough to start a clip. -/
theorem evict_keeps (window : Int) (max head : Nat) (now : Int) (l : List Gop)
    (room : ∀ g ∈ l, head - g.base ≤ max) :
    evict window max head now l = l ∨
      ∃ a b c rest, evict window max head now l = a :: b :: c :: rest ∧ c.start ≤ now - window := by
  fun_induction evict window max head now l with
  | case1 a b c d rest full ih =>
    have := room a (by simp)
    have old : window ≤ now - d.start := by omega
    rcases ih fun g mg => room g (by simp only [List.mem_cons] at mg ⊢; exact .inr mg) with
      same | found
    · exact .inr ⟨b, c, d, rest, same, by omega⟩
    · exact .inr found
  | case2 => exact .inl rfl
  | case3 => exact .inl rfl

/-- **Dropping does not shorten a clip.** It ends at `stop`, at the last key frame or later. -/
theorem long_enough (window : Int) (max head : Nat) (now stop : Int) (size : Nat) (l : List Gop)
    (room : ∀ g ∈ l, head - g.base ≤ max) (recent : last now l ≤ stop) :
    (record window max head now size l).2 = l ++ [⟨head, now⟩] ∨
      ∃ a b c rest, (record window max head now size l).2 = a :: b :: c :: rest ∧
        c.start ≤ stop - window := by
  simp only [record]
  rcases evict_keeps window max head (last now l) l room with same | ⟨a, b, c, rest, eq, old⟩
  · exact .inl (by rw [same])
  · exact .inr ⟨a, b, c, rest ++ [⟨head, now⟩], by rw [eq]; simp, by omega⟩

/-- **The flaw that came up with this proof.** A key frame every 2 s, a replay of 8 s, a clip that
ends at 13 and a key frame at 14. The clip starts on the last GOP that began at 5 or before. If the
new key frame counts as the present, two such GOPs are left. If the last one counts, there are
three. -/
theorem one_was_missing :
    let l := [⟨0, 0⟩, ⟨1, 2⟩, ⟨2, 4⟩, ⟨3, 6⟩, ⟨4, 8⟩, ⟨5, 10⟩, ⟨6, 12⟩]
    let early := fun (kept : List Gop) => (kept.filter fun g => g.start ≤ 13 - 8).length
    early (evict 8 100 7 14 l) = 2 ∧ early (evict 8 100 7 (last 14 l) l) = 3 := by decide

/-- After dropping, the limit holds unless only three GOPs are left. -/
theorem bounded (window : Int) (max head : Nat) (now : Int) (l : List Gop) :
    used head (evict window max head now l) ≤ max ∨
      (evict window max head now l).length ≤ 3 := by
  fun_induction evict window max head now l with
  | case1 a b c d rest full ih => exact ih
  | case2 a b c d rest stay => exact .inl (by simp only [used]; omega)
  | case3 l short =>
    refine .inr ?_
    match l, short with
    | [], _ => simp
    | [_], _ => simp
    | [_, _], _ => simp
    | [_, _, _], _ => simp
    | a :: b :: c :: d :: rest, short => exact absurd rfl (short a b c d rest)

/-- The excess is at most the open GOP, unless only three closed ones are left. -/
theorem overshoot (window : Int) (max head : Nat) (now : Int) (size : Nat) (l : List Gop) :
    let (head', l') := record window max head now size l
    used head' l' ≤ max + size ∨ l'.length ≤ 4 := by
  have := bounded window max head (last now l) l
  simp only [record, List.length_append, List.length_singleton]
  rcases this with fits | few
  · match h : evict window max head (last now l) l with
    | [] => right; simp
    | g :: rest => rw [h] at fits; left; simp only [used, List.cons_append] at fits ⊢; omega
  · right; omega

/-- **The limit is not exact.** Four GOPs of 3 bytes with a limit of 12. Dropping accepts the 12
bytes, and the next GOP makes them 15. -/
theorem passes_the_limit :
    let full := [⟨0, 0⟩, ⟨3, 2⟩, ⟨6, 4⟩, ⟨9, 6⟩]
    let (head, l) := record 100 12 12 8 3 full
    used 12 full ≤ 12 ∧ 12 < used head l := by decide

end Latch.Limit

#print axioms Latch.Limit.long_enough
#print axioms Latch.Limit.one_was_missing
#print axioms Latch.Limit.bounded
#print axioms Latch.Limit.overshoot
#print axioms Latch.Limit.passes_the_limit
