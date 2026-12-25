/-!
# Writing the headers of the video

Model of `Bits` (`crates/intel/src/bits.rs`): it writes parameter sets and slice headers bit by bit
into bytes, closes them with a one, and puts a byte 3 where a start code could appear. The reader is
the one of `crates/mux/src/bitstream.rs` (`take`, `golomb`, `unescape`).

Proven, for all values and any number of fields:

* `take_field`, `readUe_ue`, `readSe_se`: a field of fixed length and both Exp-Golomb codes are read
  as they were written, whatever follows them.
* `holds_u`: `Bits::u` appends exactly the bits of its field, wherever the last byte stands.
* `Header.read_bits`: the same for whole headers, also if a field decides which fields follow.
* `unescape_escape`: taking the extra bytes out gives back the original.
* `no_start_code`: with the extra bytes, no sequence appears that the standard forbids.
* `escape_append`: the encoder can treat its header, and the card the data behind it.
* `length_escape`: the extra bytes make the data at most half longer.
* `read_unit`, `unit_clean`: all steps together. A reader finds every unit and every value in it.

`slice` is the table of the slice header in the standard. `Expected.lean` compares it with the
headers of the program.

Numbers have no limit here and 32 bits in the program. `length_ue` and `number_fits` tell from which
value on that would matter. Whether the values are the right ones for the picture is not part of
this.
-/

namespace Latch.Bits

/-! ## Numbers as bits -/

/-- The `n` lowest bits of `v`, the highest first. -/
def field : Nat → Nat → List Bool
  | 0, _ => []
  | n + 1, v => v.testBit n :: field n v

/-- Reads `n` bits behind those that are already in `value`. -/
def take : Nat → Nat → List Bool → Option (Nat × List Bool)
  | 0, value, bits => some (value, bits)
  | _ + 1, _, [] => none
  | n + 1, value, b :: bits => take n (2 * value + b.toNat) bits

theorem low_bits (n v : Nat) : v % 2 ^ (n + 1) = (v.testBit n).toNat * 2 ^ n + v % 2 ^ n := by
  rw [Nat.mod_pow_succ, Nat.testBit_eq_decide_div_mod_eq]
  have : v / 2 ^ n % 2 < 2 := Nat.mod_lt _ (by decide)
  by_cases h : v / 2 ^ n % 2 = 1
  · simp [h]; omega
  · have : v / 2 ^ n % 2 = 0 := by omega
    simp [this]

theorem take_from (n v value : Nat) (rest : List Bool) :
    take n value (field n v ++ rest) = some (value * 2 ^ n + v % 2 ^ n, rest) := by
  induction n generalizing value with
  | zero => simp [take, field, Nat.mod_one]
  | succ n ih =>
    rw [field, List.cons_append, take, ih, low_bits, Nat.pow_succ]
    congr 2
    grind

/-- **A field of fixed length is read as it was written**, whatever follows. -/
theorem take_field {n v : Nat} (h : v < 2 ^ n) (rest : List Bool) :
    take n 0 (field n v ++ rest) = some (v, rest) := by
  simp [take_from, Nat.mod_eq_of_lt h]

theorem length_field (n v : Nat) : (field n v).length = n := by
  induction n with
  | zero => rfl
  | succ n ih => simp [field, ih]

theorem field_zero (n : Nat) : field n 0 = List.replicate n false := by
  induction n with
  | zero => rfl
  | succ n ih => simp [field, ih, List.replicate_succ]

/-! ## Exp-Golomb codes -/

/-- `ue(v)`: as many zeros as `v + 1` has bits behind its first one, then `v + 1`. -/
def ue (v : Nat) : List Bool :=
  let n := (v + 1).log2
  field n 0 ++ field (n + 1) (v + 1)

/-- Counts the zeros before the next one, and takes that one too. -/
def zeros : List Bool → Option (Nat × List Bool)
  | [] => none
  | true :: bits => some (0, bits)
  | false :: bits => (zeros bits).map fun (n, bits) => (n + 1, bits)

def readUe (bits : List Bool) : Option (Nat × List Bool) := do
  let (n, bits) ← zeros bits
  let (low, bits) ← take n 0 bits
  some (2 ^ n + low - 1, bits)

theorem zeros_replicate (n : Nat) (rest : List Bool) :
    zeros (List.replicate n false ++ true :: rest) = some (n, rest) := by
  induction n with
  | zero => rfl
  | succ n ih => simp [List.replicate_succ, zeros, ih]

