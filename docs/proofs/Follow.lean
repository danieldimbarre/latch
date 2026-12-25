/-!
# Every frame follows the one before

Model of `references` and `Order::next` (`crates/intel/src/order.rs`), of the slice header
(`crates/intel/src/headers.rs`) and of a decoder by the rules of H.265. A frame is predicted from
the one before it and from the newest anchors, from `count` pictures at most. In the encoder every
eighth frame is an anchor, counted from the key frame, and `count` is 3. The pictures lie in a pool
of textures. The slice header names those that the decoder has to keep, and the decoder forgets
every other one. The card works through the frames in order.

Proven for recordings of any length, with key frames at any place, for any choice of anchors and any
`count`:

* `needed`, `length_before`: what this frame or a later one needs of the pictures so far is exactly
  what this frame is predicted from. That is `count` pictures at most.
* `never_fails`: with `count + 1` textures the encoder always finds the pictures that it needs and a
  texture to write. The card reads the right picture from every texture. The decoder has every
  picture that a header names, predicts from the same ones in the same order, has room for each
  frame with a memory of `count + 1` pictures, and shows each frame before the next one comes.
* `names_what_stays`: a header names exactly the pictures in the pool, and its frame uses all of
  them.
* `texture_is_free`: the texture for a new frame never holds a picture that this frame or a later
  one needs.
* `whole_next`: a few digits of the number of a frame are enough in the header, however far away the
  key frame is.

And for the encoder:

* `encoder_never_fails`: 4 textures, a memory of 4 pictures and no frame that waits to be shown.
* `fewest`: no program can do with 3 textures, whatever textures it takes.
* `without_search`: the formula in `references`.

What the card writes into a texture and what a slice contains is not part of the model, and neither
are lost frames. `Expected.lean` compares the model with the program.
-/

namespace Latch.Follow

/-! ## The plan -/

structure Rule where
  /-- Which frames are anchors. The key frame is number 0. -/
  anchor : Nat → Bool
  /-- How many pictures a frame is predicted from at most. -/
  count : Nat

/-- The anchors before frame `n`, the newest first. -/
def anchors (r : Rule) : Nat → List Nat
  | 0 => []
  | n + 1 => if r.anchor n then n :: anchors r n else anchors r n

/-- What frame `n` is predicted from: the one before, then the newest anchors. Nothing for a key
frame. -/
def before (r : Rule) : Nat → List Nat
  | 0 => []
  | n + 1 => n :: ((anchors r (n + 1)).filter (· ≠ n)).take (r.count - 1)

/-- Earlier pictures that stay for the frames after `n`. -/
def keep (r : Rule) (n : Nat) : List Nat := (anchors r n).take (r.count - 1)

theorem lt_of_mem_anchors {r : Rule} {n p : Nat} (h : p ∈ anchors r n) : p < n := by
  induction n with
  | zero => simp [anchors] at h
  | succ n ih =>
    rw [anchors] at h
    split at h
    · rcases List.mem_cons.mp h with rfl | h
      · omega
      · have := ih h; omega
    · have := ih h; omega

/-- The next frame is predicted from this one and from what stays. -/
theorem before_succ (r : Rule) (n : Nat) : before r (n + 1) = n :: keep r n := by
  have same : (anchors r n).filter (· ≠ n) = anchors r n :=
    List.filter_eq_self.mpr fun p hp => by
      have := lt_of_mem_anchors hp
      simp only [ne_eq, decide_eq_true_eq]
      omega
  rw [before, keep, anchors]
  split
  · rw [List.filter_cons_of_neg (by simp), same]
  · rw [same]

theorem keep_sublist (r : Rule) (n : Nat) : (keep r n).Sublist (before r n) := by
  cases n with
  | zero => simp [keep, anchors]
  | succ n =>
    rw [before_succ, keep, keep, anchors]
    split
    · cases r.count - 1 with
      | zero => simp
      | succ k => exact (List.take_sublist_take_left (by omega)).cons_cons n
    · exact List.sublist_cons_self _ _

theorem anchors_descending (r : Rule) (n : Nat) : (anchors r n).Pairwise (· > ·) := by
  induction n with
  | zero => simp [anchors]
  | succ n ih =>
    rw [anchors]
    split
    · exact List.pairwise_cons.mpr ⟨fun p hp => lt_of_mem_anchors hp, ih⟩
    · exact ih

/-- The newest first, and every one older than the frame itself. -/
theorem descending (r : Rule) (n : Nat) : (n :: before r n).Pairwise (· > ·) := by
  cases n with
  | zero => simp [before]
  | succ n =>
    have old : ∀ p ∈ keep r n, p < n := fun p hp => lt_of_mem_anchors (List.mem_of_mem_take hp)
    rw [before_succ]
    simp only [List.pairwise_cons, List.mem_cons]
    refine ⟨?_, old, (anchors_descending r n).sublist (List.take_sublist _ _)⟩
    rintro p (rfl | hp)
    · omega
    · have := old p hp; omega

