/-!
# A surface and a buffer for every frame

Model of `encode`, `encode_desktop` and `free_surface` (`crates/encode/src/intel.rs`) on top of
`submit` and `collect` (`crates/intel/src/lib.rs`). A new picture goes into a free surface, and the
card writes the frame into an output buffer. At most `running` frames are at the card. Before
another one starts, the program collects those that are finished and waits for the oldest if there
are still too many. A picture can also be read straight from Windows. The program then waits for
that frame, because Windows wants the picture back.

A step is one tick of the recording. How many frames are finished when the program looks is left
open, so the theorems hold however long each frame takes.

Proven, for any mix of new, repeated and direct pictures:

* `never_fails`: with as many output buffers as frames at the card, and one surface more, there is
  always a free one of both. Nothing in the program checks for that case, so it must not happen.
* `buffers_apart`: a buffer is either free or belongs to one frame at the card.
* `surface_is_free`: a new picture never goes into a surface that the card still reads, nor into
  the one that may be repeated.
* `direct_leaves_nothing`: after a direct picture, no frame is at the card any more.
* `waits_only_for_old`: the program only ever waits for a frame that began `running` ticks ago or
  earlier, apart from direct pictures.
* `encoder_never_fails`, `fewest`: the encoder has 2 buffers and 3 surfaces, and one less of either
  is not enough.

That a collected buffer is ready for the next frame is shown in `Scan.lean`.
-/

namespace Latch.Buffers

/-- A frame at the card. -/
structure Frame where
  /-- The tick in which it started. -/
  tick : Nat
  /-- Where its picture lies. `none` for a picture of Windows. -/
  surface : Option Nat
  output : Nat
  deriving DecidableEq, Repr

structure State where
  /-- The oldest first. -/
  running : List Frame
  /-- Free output buffers, the one that is taken next first. -/
  free : List Nat
  /-- The surface that was encoded last. It may be repeated. -/
  last : Option Nat
  deriving DecidableEq, Repr

structure Sizes where
  /-- Frames that can be at the card. -/
  running : Nat
  outputs : Nat
  surfaces : Nat

inductive Event where
  /-- Nothing to encode. -/
  | idle
  /-- A new picture. -/
  | new
  /-- The last one once more. -/
  | again
  /-- A new picture that the card reads from Windows. -/
  | direct
  deriving DecidableEq, Repr

/-- Takes the finished frames, of which there are `seen`, and waits for more until at most `left`
are at the card. -/
def collect (left seen : Nat) (s : State) : State :=
  let n := max seen (s.running.length - left)
  { s with
    running := s.running.drop n
    free := ((s.running.take n).map (·.output)).reverse ++ s.free }

/-- `none` stands for the `expect` that fails. -/
def submit (tick : Nat) (surface : Option Nat) (s : State) : Option State :=
  match s.free with
  | [] => none
  | output :: free => some { s with running := s.running ++ [⟨tick, surface, output⟩], free }

def freeSurface (surfaces : Nat) (s : State) : Option Nat :=
  (List.range surfaces).find? fun i => s.last ≠ some i ∧ ∀ f ∈ s.running, f.surface ≠ some i

/-- One tick. `none` if no surface or no buffer is free. -/
def step (z : Sizes) (tick seen : Nat) (s : State) : Event → Option State
  | .idle => some s
  | .new => do
    let i ← freeSurface z.surfaces s
    let s ← submit tick (some i) (collect (z.running - 1) seen s)
    some { s with last := some i }
  | .again =>
    if s.last = none then some s else submit tick s.last (collect (z.running - 1) seen s)
  | .direct => (submit tick none (collect (z.running - 1) seen s)).map (collect 0 0)

/-- Ticks one after the other, from `tick` on. Each has an event and a number of frames that the
program finds finished. -/
def run (z : Sizes) : Nat → State → List (Event × Nat) → Option State
  | _, s, [] => some s
  | tick, s, (e, seen) :: rest => (step z tick seen s e).bind fun s => run z (tick + 1) s rest

def start (z : Sizes) : State := ⟨[], List.range z.outputs, none⟩

/-! ## The buffers -/

def State.buffers (s : State) : List Nat := s.running.map (·.output) ++ s.free

theorem perm_collect (left seen : Nat) (s : State) :
    (collect left seen s).buffers.Perm s.buffers := by
  simp only [collect, State.buffers]
  generalize max seen (s.running.length - left) = n
  have parts : s.running.map (·.output) =
      (s.running.take n).map (·.output) ++ (s.running.drop n).map (·.output) := by
    rw [← List.map_append, List.take_append_drop]
  rw [parts, ← List.append_assoc]
  refine List.Perm.append_right _ ?_
  exact List.perm_append_comm.trans ((List.reverse_perm _).append_right _)