theorem ue_eq (v : Nat) :
    ue v = List.replicate (v + 1).log2 false ++ true :: field (v + 1).log2 (v + 1) := by
  simp [ue, field_zero, field, Nat.testBit_log2]

/-- **An Exp-Golomb code is read as it was written**, whatever follows. -/
theorem readUe_ue (v : Nat) (rest : List Bool) : readUe (ue v ++ rest) = some (v, rest) := by
  have low : 2 ^ (v + 1).log2 ≤ v + 1 := Nat.log2_self_le (by omega)
  have high : v + 1 < 2 ^ ((v + 1).log2 + 1) := Nat.lt_log2_self
  have : (v + 1) % 2 ^ (v + 1).log2 = v + 1 - 2 ^ (v + 1).log2 := by
    rw [Nat.mod_eq_sub_mod low, Nat.mod_eq_of_lt]
    rw [Nat.pow_succ] at high
    omega
  simp only [ue_eq, List.append_assoc, List.cons_append, readUe, zeros_replicate, take_from, this,
    Option.bind_eq_bind, Option.bind_some]
  congr 2
  omega

/-- A value below `2 ^ 32 - 1` needs at most 32 bits behind its zeros, so `Bits::ue` stays within 32
bits. -/
theorem length_ue {v : Nat} (h : v + 1 < 2 ^ 32) : (v + 1).log2 + 1 ≤ 32 :=
  (Nat.log2_lt (by omega)).mpr h

/-- `se(v)`: 0, 1, -1, 2, -2, … are numbered 0, 1, 2, 3, 4, … -/
def number (v : Int) : Nat := if 0 < v then 2 * v.toNat - 1 else 2 * v.natAbs

def unnumber (n : Nat) : Int := if n % 2 = 1 then (n + 1) / 2 else -(n / 2)

theorem unnumber_number (v : Int) : unnumber (number v) = v := by
  unfold unnumber number
  split <;> split <;> omega

/-- Below `2 ^ 31` the number stays in the range of `length_ue`. -/
theorem number_fits {v : Int} (h : v.natAbs < 2 ^ 31) : number v + 1 < 2 ^ 32 := by
  unfold number
  split <;> omega

def se (v : Int) : List Bool := ue (number v)

def readSe (bits : List Bool) : Option (Int × List Bool) :=
  (readUe bits).map fun (n, bits) => (unnumber n, bits)

/-- **The same for numbers with a sign.** -/
theorem readSe_se (v : Int) (rest : List Bool) : readSe (se v ++ rest) = some (v, rest) := by
  simp [readSe, se, readUe_ue, unnumber_number]

/-! ## The bytes of the program -/

/-- `Bits` in the program: the bytes so far, and how many bits of the last one are free. -/
structure Writer where
  bytes : List UInt8
  free : Nat
  deriving DecidableEq, Repr

/-- `*bytes.last_mut().unwrap() |= x`. -/
def orLast : List UInt8 → UInt8 → List UInt8
  | [], _ => []
  | [b], x => [b ||| x]
  | b :: c :: bytes, x => b :: orLast (c :: bytes) x

/-- One turn of the loop in `Bits::u`. -/
def Writer.bit (w : Writer) (b : Bool) : Writer :=
  let w := if w.free = 0 then ⟨w.bytes ++ [0], 8⟩ else w
  ⟨orLast w.bytes (b.toUInt8 <<< UInt8.ofNat (w.free - 1)), w.free - 1⟩

/-- `Bits::u`. -/
def Writer.u : Writer → Nat → Nat → Writer
  | w, 0, _ => w
  | w, n + 1, v => (w.bit (v.testBit n)).u n v

/-- All bits of some bytes. -/
def bitsOf (bytes : List UInt8) : List Bool := bytes.flatMap fun b => field 8 b.toNat

/-- The bytes are the bits `bits`, and zeros in the places that are free. -/
def Writer.Holds (w : Writer) (bits : List Bool) : Prop :=
  bitsOf w.bytes = bits ++ List.replicate w.free false ∧ w.free < 8

theorem field_congr {n x y : Nat} (h : ∀ i < n, x.testBit i = y.testBit i) :
    field n x = field n y := by
  induction n with
  | zero => rfl
  | succ n ih => simp [field, h n (by omega), ih fun i hi => h i (by omega)]