theorem length_before (r : Rule) (n : Nat) (some_ : 1 ≤ r.count) :
    (before r n).length ≤ r.count := by
  cases n with
  | zero => simp [before]
  | succ n =>
    rw [before_succ, List.length_cons, keep, List.length_take]
    omega

/-- **What frame `n` or a later one needs of the pictures before `n` is exactly what frame `n` is
predicted from.** So at most `count` pictures have to stay, and none stays for nothing. -/
theorem needed (r : Rule) {n p : Nat} (old : p < n) :
    (∃ m, n ≤ m ∧ p ∈ before r m) ↔ p ∈ before r n := by
  refine ⟨fun ⟨m, hm, h⟩ => ?_, fun h => ⟨n, Nat.le_refl n, h⟩⟩
  obtain ⟨d, rfl⟩ := Nat.exists_eq_add_of_le hm
  induction d with
  | zero => exact h
  | succ d ih =>
    rw [show n + (d + 1) = (n + d) + 1 by omega, before_succ] at h
    rcases List.mem_cons.mp h with rfl | h
    · omega
    · exact ih (by omega) ((keep_sublist r _).mem h)

/-! ## The encoder -/

structure Limits where
  /-- Textures for reconstructed pictures. -/
  textures : Nat
  /-- Pictures that the memory of the decoder holds, by the sequence header. -/
  memory : Nat
  /-- Pictures that may wait to be shown, by the sequence header. -/
  waiting : Nat
  /-- The header carries the number of a frame modulo this. -/
  digits : Nat

/-- What goes into the slice header and to the card. -/
structure Written where
  key : Bool
  low : Nat
  /-- The reference set: how far each picture lies from the one before it, less one, and whether
  this frame is predicted from it. -/
  set : List (Nat × Bool)
  /-- How many entries each list has. -/
  count : Nat
  /-- The textures of both lists, which are the same, and the one that the card writes. -/
  read : List Nat
  texture : Nat
  deriving DecidableEq, Repr

/-- The texture of a picture in the pool. -/
def place (pool : List (Nat × Nat)) (p : Nat) : Option Nat := (pool.find? (·.1 == p)).map (·.2)

def insert (p : Nat) : List Nat → List Nat
  | [] => [p]
  | q :: rest => if q < p then p :: q :: rest else q :: insert p rest

/-- The newest first. -/
def sort (l : List Nat) : List Nat := l.foldr insert []

/-- How far each picture lies from the one before it, less one. `none` if it does not lie before it,
since the header has no code for that. -/
def distances : Nat → List Nat → Option (List Nat)
  | _, [] => some []
  | n, p :: rest => if p < n then (distances p rest).map ((n - p - 1) :: ·) else none

/-- `Order::next` and `Stream::frame` for frame `n`. A picture in the pool has a number and a
texture. `none` stands for an `expect` that fails. -/
def encode (r : Rule) (l : Limits) (pool : List (Nat × Nat)) (n : Nat) :
    Option (Written × List (Nat × Nat)) := do
  let read ← (before r n).mapM (place pool)
  let texture ← (List.range l.textures).find? fun t => !pool.any (·.2 == t)
  let used (p : Nat) := (before r n).contains p
  let names := sort ((pool.map (·.1)).filter fun p => used p || (keep r n).contains p)
  let far ← distances n names
  some (
    { key := n == 0, low := n % l.digits, set := far.zip (names.map used), count := read.length,
      read, texture },
    pool.filter (fun q => (keep r n).contains q.1) ++ [(n, texture)])

/-! ## The decoder -/

/-- A picture in the memory of the decoder. -/
structure Stored where
  number : Nat
  /-- Marked as used for reference. -/
  reference : Bool
  /-- Still to be shown. -/
  waits : Bool
  deriving DecidableEq, Repr

structure Decoder where
  memory : List Stored
  /-- The number of the last frame. -/
  last : Nat
  /-- What was shown since the last frame came. -/
  shown : List Nat
  deriving DecidableEq, Repr

/-- A number from its last digits and the number before (8.3.1). The standard also allows numbers
that go back. No frame of the encoder does that, so it counts as an error here. -/
def whole (digits last low : Nat) : Option Nat :=
  let before := last % digits
  if low < before ∧ digits / 2 ≤ before - low then some (last - before + digits + low)
  else if before < low ∧ digits / 2 < low - before then none
  else some (last - before + low)

def Written.number (digits : Nat) (f : Written) (last : Nat) : Option Nat :=
  if f.key then some 0 else whole digits last f.low

/-- The pictures of a reference set (8.3.2). `none` for a number below that of the key frame. -/
def numbers : Nat → List (Nat × Bool) → Option (List (Nat × Bool))
  | _, [] => some []
  | n, (far, used) :: rest =>
    if far < n then (numbers (n - far - 1) rest).map ((n - far - 1, used) :: ·) else none

def Decoder.waiting (d : Decoder) : List Nat := (d.memory.filter (·.waits)).map (·.number)

/-- Shows the waiting picture with the lowest number (C.5.2.4). -/
def Decoder.output (d : Decoder) : Option Decoder := do
  let p ← d.waiting.min?
  let marked := d.memory.map fun s => if s.number = p then { s with waits := false } else s
  some { d with memory := marked.filter fun s => s.reference || s.waits, shown := d.shown ++ [p] }