theorem perm_submit {tick : Nat} {surface : Option Nat} {s s' : State}
    (h : submit tick surface s = some s') : s'.buffers.Perm s.buffers := by
  unfold submit at h
  split at h
  · contradiction
  · next output free e =>
    simp only [Option.some.injEq] at h
    subst h
    simp [State.buffers, e]

theorem perm_step {z : Sizes} {tick seen : Nat} {s s' : State} {e : Event}
    (h : step z tick seen s e = some s') : s'.buffers.Perm s.buffers := by
  cases e with
  | idle => simp only [step, Option.some.injEq] at h; exact h ▸ .refl _
  | new =>
    simp only [step, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at h
    obtain ⟨i, _, m, h, rfl⟩ := h
    exact (perm_submit h).trans (perm_collect _ _ _)
  | again =>
    simp only [step] at h
    split at h
    · simp only [Option.some.injEq] at h; exact h ▸ .refl _
    · exact (perm_submit h).trans (perm_collect _ _ _)
  | direct =>
    simp only [step, Option.map_eq_some_iff] at h
    obtain ⟨m, h, rfl⟩ := h
    exact (perm_collect _ _ _).trans ((perm_submit h).trans (perm_collect _ _ _))

theorem perm_run {z : Sizes} {events : List (Event × Nat)} {tick : Nat} {a s : State}
    (h : run z tick a events = some s) : s.buffers.Perm a.buffers := by
  induction events generalizing tick a with
  | nil => simp only [run, Option.some.injEq] at h; exact h ▸ .refl _
  | cons e rest ih =>
    simp only [run, Option.bind_eq_some_iff] at h
    obtain ⟨b, h1, h2⟩ := h
    exact (ih h2).trans (perm_step h1)

/-- **Every buffer is either free or belongs to one frame at the card.** So the program never hands
over a buffer that is still written or read. -/
theorem buffers_apart {z : Sizes} {events : List (Event × Nat)} {s : State}
    (h : run z 0 (start z) events = some s) : s.buffers.Perm (List.range z.outputs) := by
  simpa [start, State.buffers] using perm_run h

/-! ## Enough of both -/

/-- What holds before every tick. -/
structure Good (z : Sizes) (tick : Nat) (s : State) : Prop where
  few : s.running.length ≤ z.running
  buffers : s.running.length + s.free.length = z.outputs
  /-- The newest frame at the card is the one that may be repeated. -/
  newest : ∀ f ∈ s.running.getLast?, f.surface = s.last
  /-- One frame starts in a tick. -/
  sorted : s.running.Pairwise (·.tick < ·.tick)
  before : ∀ f ∈ s.running, f.tick < tick

theorem collect_good {z : Sizes} {tick : Nat} {s : State} (h : Good z tick s) (left seen : Nat) :
    Good z tick (collect left seen s) ∧ (collect left seen s).running.length ≤ left := by
  simp only [collect]
  generalize hn : max seen (s.running.length - left) = n
  refine ⟨⟨?_, ?_, ?_, ?_, ?_⟩, ?_⟩
  · have := h.few; simp only [List.length_drop]; omega
  · have := h.buffers
    simp only [List.length_drop, List.length_append, List.length_reverse, List.length_map,
      List.length_take]
    omega
  · intro f hf
    refine h.newest f ?_
    simp only [List.getLast?_drop, Option.mem_def] at hf ⊢
    split at hf
    · contradiction
    · exact hf
  · exact h.sorted.sublist (List.drop_sublist _ _)
  · exact fun f hf => h.before f (List.mem_of_mem_drop hf)
  · simp only [List.length_drop]; omega

theorem submit_good {z : Sizes} {tick : Nat} {s : State} (h : Good z tick s)
    (room : s.running.length < z.running) (outputs : z.running ≤ z.outputs) (surface : Option Nat) :
    ∃ s', submit tick surface s = some s' ∧ Good z (tick + 1) { s' with last := surface } ∧
      s'.last = s.last := by
  have := h.buffers
  cases e : s.free with
  | nil => simp [e] at this; omega
  | cons output free =>
    refine ⟨{ s with running := s.running ++ [⟨tick, surface, output⟩], free },
      by simp [submit, e], ⟨?_, ?_, ?_, ?_, ?_⟩, rfl⟩
    · simp; omega
    · simp [e] at this ⊢; omega
    · simp
    · refine List.pairwise_append.mpr ⟨h.sorted, by simp, fun f hf g hg => ?_⟩
      simp only [List.mem_singleton] at hg
      exact hg ▸ h.before f hf
    · intro f hf
      rcases List.mem_append.mp hf with hf | hf
      · have := h.before f hf; omega
      · simp only [List.mem_singleton] at hf
        simp [hf]

/-- Fewer than `n` numbers leave one of the first `n` out. -/
theorem one_is_free {n : Nat} {used : List Nat} (few : used.length < n) :
    ∃ i, i < n ∧ i ∉ used := by
  refine Classical.byContradiction fun none_ => ?_
  have all : List.range n ⊆ used := fun i hi =>
    Classical.byContradiction fun out => none_ ⟨i, List.mem_range.mp hi, out⟩
  have := List.nodup_range.length_le_of_subset all
  rw [List.length_range] at this
  omega

theorem surface_there {z : Sizes} {tick : Nat} {s : State} (h : Good z tick s)
    (some_ : 1 ≤ z.running) (surfaces : z.running < z.surfaces) :
    ∃ i, freeSurface z.surfaces s = some i := by
  have used : ∃ used : List Nat, used.length ≤ z.running ∧
      ∀ i, i ∉ used → s.last ≠ some i ∧ ∀ f ∈ s.running, f.surface ≠ some i := by
    by_cases empty : s.running = []
    · refine ⟨s.last.toList, ?_, fun i hi => ⟨fun e => hi (by simp [e]), by simp [empty]⟩⟩
      cases s.last <;> simp <;> omega
    · refine ⟨s.running.filterMap (·.surface), ?_, fun i hi => ⟨fun e => hi ?_, fun f hf e => hi ?_⟩⟩
      · exact Nat.le_trans (List.length_filterMap_le _ _) h.few
      · have hf := List.getLast?_eq_some_getLast empty
        refine List.mem_filterMap.mpr ⟨_, List.getLast_mem empty, ?_⟩
        rw [h.newest _ (by simp [hf]), e]
      · exact List.mem_filterMap.mpr ⟨f, hf, e⟩
  obtain ⟨used, few, free⟩ := used
  obtain ⟨i, hi, out⟩ := one_is_free (n := z.surfaces) (used := used) (by omega)
  refine Option.isSome_iff_exists.mp ?_
  simp only [freeSurface, List.find?_isSome, List.mem_range, decide_eq_true_eq]
  exact ⟨i, hi, free i out⟩

theorem good_step {z : Sizes} {tick : Nat} {s : State} (h : Good z tick s)
    (some_ : 1 ≤ z.running) (outputs : z.running ≤ z.outputs) (surfaces : z.running < z.surfaces)
    (seen : Nat) (e : Event) : ∃ s', step z tick seen s e = some s' ∧ Good z (tick + 1) s' := by
  have ⟨left, room⟩ := collect_good h (z.running - 1) seen
  have later (h : Good z tick s) : Good z (tick + 1) s :=
    ⟨h.few, h.buffers, h.newest, h.sorted, fun f hf => by have := h.before f hf; omega⟩
  cases e with
  | idle => exact ⟨s, rfl, later h⟩
  | new =>
    obtain ⟨i, hi⟩ := surface_there h some_ surfaces
    obtain ⟨s', e, good, _⟩ := submit_good left (by omega) outputs (some i)
    exact ⟨_, by simp [step, hi, e], good⟩
  | again =>
    by_cases none_ : s.last = none
    · exact ⟨s, by simp [step, none_], later h⟩
    · obtain ⟨s', e, good, same⟩ := submit_good left (by omega) outputs s.last
      refine ⟨s', by simp [step, none_, e], ?_⟩
      have : { s' with last := s.last } = s' := by rw [← show s'.last = s.last from same]
      exact this ▸ good
  | direct =>
    obtain ⟨s', e, good, _⟩ := submit_good left (by omega) outputs none
    refine ⟨collect 0 0 s', by simp [step, e], ?_⟩
    have ⟨after, nothing⟩ := collect_good good 0 0
    have none_ : (collect 0 0 s').running = [] := List.length_eq_zero_iff.mp (Nat.le_zero.mp nothing)
    exact ⟨after.few, after.buffers, by simp [none_], after.sorted, after.before⟩

theorem good_run {z : Sizes} (some_ : 1 ≤ z.running) (outputs : z.running ≤ z.outputs)
    (surfaces : z.running < z.surfaces) (events : List (Event × Nat)) {tick : Nat} {s : State}
    (h : Good z tick s) :
    ∃ s', run z tick s events = some s' ∧ Good z (tick + events.length) s' := by
  induction events generalizing tick s with
  | nil => exact ⟨s, rfl, h⟩
  | cons e rest ih =>
    obtain ⟨m, e1, h⟩ := good_step h some_ outputs surfaces e.2 e.1
    obtain ⟨s', e2, h⟩ := ih h
    refine ⟨s', by simp [run, e1, e2], ?_⟩
    rw [List.length_cons, show tick + (rest.length + 1) = tick + 1 + rest.length by omega]
    exact h

theorem good_start (z : Sizes) : Good z 0 (start z) :=
  ⟨by simp [start], by simp [start], by simp [start], by simp [start], by simp [start]⟩

/-- **There is always a free surface and a free buffer**, and never too many frames at the card. -/
theorem never_fails {z : Sizes} (some_ : 1 ≤ z.running) (outputs : z.running ≤ z.outputs)
    (surfaces : z.running < z.surfaces) (events : List (Event × Nat)) :
    ∃ s, run z 0 (start z) events = some s ∧ s.running.length ≤ z.running := by
  obtain ⟨s, e, h⟩ := good_run some_ outputs surfaces events (good_start z)
  exact ⟨s, e, h.few⟩

/-- **The surface for a new picture is not in use**: the card does not read it, and it is not the
one that may be repeated. -/
theorem surface_is_free {surfaces i : Nat} {s : State} (h : freeSurface surfaces s = some i) :
    i < surfaces ∧ s.last ≠ some i ∧ ∀ f ∈ s.running, f.surface ≠ some i := by
  have inside := List.mem_range.mp (List.mem_of_find?_eq_some h)
  have free := List.find?_some h
  simp only [decide_eq_true_eq] at free
  exact ⟨inside, free⟩

/-- **After a picture of Windows no frame is at the card**, so Windows can have it back. -/
theorem direct_leaves_nothing {z : Sizes} {tick seen : Nat} {s s' : State}
    (h : step z tick seen s .direct = some s') : s'.running = [] := by
  simp only [step, Option.map_eq_some_iff] at h
  obtain ⟨m, _, rfl⟩ := h
  simp [collect]

/-- Frames that started in different ticks before `tick`, `n` of them, are not all young. -/
theorem oldest {l : List Frame} {tick : Nat} (sorted : l.Pairwise (·.tick < ·.tick))
    (before : ∀ f ∈ l, f.tick < tick) : ∀ f ∈ l.head?, f.tick + l.length ≤ tick := by
  induction l with
  | nil => simp
  | cons f l ih =>
    have ⟨first, sorted⟩ := List.pairwise_cons.mp sorted
    simp only [List.head?_cons, Option.mem_def, Option.some.injEq, forall_eq', List.length_cons]
    cases l with
    | nil => have := before f (by simp); simp; omega
    | cons g l =>
      have := ih sorted (fun f hf => before f (by simp [hf])) g (by simp)
      have := first g (by simp)
      simp only [List.length_cons] at *
      omega

/-- **The program waits only for a frame that began at least `running` ticks ago.** It has to wait
if as many frames are at the card as there can be and the oldest is not finished. -/
theorem waits_only_for_old {z : Sizes} (some_ : 1 ≤ z.running) (outputs : z.running ≤ z.outputs)
    (surfaces : z.running < z.surfaces) {events : List (Event × Nat)} {s : State}
    (h : run z 0 (start z) events = some s) (full : z.running ≤ s.running.length) :
    ∀ f ∈ s.running.head?, f.tick + z.running ≤ events.length := by
  obtain ⟨s', e, good⟩ := good_run some_ outputs surfaces events (good_start z)
  obtain rfl : s = s' := Option.some.inj (h.symm.trans e)
  intro f hf
  have := oldest good.sorted good.before f hf
  omega

/-! ## The encoder -/

/-- `RUNNING`, as many output buffers, and `SURFACES`. -/
def encoder : Sizes := ⟨2, 2, 3⟩

theorem encoder_never_fails (events : List (Event × Nat)) :
    ∃ s, run encoder 0 (start encoder) events = some s ∧ s.running.length ≤ 2 :=
  never_fails (by decide) (by decide) (by decide) events

/-- **One buffer or one surface less is not enough**, if the card is slow. -/
theorem fewest :
    run { encoder with outputs := 1 } 0 (start { encoder with outputs := 1 })
      [(.new, 0), (.new, 0)] = none ∧
    run { encoder with surfaces := 2 } 0 (start { encoder with surfaces := 2 })
      [(.new, 0), (.new, 0), (.new, 0)] = none := by decide

end Latch.Buffers

#print axioms Latch.Buffers.never_fails
#print axioms Latch.Buffers.buffers_apart
#print axioms Latch.Buffers.surface_is_free
#print axioms Latch.Buffers.direct_leaves_nothing
#print axioms Latch.Buffers.waits_only_for_old
#print axioms Latch.Buffers.encoder_never_fails
#print axioms Latch.Buffers.fewest