theorem field_add (a b v : Nat) : field (a + b) v = field a (v >>> b) ++ field b v := by
  induction a with
  | zero => simp [field]
  | succ a ih =>
    rw [show a + 1 + b = a + b + 1 by omega, field, field, ih, Nat.testBit_shiftRight,
      Nat.add_comm b a, List.cons_append]

theorem bitsOf_concat (bytes : List UInt8) (x : UInt8) :
    bitsOf (bytes ++ [x]) = bitsOf bytes ++ field 8 x.toNat := by
  simp [bitsOf]

theorem orLast_concat (bytes : List UInt8) (x y : UInt8) :
    orLast (bytes ++ [x]) y = bytes ++ [x ||| y] := by
  induction bytes with
  | nil => rfl
  | cons b bytes ih => cases bytes <;> simp_all [orLast]

theorem testBit_bool (b : Bool) (i : Nat) : b.toNat.testBit i = (b && i == 0) := by
  cases b <;> cases i <;> simp [Nat.testBit_succ]

/-- Setting the highest free bit of the last byte adds this bit. -/
theorem bits_orLast {bytes : List UInt8} {x : UInt8} {bits : List Bool} {f : Nat} (hf : f < 8)
    (h : bitsOf (bytes ++ [x]) = bits ++ List.replicate (f + 1) false) (b : Bool) :
    bitsOf (bytes ++ [x ||| b.toUInt8 <<< UInt8.ofNat f]) =
      bits ++ [b] ++ List.replicate f false := by
  have new : (x ||| b.toUInt8 <<< UInt8.ofNat f).toNat = x.toNat ||| b.toNat <<< f := by
    have : f = 0 ∨ f = 1 ∨ f = 2 ∨ f = 3 ∨ f = 4 ∨ f = 5 ∨ f = 6 ∨ f = 7 := by omega
    rw [UInt8.toNat_or]
    congr 1
    rcases this with h | h | h | h | h | h | h | h <;> subst h <;> cases b <;> rfl
  have split (v : Nat) : field 8 v = field (7 - f) (v >>> (f + 1)) ++ field (f + 1) v := by
    rw [← field_add]
    congr 1
    omega
  rw [bitsOf_concat, split, ← List.append_assoc] at h
  obtain ⟨h1, h2⟩ := List.append_inj' h (by simp [length_field])
  rw [field, List.replicate_succ, List.cons.injEq] at h2
  have high : field (7 - f) ((x.toNat ||| b.toNat <<< f) >>> (f + 1)) =
      field (7 - f) (x.toNat >>> (f + 1)) := field_congr fun i _ => by
    simp [Nat.testBit_shiftRight, Nat.testBit_shiftLeft, testBit_bool]
    omega
  have low : field f (x.toNat ||| b.toNat <<< f) = field f x.toNat := field_congr fun i hi => by
    simp [Nat.testBit_shiftLeft]
    omega
  have here : (x.toNat ||| b.toNat <<< f).testBit f = b := by
    cases b <;> simp [Nat.testBit_shiftLeft, h2.1]
  rw [bitsOf_concat, split, new, high, field, low, here, h2.2, ← List.append_assoc, h1]
  simp

theorem holds_bit {w : Writer} {bits : List Bool} (h : w.Holds bits) (b : Bool) :
    (w.bit b).Holds (bits ++ [b]) := by
  obtain ⟨bytes, free⟩ := w
  obtain ⟨h, hf⟩ := h
  cases free with
  | zero =>
    have := bits_orLast (bytes := bytes) (x := 0) (bits := bits) (f := 7) (by omega)
      (by rw [bitsOf_concat, h]; simp [field_zero]) b
    simpa [Writer.bit, Writer.Holds, orLast_concat] using this
  | succ f =>
    rcases List.eq_nil_or_concat bytes with hb | ⟨bytes, x, hb⟩
    · subst hb
      simp [bitsOf, List.replicate_succ] at h
    · subst hb
      rw [List.concat_eq_append] at h ⊢
      have := bits_orLast (by simp at hf; omega) h b
      refine ⟨?_, by simp [Writer.bit]; simp at hf; omega⟩
      simpa [Writer.bit, orLast_concat] using this

/-- **`Bits::u` appends exactly the bits of the field**, wherever the last byte stands. -/
theorem holds_u {w : Writer} {bits : List Bool} (h : w.Holds bits) (n v : Nat) :
    (w.u n v).Holds (bits ++ field n v) := by
  induction n generalizing w bits with
  | zero => simpa [Writer.u, field] using h
  | succ n ih => simpa [Writer.u, field] using ih (holds_bit h (v.testBit n))