/-- Shows pictures as long as `full` says so. -/
def outputWhile (full : Decoder → Bool) : Nat → Decoder → Option Decoder
  | 0, d => if full d then none else some d
  | turns + 1, d => if full d then d.output.bind (outputWhile full turns) else some d

/-- One frame by the rules of H.265: its number, the reference set, room in the memory (C.5.2.2),
the lists (8.3.4) and the finished picture (C.5.2.3). A key frame empties the memory. The result has
the reference set and the list. `none` is an error. -/
def decode (l : Limits) (d : Decoder) (f : Written) : Option (Decoder × List Nat × List Nat) := do
  let n ← f.number l.digits d.last
  let set ← numbers n f.set
  let names := set.map (·.1)
  guard (names.all fun p => d.memory.any fun s => s.number == p && s.reference)
  let marked := d.memory.map fun s => { s with reference := names.contains s.number }
  let full (d : Decoder) := if f.key then !d.memory.isEmpty else
    decide (l.waiting < d.waiting.length) || decide (l.memory ≤ d.memory.length)
  let d ← outputWhile full l.memory ⟨marked.filter fun s => s.reference || s.waits, n, []⟩
  let list := ((set.filter (·.2)).map (·.1)).take f.count
  let d ← outputWhile (fun d => decide (l.waiting < d.waiting.length)) l.memory
    { d with memory := d.memory ++ [⟨n, true, true⟩] }
  some (d, names, list)

/-! ## Both together -/

structure State where
  /-- Frames of the recording before the last key frame. -/
  first : Nat
  /-- The number of the next frame, counted from that key frame. -/
  next : Nat
  pool : List (Nat × Nat)
  /-- Which frame of the recording each texture holds. -/
  held : Nat → Option Nat
  decoder : Decoder

def start : State := ⟨0, 0, [], fun _ => none, ⟨[], 0, []⟩⟩

/-- One frame. The first of a recording is always a key frame. `none` if anything goes wrong:

* The encoder lacks a picture or a texture, or a distance has no code.
* A texture holds another picture than the one that the card has to read.
* The decoder gets another number, lacks a picture that the header names, or has no room.
* The header names other pictures than those of the pool.
* The decoder predicts from other pictures than the encoder, or in another order.
* The decoder shows anything but this frame. -/
def frame (r : Rule) (l : Limits) (s : State) (key : Bool) : Option State := do
  let n := if key then 0 else s.next
  let first := if key then s.first + s.next else s.first
  let old := if n = 0 then [] else s.pool
  let (f, pool) ← encode r l old n
  guard (f.read.map s.held = (before r n).map fun p => some (first + p))
  let (decoder, names, list) ← decode l s.decoder f
  guard (decoder.last = n ∧ names = sort (old.map (·.1)) ∧ list = before r n ∧ decoder.shown = [n])
  some ⟨first, n + 1, pool, fun t => if t = f.texture then some (first + n) else s.held t, decoder⟩

/-- A recording. Every frame says whether it is a key frame. -/
def run (r : Rule) (l : Limits) : State → List Bool → Option State
  | s, [] => some s
  | s, key :: frames => (frame r l s key).bind fun s => run r l s frames

/-- The rule of the encoder. -/
def rule : Rule := ⟨fun n => n % 8 == 0, 3⟩

/-- What the sequence header of the encoder has to say, with the fewest textures. -/
def limits : Limits := { textures := 4, memory := 4, waiting := 0, digits := 64 }

/-! ## The parts -/

/-- Taking only the members of a part of a list gives the part. -/
theorem filter_part {part l : List Nat} (h : part.Sublist l) (once : l.Nodup) :
    l.filter (part.contains ·) = part := by
  induction h with
  | slnil => rfl
  | @cons part l a h ih =>
    have ⟨new, once⟩ := List.nodup_cons.mp once
    rw [List.filter_cons_of_neg (by simpa using fun m => new (h.mem m)), ih once]
  | @cons_cons part l a h ih =>
    have ⟨new, once⟩ := List.nodup_cons.mp once
    have same : l.filter ((a :: part).contains ·) = l.filter (part.contains ·) :=
      List.filter_congr fun p hp => by
        have : p ≠ a := fun e => new (e ▸ hp)
        simp [this]
    rw [List.filter_cons_of_pos (by simp), same, ih once]

/-- Sorting pictures that lie in the pool in the order of their age. -/
theorem sort_reverse {l : List Nat} (h : l.Pairwise (· > ·)) : sort l.reverse = l := by
  have insert_last (p : Nat) (l : List Nat) (old : ∀ q ∈ l, p < q) : insert p l = l ++ [p] := by
    induction l with
    | nil => rfl
    | cons q l ih =>
      have := old q (by simp)
      rw [insert, ite_eq_right (by omega), ih fun q hq => old q (by simp [hq])]
      rfl
  have all (l : List Nat) (h : l.Pairwise (· < ·)) : sort l = l.reverse := by
    induction l with
    | nil => rfl
    | cons p l ih =>
      have ⟨old, h⟩ := List.pairwise_cons.mp h
      show insert p (sort l) = _
      rw [ih h, insert_last p _ (by simpa using old), List.reverse_cons]
  rw [all _ (List.pairwise_reverse.mpr h), List.reverse_reverse]

