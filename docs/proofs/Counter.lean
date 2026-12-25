/-!
# How many blocks stay in memory

Model of `Ring::seal`, `set_ram_budget`, `ram_bytes` and `pending_bytes`
(`crates/core/src/ring.rs`). For every full block of 1 MB the buffer goes through all blocks to find
out how many stay in memory, and decides whether the new one goes to the disk. Meanwhile the thread
that writes blocks can finish some of them.

Proven:

* `never_negative`: the count never gets negative, however many blocks are finished in the middle.
* `race`: it is never too low, and too high by at most one for each of these blocks. So the buffer
  never holds more than its budget because of this. `spills_for_nothing` shows what that can cost: a
  block goes to the disk although there was room for it.
* `exact`: a counter that only changes under the lock of the buffer always equals the count, and
  `same_choice`: it leads to the same decision as a count without interruption.

Latch does not have this counter. Counting takes less than 0.1 % of one core.
-/

namespace Latch.Counter

/-- Where a full block is. -/
inductive Place where
  /-- Stays in memory until it expires. -/
  | ram
  /-- On its way to the disk, but still in memory. -/
  | queued
  | disk
  deriving DecidableEq, Repr

/-- `BLOCK_SIZE`. -/
abbrev block : Nat := 1048576

/-- The blocks go from the oldest to the newest. -/
structure Ring where
  /-- Bytes of memory that blocks may take. -/
  budget : Nat
  blocks : List Place
  /-- The counter that could replace counting. -/
  kept : Nat
  deriving Repr

/-- `ram_bytes`, in blocks. -/
def inMemory (l : List Place) : Nat := l.count .ram + l.count .queued

/-- `pending_bytes`, in blocks. -/
def pending (l : List Place) : Nat := l.count .queued

/-- The count: `ram_bytes() - pending_bytes()`. -/
def scan (l : List Place) : Nat := inMemory l - pending l

theorem scan_eq (l : List Place) : scan l = l.count .ram := by
  unfold scan inMemory pending
  omega

/-- Sends the `n` newest blocks in memory to the disk. The list goes from the newest to the
oldest. -/
def spill : Nat → List Place → List Place
  | 0, l => l
  | _, [] => []
  | n + 1, .ram :: l => .queued :: spill n l
  | n + 1, .queued :: l => .queued :: spill (n + 1) l
  | n + 1, .disk :: l => .disk :: spill (n + 1) l

/-- The disk thread has finished block `i`. -/
def written : Nat → List Place → List Place
  | _, [] => []
  | 0, .queued :: l => .disk :: l
  | 0, p :: l => p :: l
  | i + 1, p :: l => p :: written i l

inductive Op where
  /-- A block is full. -/
  | full
  | written (i : Nat)
  /-- The `n` oldest blocks expire. -/
  | evict (n : Nat)
  /-- `set_ram_budget`. -/
  | resize (budget : Nat)
  | clear

/-- The buffer with the counter. No step counts blocks except those that leave. -/
def step (r : Ring) : Op → Ring
  | .full =>
    if r.budget < (r.kept + 1) * block then { r with blocks := r.blocks ++ [.queued] }
    else { r with blocks := r.blocks ++ [.ram], kept := r.kept + 1 }
  | .written i => { r with blocks := written i r.blocks }
  | .evict n => { r with blocks := r.blocks.drop n, kept := r.kept - (r.blocks.take n).count .ram }
  | .resize budget =>
    let excess := (r.kept * block - budget) / block
    ⟨budget, (spill excess r.blocks.reverse).reverse, r.kept - excess⟩
  | .clear => { r with blocks := [], kept := 0 }

def run (r : Ring) : List Op → Ring
  | [] => r
  | op :: ops => run (step r op) ops

theorem spill_count (l : List Place) : ∀ n, (spill n l).count .ram = l.count .ram - n := by
  induction l with
  | nil => intro n; cases n <;> simp [spill]
  | cons p l ih =>
    intro n
    cases n with
    | zero => simp [spill]
    | succ n => cases p <;> simp [spill, ih] <;> omega