/-- `Bits::len` is the number of bits written. -/
theorem holds_len {w : Writer} {bits : List Bool} (h : w.Holds bits) :
    8 * w.bytes.length - w.free = bits.length := by
  have (bytes : List UInt8) : (bitsOf bytes).length = 8 * bytes.length := by
    induction bytes with
    | nil => rfl
    | cons b bytes ih =>
      simp only [bitsOf, List.flatMap_cons, List.length_append, length_field, List.length_cons] at *
      omega
  have := this w.bytes
  rw [h.1] at this
  simp at this
  omega

/-- `Bits::ue`. -/
def Writer.ue (w : Writer) (v : Nat) : Writer :=
  let n := (v + 1).log2
  (w.u n 0).u (n + 1) (v + 1)

/-- `Bits::end`, which writes a one and leaves the rest of the byte zero. -/
def Writer.close (w : Writer) : List UInt8 := (w.u 1 1).bytes

theorem holds_ue {w : Writer} {bits : List Bool} (h : w.Holds bits) (v : Nat) :
    (w.ue v).Holds (bits ++ ue v) := by
  simpa [Writer.ue, ue] using holds_u (holds_u h (v + 1).log2 0) ((v + 1).log2 + 1) (v + 1)

theorem bits_close {w : Writer} {bits : List Bool} (h : w.Holds bits) :
    ∃ k < 8, bitsOf w.close = bits ++ true :: List.replicate k false :=
  ⟨_, (holds_u h 1 1).2, by simpa [Writer.close, field] using (holds_u h 1 1).1⟩