/-- The decoder gets back the numbers that the distances were made from. -/
theorem numbers_distances (used : Nat → Bool) {n : Nat} {l : List Nat}
    (h : (n :: l).Pairwise (· > ·)) :
    ∃ far, distances n l = some far ∧
      numbers n (far.zip (l.map used)) = some (l.map fun p => (p, used p)) := by
  induction l generalizing n with
  | nil => exact ⟨[], rfl, rfl⟩
  | cons p l ih =>
    have ⟨old, h⟩ := List.pairwise_cons.mp h
    have less : p < n := old p (by simp)
    obtain ⟨far, h1, h2⟩ := ih h
    refine ⟨(n - p - 1) :: far, by simp [distances, less, h1], ?_⟩
    simp only [List.map_cons, List.zip_cons_cons, numbers]
    rw [ite_eq_left (by omega), show n - (n - p - 1) - 1 = p by omega, h2]
    rfl

/-- The last digits are enough, since every frame follows the one before. -/
theorem whole_next {digits : Nat} (h : 2 ≤ digits) (last : Nat) :
    whole digits last ((last + 1) % digits) = some (last + 1) := by
  have small := Nat.mod_lt last (show 0 < digits by omega)
  have parts := Nat.div_add_mod last digits
  have step : (last + 1) % digits = (last % digits + 1) % digits := (Nat.mod_add_mod _ _ _).symm
  unfold whole
  by_cases full : last % digits + 1 = digits
  · rw [step, full, Nat.mod_self]
    simp only
    rw [ite_eq_left (by omega)]
    simp only [Option.some.injEq]
    omega
  · rw [step, Nat.mod_eq_of_lt (show last % digits + 1 < digits by omega)]
    simp only
    rw [ite_eq_right (by omega), ite_eq_right (by omega)]
    simp only [Option.some.injEq]
    omega

/-- There is a texture that no picture of the pool has. -/
theorem free_texture {textures : Nat} {pool : List (Nat × Nat)} (room : pool.length < textures) :
    ∃ t, ((List.range textures).find? fun t => !pool.any (·.2 == t)) = some t ∧
      ∀ q ∈ pool, q.2 ≠ t := by
  cases h : (List.range textures).find? fun t => !pool.any (·.2 == t) with
  | some t =>
    have := List.find?_some h
    exact ⟨t, rfl, by simpa using this⟩
  | none =>
    have all := List.find?_eq_none.mp h
    have : (List.range textures).length ≤ (pool.map (·.2)).length :=
      List.nodup_range.length_le_of_subset fun t ht => by simpa using all t ht
    simp only [List.length_range, List.length_map] at this
    omega

/-- Reading the pictures of a list from their textures. -/
theorem reads {pool : List (Nat × Nat)} {held : Nat → Option Nat} {first : Nat}
    (h : ∀ q ∈ pool, held q.2 = some (first + q.1)) {l : List Nat}
    (all : ∀ p ∈ l, p ∈ pool.map (·.1)) :
    ∃ read, l.mapM (place pool) = some read ∧ read.length = l.length ∧
      read.map held = l.map fun p => some (first + p) := by
  induction l with
  | nil => exact ⟨[], by simp⟩
  | cons p l ih =>
    obtain ⟨read, h1, h2, h3⟩ := ih fun p hp => all p (by simp [hp])
    obtain ⟨q, hq, rfl⟩ := List.mem_map.mp (all p (by simp))
    have : (pool.find? (·.1 == q.1)).isSome := List.find?_isSome.mpr ⟨q, hq, by simp⟩
    obtain ⟨u, hu⟩ := Option.isSome_iff_exists.mp this
    have same : u.1 = q.1 := by simpa using List.find?_some hu
    refine ⟨u.2 :: read, by simp [place, hu, h1], by simp [h2], ?_⟩
    simp [h3, h u (List.mem_of_find?_eq_some hu), same]

/-! ## Nothing goes wrong -/