theorem written_count (l : List Place) : ∀ i, (written i l).count .ram = l.count .ram := by
  induction l with
  | nil => intro i; cases i <;> simp [written]
  | cons p l ih => intro i; cases i <;> cases p <;> simp [written, ih]

theorem step_exact (r : Ring) (op : Op) (h : r.kept = scan r.blocks) :
    (step r op).kept = scan (step r op).blocks := by
  rw [scan_eq] at h ⊢
  cases op with
  | full => simp only [step]; split <;> simp [h]
  | written i => simp [step, written_count, h]
  | evict n =>
    have := congrArg (List.count Place.ram) (List.take_append_drop n r.blocks)
    rw [List.count_append] at this
    simp only [step]
    omega
  | resize budget => simp only [step, List.count_reverse, spill_count, h]
  | clear => simp [step]

/-- **The counter equals the count** after any sequence of steps. -/
theorem exact (budget : Nat) (ops : List Op) :
    (run ⟨budget, [], 0⟩ ops).kept = scan (run ⟨budget, [], 0⟩ ops).blocks := by
  suffices ∀ r : Ring, r.kept = scan r.blocks → (run r ops).kept = scan (run r ops).blocks from
    this _ (by simp [scan, inMemory, pending])
  induction ops with
  | nil => exact fun r h => h
  | cons op ops ih => exact fun r h => ih _ (step_exact r op h)

/-- `seal` decides with the new block already in memory. The counter decides the same, if no block
is finished in the middle of the count. -/
theorem same_choice (r : Ring) (h : r.kept = scan r.blocks) :
    r.budget < (r.kept + 1) * block ↔ r.budget < scan (r.blocks ++ [.ram]) * block := by
  rw [scan_eq] at h ⊢
  simp [h]

/-! ## Blocks that are finished in the middle of the count -/

/-- The disk thread has finished these blocks, one after the other. -/
def finished : List Nat → List Place → List Place
  | [], l => l
  | i :: is, l => finished is (written i l)

/-- `ram_bytes()` saw `before`, and `pending_bytes()` already sees `after`. -/
def torn (before after : List Place) : Int := (inMemory before : Int) - pending after

theorem written_pending (l : List Place) : ∀ i,
    pending (written i l) = pending l ∨ pending (written i l) + 1 = pending l := by
  unfold pending
  induction l with
  | nil => intro i; cases i <;> simp [written]
  | cons p l ih =>
    intro i
    cases i with
    | zero => cases p <;> simp [written]
    | succ i => have := ih i; cases p <;> simp [written] <;> omega

theorem finished_pending (is : List Nat) : ∀ l,
    pending (finished is l) ≤ pending l ∧ pending l ≤ pending (finished is l) + is.length := by
  induction is with
  | nil => intro l; simp [finished]
  | cons i is ih =>
    intro l
    have := ih (written i l)
    have := written_pending l i
    simp only [finished, List.length_cons]
    omega

/-- **Never too low**, and too high by at most one for each block that was finished meanwhile. -/
theorem race (l : List Place) (is : List Nat) :
    scan l ≤ torn l (finished is l) ∧ torn l (finished is l) ≤ scan l + is.length := by
  have := finished_pending is l
  rw [scan_eq]
  unfold torn inMemory
  unfold pending at *
  omega

/-- `ram_bytes` first and `pending_bytes` second is the safe order. -/
theorem never_negative (l : List Place) (is : List Nat) : 0 ≤ torn l (finished is l) := by
  have := race l is
  omega

/-- There is room for one block and none is there. The new one could stay, but the disk finishes
another one in the middle of the count, so it is written for nothing. -/
theorem spills_for_nothing :
    let blocks := [Place.queued, Place.ram]
    scan blocks ≤ 1 ∧ 1 < torn blocks (finished [0] blocks) := by decide

end Latch.Counter

#print axioms Latch.Counter.exact
#print axioms Latch.Counter.same_choice
#print axioms Latch.Counter.race
#print axioms Latch.Counter.never_negative
#print axioms Latch.Counter.spills_for_nothing