/-- The last byte holds the one, so it is never zero. -/
theorem close_ends {w : Writer} {bits : List Bool} (h : w.Holds bits) :
    ∃ bytes x, w.close = bytes ++ [x] ∧ x ≠ 0 := by
  obtain ⟨k, hk, e⟩ := bits_close h
  rcases List.eq_nil_or_concat w.close with hc | ⟨bytes, x, hc⟩
  · simp [hc, bitsOf] at e
  · rw [List.concat_eq_append] at hc
    refine ⟨bytes, x, hc, ?_⟩
    rintro rfl
    have zero : field 8 (0 : UInt8).toNat =
        List.replicate (7 - k) false ++ List.replicate (k + 1) false := by
      rw [List.replicate_append_replicate, show 7 - k + (k + 1) = 8 by omega]
      exact field_zero 8
    rw [hc, bitsOf_concat, zero, ← List.append_assoc] at e
    have := (List.append_inj' e (by simp)).2
    simp [List.replicate_succ] at this

/-! ## Whole headers -/

/-- How a value is written. -/
inductive Code where
  | u (n : Nat)
  | ue
  | se

/-- The values that a code can hold. -/
def Code.Fits : Code → Int → Prop
  | .u n, v => 0 ≤ v ∧ v < 2 ^ n
  | .ue, v => 0 ≤ v
  | .se, _ => True

def Code.bits : Code → Int → List Bool
  | .u n, v => field n v.toNat
  | .ue, v => Bits.ue v.toNat
  | .se, v => Bits.ue (number v)

def Code.read : Code → List Bool → Option (Int × List Bool)
  | .u n, bits => (take n 0 bits).map fun (v, bits) => (v, bits)
  | .ue, bits => (readUe bits).map fun (v, bits) => (v, bits)
  | .se, bits => readSe bits

/-- The call in the program. -/
def Writer.put (w : Writer) : Code → Int → Writer
  | .u n, v => w.u n v.toNat
  | .ue, v => w.ue v.toNat
  | .se, v => w.ue (number v)

theorem Code.read_bits {c : Code} {v : Int} (fits : c.Fits v) (rest : List Bool) :
    c.read (c.bits v ++ rest) = some (v, rest) := by
  cases c with
  | u n =>
    obtain ⟨h0, h⟩ := fits
    have : v.toNat < 2 ^ n := by
      have : ((2 ^ n : Nat) : Int) = 2 ^ n := by simp
      omega
    simp [Code.read, Code.bits, take_field this, Int.toNat_of_nonneg h0]
  | ue => simp [Code.read, Code.bits, readUe_ue, Int.toNat_of_nonneg fits]
  | se => exact readSe_se v rest

theorem holds_put {w : Writer} {bits : List Bool} (h : w.Holds bits) (c : Code) (v : Int) :
    (w.put c v).Holds (bits ++ c.bits v) := by
  cases c with
  | u n => exact holds_u h n v.toNat
  | ue => exact holds_ue h v.toNat
  | se => exact holds_ue h (number v)

/-- A header as the tables of the standard give it. What follows a field can depend on its value, as
in `if (flag)` or in a list whose length comes first. -/
inductive Header where
  | done
  | next (code : Code) (rest : Int → Header)

/-- Whether `values` are the values of all fields, in order. -/
def Header.Fits : Header → List Int → Prop
  | .done, values => values = []
  | .next _ _, [] => False
  | .next code rest, v :: values => code.Fits v ∧ (rest v).Fits values

def Header.bits : Header → List Int → List Bool
  | .next code rest, v :: values => code.bits v ++ (rest v).bits values
  | _, _ => []

def Header.read : Header → List Bool → Option (List Int × List Bool)
  | .done, bits => some ([], bits)
  | .next code rest, bits => do
    let (v, bits) ← code.read bits
    let (values, bits) ← (rest v).read bits
    some (v :: values, bits)

/-- The program calls the writer for one field after the other. -/
def Writer.all : Writer → Header → List Int → Writer
  | w, .next code rest, v :: values => (w.put code v).all (rest v) values
  | w, _, _ => w

/-- **A reader that follows the same table gets every value back**, whatever follows the header. -/
theorem Header.read_bits {h : Header} {values : List Int} (fits : h.Fits values)
    (rest : List Bool) : h.read (h.bits values ++ rest) = some (values, rest) := by
  induction h generalizing values with
  | done => simp_all [Header.Fits, Header.read, Header.bits]
  | next code next ih =>
    cases values with
    | nil => exact fits.elim
    | cons v values =>
      simp [Header.read, Header.bits, Code.read_bits fits.1, ih v fits.2]

theorem holds_all {w : Writer} {bits : List Bool} (hw : w.Holds bits) (h : Header)
    (values : List Int) : (w.all h values).Holds (bits ++ h.bits values) := by
  induction h generalizing w bits values with
  | done => simpa [Writer.all, Header.bits] using hw
  | next code next ih =>
    cases values with
    | nil => simpa [Writer.all, Header.bits] using hw
    | cons v values =>
      simpa [Writer.all, Header.bits] using ih v (holds_put hw code v) values

/-! ## Bytes that keep start codes out -/

/-- The loop in `Bits::escaped`. `zeros` counts the zero bytes just before. -/
def escape : Nat → List UInt8 → List UInt8
  | _, [] => []
  | zeros, b :: bytes =>
    if 2 ≤ zeros ∧ b ≤ 3 then 3 :: b :: escape (if b = 0 then 1 else 0) bytes
    else b :: escape (if b = 0 then zeros + 1 else 0) bytes

/-- The reader leaves out a three behind two zero bytes. -/
def unescape : Nat → List UInt8 → List UInt8
  | _, [] => []
  | zeros, b :: bytes =>
    if 2 ≤ zeros ∧ b = 3 then unescape 0 bytes
    else b :: unescape (if b = 0 then zeros + 1 else 0) bytes

/-- **Taking the extra bytes out gives back the original.** -/
theorem unescape_escape (zeros : Nat) (bytes : List UInt8) :
    unescape zeros (escape zeros bytes) = bytes := by
  induction bytes generalizing zeros with
  | nil => rfl
  | cons b bytes ih =>
    unfold escape
    split
    · next h => simp [unescape, h.1, ih]
    · next h =>
      have : ¬(2 ≤ zeros ∧ b = 3) := fun ⟨h1, h2⟩ => h ⟨h1, by simp [h2]⟩
      rw [unescape, ite_eq_right this, ih]

/-- What a reader sees that counts zero bytes: behind two of them no byte below three, and behind a
three only bytes up to three. -/
def Clean : Nat → List UInt8 → Prop
  | _, [] => True
  | zeros, b :: bytes =>
    (2 ≤ zeros → 3 ≤ b ∧ (b = 3 → ∀ c ∈ bytes.head?, c ≤ 3)) ∧
      Clean (if b = 0 then zeros + 1 else 0) bytes

theorem clean_escape (zeros : Nat) (bytes : List UInt8) : Clean zeros (escape zeros bytes) := by
  induction bytes generalizing zeros with
  | nil => trivial
  | cons b bytes ih =>
    unfold escape
    split
    · next h => simp [Clean, h.2, ih]
    · next h =>
      refine ⟨fun h2 => ?_, ih _⟩
      have : 3 < b := UInt8.not_le.mp fun h3 => h ⟨h2, h3⟩
      exact ⟨UInt8.le_of_lt this, fun e => absurd (e ▸ this) (UInt8.lt_irrefl 3)⟩

theorem clean_infix {zeros : Nat} {bytes : List UInt8} (h : Clean zeros bytes) :
    (∀ c, [0, 0, c] <:+: bytes → 3 ≤ c) ∧ (∀ c, [0, 0, 3, c] <:+: bytes → c ≤ 3) := by
  induction bytes generalizing zeros with
  | nil => simp
  | cons b bytes ih =>
    have ⟨h1, h2⟩ := ih h.2
    constructor
    · intro c hc
      rcases List.infix_cons_iff.mp hc with ⟨rest, hc⟩ | hc
      · simp at hc
        obtain ⟨rfl, rfl⟩ := hc
        simp [Clean] at h
        exact h.2.2.1.1
      · exact h1 c hc
    · intro c hc
      rcases List.infix_cons_iff.mp hc with ⟨rest, hc⟩ | hc
      · simp at hc
        obtain ⟨rfl, rfl⟩ := hc
        simp [Clean] at h
        exact h.2.2.1
      · exact h2 c hc

/-- **No start code appears**: behind two zero bytes never comes 0, 1 or 2. Behind an extra three
comes a byte up to three, as the standard asks. -/
theorem no_start_code (bytes : List UInt8) :
    (∀ c, [0, 0, c] <:+: escape 0 bytes → 3 ≤ c) ∧
      (∀ c, [0, 0, 3, c] <:+: escape 0 bytes → c ≤ 3) :=
  clean_infix (clean_escape 0 bytes)

/-- Two parts can be treated apart if the first does not end in a zero byte. The program does its
headers and the card what follows them. -/
theorem escape_append (zeros : Nat) (a b : List UInt8) {x : UInt8} (hx : x ≠ 0) :
    escape zeros (a ++ x :: b) = escape zeros (a ++ [x]) ++ escape 0 b := by
  induction a generalizing zeros with
  | nil =>
    simp only [List.nil_append, escape, hx, ite_false]
    split <;> simp
  | cons c a ih =>
    simp only [List.cons_append, escape, ih]
    split <;> simp

theorem escape_last (zeros : Nat) (bytes : List UInt8) (x : UInt8) :
    ∃ out, escape zeros (bytes ++ [x]) = out ++ [x] := by
  induction bytes generalizing zeros with
  | nil =>
    simp only [List.nil_append, escape]
    split
    · exact ⟨[3], rfl⟩
    · exact ⟨[], rfl⟩
  | cons b bytes ih =>
    simp only [List.cons_append, escape]
    split
    · obtain ⟨out, h⟩ := ih (if b = 0 then 1 else 0)
      exact ⟨3 :: b :: out, by simp [h]⟩
    · obtain ⟨out, h⟩ := ih (if b = 0 then zeros + 1 else 0)
      exact ⟨b :: out, by simp [h]⟩

/-- The bytes grow at most by half, so a buffer of that size is always enough. -/
theorem length_escape (zeros : Nat) (bytes : List UInt8) :
    2 * (escape zeros bytes).length ≤ 3 * bytes.length + min zeros 2 := by
  induction bytes generalizing zeros with
  | nil => simp [escape]
  | cons b bytes ih =>
    have h0 := ih 0
    have h1 := ih 1
    have h2 := ih (zeros + 1)
    unfold escape
    split
    · next h =>
      have := h.1
      split <;> simp only [List.length_cons] <;> omega
    · split <;> simp only [List.length_cons] <;> omega

/-! ## Finished units -/

/-- `Bits::unit`. -/
def start (kind : UInt8) : List UInt8 := [0, 0, 0, 1, kind <<< 1, 1]

/-- `Bits::unit`, a call for each field, `Bits::end` and `Bits::escaped`. -/
def unit (kind : UInt8) (h : Header) (values : List Int) : List UInt8 :=
  let bytes := (Writer.all ⟨start kind, 0⟩ h values).close
  bytes.take 6 ++ escape 0 (bytes.drop 6)

theorem bitsOf_append (a b : List UInt8) : bitsOf (a ++ b) = bitsOf a ++ bitsOf b := by
  simp [bitsOf]

theorem length_bitsOf (bytes : List UInt8) : (bitsOf bytes).length = 8 * bytes.length := by
  induction bytes with
  | nil => rfl
  | cons b bytes ih =>
    simp only [bitsOf, List.flatMap_cons, List.length_append, length_field, List.length_cons] at *
    omega

theorem bitsOf_inj {a b : List UInt8} (h : bitsOf a = bitsOf b) : a = b := by
  induction a generalizing b with
  | nil =>
    have := congrArg List.length h
    simp only [length_bitsOf, List.length_nil] at this
    exact (List.eq_nil_of_length_eq_zero (by omega)).symm
  | cons x a ih =>
    cases b with
    | nil =>
      have := congrArg List.length h
      simp [length_bitsOf] at this
    | cons y b =>
      obtain ⟨h1, h2⟩ := List.append_inj (s₁ := field 8 x.toNat) (s₂ := field 8 y.toNat) h
        (by simp [length_field])
      have := take_field x.toNat_lt []
      rw [h1, take_field y.toNat_lt] at this
      simp at this
      rw [ih h2, UInt8.toNat_inj.mp this]

theorem bytes_unit (kind : UInt8) (h : Header) (values : List Int) : ∃ body, ∃ k < 8,
    (Writer.all ⟨start kind, 0⟩ h values).close = start kind ++ body ∧
      bitsOf body = h.bits values ++ true :: List.replicate k false := by
  have first : Writer.Holds ⟨start kind, 0⟩ (bitsOf (start kind)) := ⟨by simp, by simp⟩
  obtain ⟨k, hk, e⟩ := bits_close (holds_all first h values)
  generalize (Writer.all ⟨start kind, 0⟩ h values).close = bytes at e
  have long : 6 ≤ bytes.length := by
    have := congrArg List.length e
    simp only [length_bitsOf, List.length_append, start, List.length_cons, List.length_nil] at this
    omega
  rw [← List.take_append_drop 6 bytes, bitsOf_append, List.append_assoc] at e
  obtain ⟨h1, h2⟩ := List.append_inj e (by simp [length_bitsOf, start]; omega)
  exact ⟨bytes.drop 6, k, hk, by rw [← bitsOf_inj h1, List.take_append_drop], h2⟩

/-- **A reader gets every value back from the finished unit.** It leaves out the start code and the
two bytes of the unit header, takes the extra bytes out and follows the table. Behind the values it
finds the one and up to seven zeros. -/
theorem read_unit (kind : UInt8) {h : Header} {values : List Int} (fits : h.Fits values) :
    (unit kind h values).take 6 = start kind ∧
      ∃ k < 8, h.read (bitsOf (unescape 0 ((unit kind h values).drop 6))) =
        some (values, true :: List.replicate k false) := by
  obtain ⟨body, k, hk, e, bits⟩ := bytes_unit kind h values
  have six : (start kind).length = 6 := rfl
  refine ⟨by simp [unit, e, six], k, hk, ?_⟩
  simp [unit, e, six, unescape_escape, bits, Header.read_bits fits]

/-- **Behind its start code a unit contains no other, and it does not end in a zero byte.** So a
reader that looks for `00 00 01` finds exactly the units. -/
theorem unit_clean (kind : UInt8) (h : Header) (values : List Int) :
    ¬[0, 0, 1] <:+: (unit kind h values).drop 4 ∧
      ∃ bytes x, unit kind h values = bytes ++ [x] ∧ x ≠ 0 := by
  obtain ⟨body, k, hk, e, bits⟩ := bytes_unit kind h values
  have six : (start kind).length = 6 := rfl
  have whole : unit kind h values = start kind ++ escape 0 body := by simp [unit, e, six]
  constructor
  · rw [whole]
    have : Clean 0 (kind <<< 1 :: 1 :: escape 0 body) := by
      refine ⟨by omega, ?_, by simpa using clean_escape 0 body⟩
      split <;> omega
    intro found
    exact absurd ((clean_infix this).1 1 (by simpa [start] using found)) (by decide)
  · obtain ⟨front, x, e2, hx⟩ := close_ends
      (holds_all (w := ⟨start kind, 0⟩) (bits := bitsOf (start kind)) ⟨by simp, by simp⟩ h values)
    rcases List.eq_nil_or_concat body with rfl | ⟨body, y, rfl⟩
    · simp [bitsOf] at bits
    · rw [List.concat_eq_append] at *
      obtain ⟨out, last⟩ := escape_last 0 body y
      have : y = x := by
        have := e.symm.trans e2
        rw [← List.append_assoc] at this
        simpa using (List.append_inj' this rfl).2
      exact ⟨start kind ++ out, x, by rw [whole, last, this, List.append_assoc], hx⟩

/-! ## The slice header of the encoder -/

/-- A field that can be missing. Its value then counts as 0. -/
def maybe (there : Bool) (code : Code) (rest : Int → Header) : Header :=
  if there then .next code rest else rest 0

/-- `n` pictures of a reference picture set: how far each lies from the one before, and whether this
frame is predicted from it. -/
def pictures : Nat → Header → Header
  | 0, rest => rest
  | n + 1, rest => .next .ue fun _ => .next (.u 1) fun _ => pictures n rest

/-- The table in 7.3.6.1 of H.265, for the parameter sets of the encoder. A picture number has
`pocBits` bits. -/
def slice (pocBits : Nat) (key : Bool) : Header :=
  .next (.u 1) fun _ => -- first_slice_segment_in_pic_flag
  maybe key (.u 1) fun _ => -- no_output_of_prior_pics_flag
  .next .ue fun _ => -- slice_pic_parameter_set_id
  .next .ue fun _ => -- slice_type
  maybe (!key) (.u pocBits) fun _ => -- slice_pic_order_cnt_lsb
  maybe (!key) (.u 1) fun _ => -- short_term_ref_pic_set_sps_flag
  maybe (!key) .ue fun before => -- num_negative_pics
  maybe (!key) .ue fun after => -- num_positive_pics
  pictures (before.toNat + after.toNat) <| -- delta_poc_minus1, used_by_curr_pic_flag
  maybe (!key) (.u 1) fun _ => -- slice_temporal_mvp_enabled_flag
  .next (.u 1) fun _ => -- slice_sao_luma_flag
  .next (.u 1) fun _ => -- slice_sao_chroma_flag
  maybe (!key) (.u 1) fun more => -- num_ref_idx_active_override_flag
  maybe (more == 1) .ue fun l0 => -- num_ref_idx_l0_active_minus1
  maybe (more == 1) .ue fun l1 => -- num_ref_idx_l1_active_minus1
  maybe (!key) (.u 1) fun _ => -- mvd_l1_zero_flag
  maybe (!key) (.u 1) fun first => -- collocated_from_l0_flag
  maybe (if first == 1 then l0 > 0 else l1 > 0) .ue fun _ => -- collocated_ref_idx
  maybe (!key) .ue fun _ => -- five_minus_max_num_merge_cand
  .next .se fun _ => -- slice_qp_delta
  .next (.u 1) fun _ => -- deblocking_filter_override_flag
  .next (.u 1) fun _ => .done -- slice_loop_filter_across_slices_enabled_flag

/-- A key frame. -/
example : unit 19 (slice 6 true) [1, 0, 0, 2, 1, 1, 0, 0, 1] =
    [0, 0, 0, 1, 0x26, 0x01, 0xaf, 0xb0] := by decide

/-- The first frame after it. -/
example : unit 1 (slice 6 false) [1, 0, 0, 1, 0, 1, 0, 0, 1, 1, 1, 1, 0, 0, 1, 0, 5, 0, 1] =
    [0, 0, 0, 1, 0x02, 0x01, 0xe0, 0x97, 0xe6, 0x29, 0x80] := by decide

/-- Zeros get an extra three after every second one. -/
example : escape 0 [0, 0, 0, 0, 0, 1] = [0, 0, 3, 0, 0, 3, 0, 1] := by decide

end Latch.Bits

#print axioms Latch.Bits.take_field
#print axioms Latch.Bits.readUe_ue
#print axioms Latch.Bits.readSe_se
#print axioms Latch.Bits.holds_u
#print axioms Latch.Bits.Header.read_bits
#print axioms Latch.Bits.unescape_escape
#print axioms Latch.Bits.no_start_code
#print axioms Latch.Bits.escape_append
#print axioms Latch.Bits.length_escape
#print axioms Latch.Bits.read_unit
#print axioms Latch.Bits.unit_clean