theorem encode_good {r : Rule} {l : Limits} {pool : List (Nat × Nat)} {held : Nat → Option Nat}
    {first n : Nat} (some_ : 1 ≤ r.count) (textures : r.count < l.textures)
    (stay : pool.map (·.1) = (before r n).reverse)
    (h : ∀ q ∈ pool, held q.2 = some (first + q.1)) :
    ∃ f pool', encode r l pool n = some (f, pool') ∧ f.key = (n == 0) ∧ f.low = n % l.digits ∧
      f.count = (before r n).length ∧ numbers n f.set = some ((before r n).map fun p => (p, true)) ∧
      f.read.map held = (before r n).map (fun p => some (first + p)) ∧
      (∀ q ∈ pool, q.2 ≠ f.texture) ∧
      pool' = pool.filter (fun q => (keep r n).contains q.1) ++ [(n, f.texture)] := by
  have size : pool.length = (before r n).length := by
    simpa using congrArg List.length stay
  obtain ⟨read, r1, r2, r3⟩ := reads h (l := before r n) fun p hp => by rw [stay]; simpa using hp
  obtain ⟨texture, t1, t2⟩ := free_texture
    (Nat.lt_of_le_of_lt (size ▸ length_before r n some_) textures)
  have all : (pool.map (·.1)).filter (fun p => (before r n).contains p || (keep r n).contains p) =
      (before r n).reverse := by
    rw [stay]
    exact List.filter_eq_self.mpr fun p hp => by simp [List.mem_reverse.mp hp]
  have order := descending r n
  obtain ⟨far, d1, d2⟩ := numbers_distances (before r n).contains order
  refine ⟨⟨n == 0, n % l.digits, far.zip ((before r n).map (before r n).contains), read.length,
    read, texture⟩, _, ?_, rfl, rfl, r2, ?_, r3, t2, rfl⟩
  · simp only [encode, r1, t1, all, sort_reverse (List.pairwise_cons.mp order).2, d1,
      Option.bind_eq_bind, Option.bind_some]
  · rw [d2]
    exact congrArg some (List.map_congr_left fun p hp => by simp [hp])

/-- The memory of the decoder before frame `n`: what the last frame was predicted from, and that
frame. -/
def past (r : Rule) : Nat → List Nat
  | 0 => []
  | n + 1 => (before r n).reverse ++ [n]

/-- Pictures that are used for reference and were shown. -/
def shown (l : List Nat) : List Stored := l.map fun p => ⟨p, true, false⟩

theorem waiting_shown (l : List Nat) (n : Nat) (s : List Nat) :
    (⟨shown l, n, s⟩ : Decoder).waiting = [] := by
  simp [Decoder.waiting, shown, List.filter_map]

theorem outputWhile_stop {full : Decoder → Bool} {d : Decoder} (h : full d = false)
    (turns : Nat) : outputWhile full turns d = some d := by
  cases turns <;> simp [outputWhile, h]

/-- A frame that comes to pictures which were all shown is shown at once. -/
theorem output_new {l : List Nat} {n : Nat} (old : ∀ p ∈ l, p ≠ n) :
    (⟨shown l ++ [⟨n, true, true⟩], n, []⟩ : Decoder).output =
      some ⟨shown (l ++ [n]), n, [n]⟩ := by
  have waits : (⟨shown l ++ [⟨n, true, true⟩], n, []⟩ : Decoder).waiting = [n] := by
    simp [Decoder.waiting, shown, List.filter_map]
  have marked : (shown l).map (fun s => if s.number = n then { s with waits := false } else s) =
      shown l := by
    simp only [shown, List.map_map]
    exact List.map_congr_left fun p hp => by simp [old p hp]
  have all (l : List Nat) : (shown l).filter (fun s => s.reference || s.waits) = shown l :=
    List.filter_eq_self.mpr fun s hs => by
      obtain ⟨p, _, rfl⟩ := List.mem_map.mp hs
      rfl
  have last : shown l ++ [⟨n, true, false⟩] = shown (l ++ [n]) := by simp [shown]
  simp only [Decoder.output, waits, List.min?_singleton, Option.bind_eq_bind, Option.bind_some,
    List.map_append, marked, List.map_cons, List.map_nil, ite_true, last, all, List.nil_append]

/-- The reference set leaves exactly the pictures that the header names. -/
theorem marked_good {r : Rule} {n : Nat} {memory : List Stored}
    (h : n = 0 ∧ (∀ s ∈ memory, s.waits = false) ∨ memory = shown (past r n)) :
    ((memory.map fun s => { s with reference := (before r n).contains s.number }).filter
      fun s => s.reference || s.waits) = shown (before r n).reverse := by
  rcases h with ⟨rfl, h⟩ | rfl
  · refine List.filter_eq_nil_iff.mpr fun s hs => ?_
    obtain ⟨t, ht, rfl⟩ := List.mem_map.mp hs
    simp [before, h t ht]
  · cases n with
    | zero => rfl
    | succ n =>
      have part := (keep_sublist r n).cons_cons n
      have once : (n :: before r n).Nodup :=
        (descending r n).imp fun h => by omega
      have stay : (past r (n + 1)).filter (before r (n + 1)).contains =
          (before r (n + 1)).reverse := by
        rw [past, ← List.reverse_cons, List.filter_reverse, before_succ, filter_part part once]
      rw [← stay, shown, shown, List.map_map, List.filter_map]
      simp only [Function.comp_def, Bool.or_false]
      exact List.map_congr_left fun p hp => by
        have := (List.mem_filter.mp hp).2
        simp_all

theorem named_there {r : Rule} {n p : Nat} (h : p ∈ before r n) : p ∈ past r n := by
  cases n with
  | zero => exact h
  | succ n =>
    rw [before_succ] at h
    rcases List.mem_cons.mp h with rfl | h
    · simp [past]
    · simp [past, (keep_sublist r n).mem h]

