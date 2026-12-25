import Bits
import Follow
import Scan

/-!
# What the program has to come to

A proof is about a model and not about the Rust code. So this prints what the models of `Bits.lean`,
`Follow.lean` and `Scan.lean` come to, one case per line. The lines are kept in `expected.txt`, and
`cargo test` compares `crates/intel` with them. `check.ps1` checks that the models still print the
same.

* `frame`: whether it is a key frame, its number and texture, number and texture of each picture
  that it is predicted from, and its slice header.
* `escape`: bytes of a parameter set, and the same with the extra bytes.
* `end`: where the data end in a buffer, and the buffer.
-/

open Latch

def hex (bytes : List UInt8) : String :=
  String.ofList (bytes.flatMap fun b => [(b.toNat / 16).digitChar, (b.toNat % 16).digitChar])

/-- `COARSER` in `order.rs`. The models leave the quantiser open. -/
def coarser (n : Nat) : Int :=
  if n = 0 then 0 else [5, 4, 5, 4, 5, 4, 5, 1].getD ((n - 1) % 8) 0

/-- The values for the table of the slice header. -/
def values (f : Follow.Written) (quantiser : Int) : List Int :=
  if f.key then [1, 0, 0, 2, 1, 1, quantiser, 0, 1]
  else
    let several := 1 < f.count
    let set := f.set.flatMap fun (far, used) => [(far : Int), if used then 1 else 0]
    let counts : List Int := if several then [1, f.count - 1, f.count - 1] else [0]
    let place : List Int := if several then [0] else []
    [1, 0, 0, (f.low : Int), 0, f.set.length, 0] ++ set ++ [1, 1, 1] ++ counts ++ [0, 1] ++ place ++
      [0, quantiser, 0, 1]

/-- Long enough for the number in the header to start again. -/
def frames : List Bool := (List.range 180).map ([0, 5, 6, 30].contains ·)

def printFrames : IO Unit := do
  let mut state := Follow.start
  for key in frames do
    let n := if key then 0 else state.next
    let step := do
      let (f, _) ← Follow.encode Follow.rule Follow.limits (if key then [] else state.pool) n
      some (f, ← Follow.frame Follow.rule Follow.limits state key)
    let some (f, next) := step | throw (.userError s!"the model has no frame {n}")
    let header := Bits.unit (if key then 19 else 1) (Bits.slice 6 key) (values f (coarser n))
    let pairs := ((Follow.before Follow.rule n).zip f.read).map fun (p, t) => s!"{p}:{t}"
    let used := if pairs.isEmpty then "-" else ",".intercalate pairs
    IO.println s!"frame {if key then 1 else 0} {n} {f.texture} {used} {hex header}"
    state := next

/-- Bytes that look random. Of eight, about `zeros` are zero. -/
def noise (seed length zeros : Nat) : List UInt8 := Id.run do
  let mut x := seed
  let mut bytes := []
  for _ in List.range length do
    x := (x * 1103515245 + 12345) % 2 ^ 31
    let zero := x / 2 ^ 16 % 8 < zeros
    bytes := (if zero then 0 else UInt8.ofNat (x / 2 ^ 20 % 5)) :: bytes
  return bytes

def main : IO Unit := do
  printFrames
  for i in List.range 30 do
    let bytes := noise (i + 1) (i + 3) 6
    IO.println s!"escape {hex bytes} {hex (Bits.escape 0 bytes)}"
  for i in List.range 40 do
    let buffer := noise (i + 100) (i * 3 + 1) 7
    let buffer := noise i (i % 7) 2 ++ buffer
    IO.println s!"end {Scan.endOf buffer} {hex buffer}"