theorem decode_good {r : Rule} {l : Limits} {d : Decoder} {f : Written} {n : Nat}
    (some_ : 1 ≤ r.count) (memory : r.count < l.memory) (waiting : l.waiting = 0)
    (digits : 2 ≤ l.digits)
    (h : n = 0 ∧ (∀ s ∈ d.memory, s.waits = false) ∨ n = d.last + 1 ∧ d.memory = shown (past r n))
    (key : f.key = (n == 0)) (low : f.low = n % l.digits) (count : f.count = (before r n).length)
    (set : numbers n f.set = some ((before r n).map fun p => (p, true))) :
    decode l d f = some (⟨shown (past r (n + 1)), n, [n]⟩, before r n, before r n) := by
  have number : f.number l.digits d.last = some n := by
    rw [Written.number, key, low]
    rcases h with ⟨rfl, _⟩ | ⟨rfl, _⟩
    · rfl
    · exact whole_next digits d.last
  have names : ((before r n).map fun p => (p, true)).map (·.1) = before r n := by
    simp [Function.comp_def]
  have list : ((((before r n).map fun p => (p, true)).filter (·.2)).map (·.1)).take f.count =
      before r n := by
    rw [List.filter_eq_self.mpr (by simp), names, count, List.take_length]
  have there : ((before r n).all fun p => d.memory.any fun s => s.number == p && s.reference) := by
    rcases h with ⟨rfl, _⟩ | ⟨_, h⟩
    · simp [before]
    · simp only [h, List.all_eq_true, List.any_eq_true]
      exact fun p hp => ⟨_, List.mem_map_of_mem (named_there hp), by simp⟩
  have left := marked_good (r := r) (h.imp_right (·.2))
  have room : (if f.key then !(shown (before r n).reverse).isEmpty else
      decide (l.waiting < (⟨shown (before r n).reverse, n, []⟩ : Decoder).waiting.length) ||
        decide (l.memory ≤ (shown (before r n).reverse).length)) = false := by
    have := length_before r n some_
    rw [waiting_shown, key]
    cases n with
    | zero => rfl
    | succ n =>
      simp only [shown, List.length_map, List.length_reverse, List.length_nil]
      simp
      omega
  have new := output_new (l := (before r n).reverse) (n := n) fun p hp => by
    have := (List.pairwise_cons.mp (descending r n)).1 p (List.mem_reverse.mp hp)
    omega
  obtain ⟨turns, turns_⟩ := Nat.exists_eq_add_of_lt memory
  have empty (d : Decoder) (h : d.waiting = []) :
      decide (l.waiting < d.waiting.length) = false := by simp [h]
  have busy (m : List Stored) :
      decide (l.waiting < (⟨m ++ [⟨n, true, true⟩], n, []⟩ : Decoder).waiting.length) = true := by
    simp [waiting, Decoder.waiting]
  simp only [decode, number, set, names, there, left, list, Option.bind_eq_bind, Option.bind_some,
    guard, ite_true, Option.pure_def]
  rw [outputWhile_stop (by simpa using room)]
  simp only [Option.bind_some, turns_, outputWhile, busy, ite_true, new]
  rw [outputWhile_stop (empty _ (waiting_shown _ _ _))]
  rfl

/-- What holds before every frame. -/
structure Good (r : Rule) (s : State) : Prop where
  pool : s.pool.map (·.1) = (before r s.next).reverse
  right : ∀ q ∈ s.pool, s.held q.2 = some (s.first + q.1)
  memory : s.decoder.memory = shown (past r s.next)
  last : s.next = 0 ∨ s.next = s.decoder.last + 1
  /-- No frame is in two textures. -/
  once : ∀ t u k, s.held t = some k → s.held u = some k → t = u
  old : ∀ t k, s.held t = some k → k < s.first + s.next

theorem good_start (r : Rule) : Good r start :=
  ⟨rfl, by simp [start], rfl, .inl rfl, by simp [start], by simp [start]⟩

theorem good_frame {r : Rule} {l : Limits} {s : State} (some_ : 1 ≤ r.count)
    (textures : r.count < l.textures) (memory : r.count < l.memory) (waiting : l.waiting = 0)
    (digits : 2 ≤ l.digits) (h : Good r s) (key : Bool) :
    ∃ s', frame r l s key = some s' ∧ Good r s' := by
  unfold frame
  generalize hn : (if key then 0 else s.next) = n
  generalize hf : (if key then s.first + s.next else s.first) = first
  generalize ho : (if n = 0 then [] else s.pool) = old
  have place : first + n = s.first + s.next := by cases key <;> simp_all
  have same : n = 0 ∧ old = [] ∨ n ≠ 0 ∧ s.next = n ∧ s.first = first ∧ s.pool = old := by
    cases key <;> by_cases n = 0 <;> simp_all
  have pool : old.map (·.1) = (before r n).reverse := by
    rcases same with ⟨rfl, rfl⟩ | ⟨_, rfl, rfl, rfl⟩
    · rfl
    · exact h.pool
  have right : ∀ q ∈ old, s.held q.2 = some (first + q.1) := by
    rcases same with ⟨rfl, rfl⟩ | ⟨_, rfl, rfl, rfl⟩
    · simp
    · exact h.right
  obtain ⟨f, after, e, e1, e2, e3, e4, e5, e6, e7⟩ := encode_good some_ textures pool right
  have before_ : n = 0 ∧ (∀ p ∈ s.decoder.memory, p.waits = false) ∨
      n = s.decoder.last + 1 ∧ s.decoder.memory = shown (past r n) := by
    rcases same with ⟨rfl, rfl⟩ | ⟨some_, rfl, rfl, rfl⟩
    · refine .inl ⟨rfl, ?_⟩
      rw [h.memory]
      intro p hp
      obtain ⟨_, _, rfl⟩ := List.mem_map.mp hp
      rfl
    · exact .inr ⟨h.last.resolve_left some_, h.memory⟩
  have d := decode_good some_ memory waiting digits before_ e1 e2 e3 e4
  have names : sort (old.map (·.1)) = before r n := by
    rw [pool, sort_reverse (List.pairwise_cons.mp (descending r n)).2]
  refine ⟨⟨first, n + 1, after, fun t => if t = f.texture then some (first + n) else s.held t,
    ⟨shown (past r (n + 1)), n, [n]⟩⟩, ?_, ?_⟩
  · simp only [ho, e, e5, d, names, Option.bind_eq_bind, Option.bind_some, and_self, guard,
      ite_true, Option.pure_def]
  · constructor
    · have once : (before r n).Nodup :=
        (List.pairwise_cons.mp (descending r n)).2.imp fun h => by omega
      have stay : (old.filter fun q => (keep r n).contains q.1).map (·.1) = (keep r n).reverse := by
        rw [← filter_part (keep_sublist r n) once, ← List.filter_reverse, ← pool, List.filter_map]
        simp only [Function.comp_def, filter_part (keep_sublist r n) once]
      rw [e7, List.map_append, stay, before_succ, List.reverse_cons]
      rfl
    · intro q hq
      rw [e7] at hq
      rcases List.mem_append.mp hq with hq | hq
      · have hq := (List.mem_filter.mp hq).1
        simp only [e6 q hq, ite_false]
        exact right q hq
      · simp only [List.mem_singleton] at hq
        simp [hq]
    · rfl
    · exact .inr rfl
    · intro t u k ht hu
      simp only at ht hu
      split at ht <;> split at hu
      · simp_all
      · have := h.old u k hu
        simp only [Option.some.injEq] at ht
        omega
      · have := h.old t k ht
        simp only [Option.some.injEq] at hu
        omega
      · exact h.once t u k ht hu
    · intro t k ht
      simp only at ht ⊢
      split at ht
      · simp only [Option.some.injEq] at ht
        omega
      · have := h.old t k ht
        omega

theorem good_run {r : Rule} {l : Limits} (some_ : 1 ≤ r.count) (textures : r.count < l.textures)
    (memory : r.count < l.memory) (waiting : l.waiting = 0) (digits : 2 ≤ l.digits)
    (frames : List Bool) {s : State} (h : Good r s) :
    ∃ s', run r l s frames = some s' ∧ Good r s' := by
  induction frames generalizing s with
  | nil => exact ⟨s, rfl, h⟩
  | cons key frames ih =>
    obtain ⟨t, h1, h2⟩ := good_frame some_ textures memory waiting digits h key
    obtain ⟨u, h3, h4⟩ := ih h2
    exact ⟨u, by rw [run, h1, Option.bind_some, h3], h4⟩

/-- **Nothing goes wrong in a recording of any length**, with any rule for anchors and key frames at
any place. `count + 1` textures and as many pictures in the memory of the decoder are enough, and no
frame has to wait to be shown. -/
theorem never_fails {r : Rule} {l : Limits} (some_ : 1 ≤ r.count) (textures : r.count < l.textures)
    (memory : r.count < l.memory) (waiting : l.waiting = 0) (digits : 2 ≤ l.digits)
    (frames : List Bool) : ∃ s, run r l start frames = some s :=
  (good_run some_ textures memory waiting digits frames (good_start r)).imp fun _ h => h.1

/-! ## What that means for the pool -/

/-- **A header names exactly the pictures that stay**, and its frame uses all of them. -/
theorem names_what_stays {r : Rule} {l : Limits} {frames : List Bool} {s : State} {f : Written}
    {after : List (Nat × Nat)} (some_ : 1 ≤ r.count) (textures : r.count < l.textures)
    (memory : r.count < l.memory) (waiting : l.waiting = 0) (digits : 2 ≤ l.digits)
    (h : run r l start frames = some s) (e : encode r l s.pool s.next = some (f, after)) :
    numbers s.next f.set = some ((sort (s.pool.map (·.1))).map fun p => (p, true)) := by
  obtain ⟨t, h1, good⟩ := good_run some_ textures memory waiting digits frames (good_start r)
  obtain rfl : s = t := Option.some.inj (h.symm.trans h1)
  obtain ⟨g, _, e1, _, _, _, names, _⟩ := encode_good some_ textures good.pool good.right
  obtain ⟨rfl, _⟩ := Prod.mk.inj (Option.some.inj (e.symm.trans e1))
  rw [names, good.pool, sort_reverse (List.pairwise_cons.mp (descending r s.next)).2]

/-- **The texture for a new frame holds no picture that this frame or a later one needs**, up to the
next key frame, which needs none. -/
theorem texture_is_free {r : Rule} {l : Limits} {frames : List Bool} {s : State} {f : Written}
    {after : List (Nat × Nat)} {m p : Nat} (some_ : 1 ≤ r.count) (textures : r.count < l.textures)
    (memory : r.count < l.memory) (waiting : l.waiting = 0) (digits : 2 ≤ l.digits)
    (h : run r l start frames = some s) (e : encode r l s.pool s.next = some (f, after))
    (old : p < s.next) (later : s.next ≤ m) (need : p ∈ before r m) :
    s.held f.texture ≠ some (s.first + p) := by
  obtain ⟨t, h1, good⟩ := good_run some_ textures memory waiting digits frames (good_start r)
  obtain rfl : s = t := Option.some.inj (h.symm.trans h1)
  obtain ⟨g, _, e1, _, _, _, _, _, free, _⟩ := encode_good some_ textures good.pool good.right
  obtain ⟨rfl, _⟩ := Prod.mk.inj (Option.some.inj (e.symm.trans e1))
  have here : p ∈ s.pool.map (·.1) := by
    rw [good.pool]
    exact List.mem_reverse.mpr ((needed r old).mp ⟨m, later, need⟩)
  obtain ⟨q, hq, rfl⟩ := List.mem_map.mp here
  exact fun same => free q hq (good.once _ _ _ (good.right q hq) same)

/-! ## The encoder -/

/-- **The encoder**: 4 textures, and a sequence header that asks for a memory of 4 pictures and lets
none wait. -/
theorem encoder_never_fails (frames : List Bool) : ∃ s, run rule limits start frames = some s :=
  never_fails (by decide) (by decide) (by decide) rfl (by decide) frames

/-- **No program can do with fewer textures.** `place` tells the texture of every frame, chosen in
any way. No frame is written over a picture that it is predicted from. -/
theorem fewest (place : Nat → Nat) (apart : ∀ n, ∀ p ∈ before rule n, place p ≠ place n)
    {textures : Nat} (inside : ∀ n, place n < textures) : 4 ≤ textures := by
  have a := apart 10 9 (by decide)
  have b := apart 10 8 (by decide)
  have c := apart 10 0 (by decide)
  have d := apart 9 8 (by decide)
  have e := apart 9 0 (by decide)
  have f := apart 8 0 (by decide)
  have := inside 10
  have := inside 9
  have := inside 8
  have := inside 0
  omega

/-- The sequence header cannot say less than 4 pictures. If it lets one picture wait, a decoder may
hold back the first frame. -/
example : (run rule { limits with memory := 3 } start (List.replicate 11 false)).isNone ∧
    (run rule { limits with waiting := 1 } start [true]).isNone := by
  decide +kernel

/-- **The pictures without a search**: the frame before, the last anchor older than that, and the
anchor before that one. -/
theorem without_search (n : Nat) :
    before rule (n + 1) = n :: (if 1 ≤ n then [(n - 1) / 8 * 8] else []) ++
      if 9 ≤ n then [(n - 1) / 8 * 8 - 8] else [] := by
  have last (n : Nat) (h : 1 ≤ n) :
      anchors rule n = (n - 1) / 8 * 8 :: anchors rule ((n - 1) / 8 * 8) := by
    induction n with
    | zero => contradiction
    | succ n ih =>
      rw [anchors]
      by_cases a : n % 8 = 0
      · simp only [rule, a, BEq.rfl, ite_true, Nat.add_sub_cancel]
        rw [show n / 8 * 8 = n by omega]
      · simp only [rule, beq_iff_eq, a, ite_false, Nat.add_sub_cancel]
        rw [show n / 8 * 8 = (n - 1) / 8 * 8 by omega]
        exact ih (by omega)
  rw [before_succ, keep, List.cons_append]
  congr 1
  by_cases one : 1 ≤ n
  · rw [last n one]
    by_cases two : 9 ≤ n
    · rw [last ((n - 1) / 8 * 8) (by omega)]
      simp only [rule, one, two, ite_true, List.take_succ_cons, List.take_zero, List.cons_append,
        List.nil_append]
      congr 2
      omega
    · rw [show (n - 1) / 8 * 8 = 0 by omega]
      simp [anchors, rule, one, two]
  · obtain rfl : n = 0 := by omega
    rfl

end Latch.Follow

#print axioms Latch.Follow.needed
#print axioms Latch.Follow.never_fails
#print axioms Latch.Follow.names_what_stays
#print axioms Latch.Follow.texture_is_free
#print axioms Latch.Follow.whole_next
#print axioms Latch.Follow.encoder_never_fails
#print axioms Latch.Follow.fewest
#print axioms Latch.Follow.without_search
