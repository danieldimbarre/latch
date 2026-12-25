/-!
# A surface and a buffer for every frame

Model of `encode`, `encode_desktop`, `flush` and `free_surface` (`crates/encode/src/intel.rs`) on top
of `submit` and `collect` (`crates/intel/src/lib.rs`). A new picture goes into a free surface. The
card converts it there, and in the next tick it starts to encode it into an output buffer. At most
`running` frames are at the card. Before another one starts, the program collects those that are
finished and waits for the oldest if there are still too many. A picture can also be read straight
from Windows. The program then waits for that frame, because Windows wants the picture back.

A step is one tick of the recording. How many frames are finished when the program looks is left
open, so the theorems hold however long each frame takes.

Proven, for any mix of new, repeated and direct pictures:

* `never_fails`: with as many output buffers as frames at the card, and two surfaces more, there is
  always a free one of both. Nothing in the program checks for that case, so it must not happen.
* `buffers_apart`: a buffer is either free or belongs to one frame at the card.
* `surface_is_free`: a new picture never goes into a surface that the card reads or will read, nor
  into the one that may be repeated.
* `in_order`, `flush_sends_all`: the card gets every picture once and in order, and after the end
  none is left.
* `direct_leaves_nothing`: after a direct picture, no frame is at the card any more.
* `starts_at_once`: a surface between two direct pictures does not wait, so Windows never waits for
  two frames then.
* `waits_only_for_old`: the program only ever waits for a frame that began `running` ticks ago or
  earlier, apart from direct pictures.
* `encoder_never_fails`, `fewest`: the encoder has 2 buffers and 4 surfaces, and one less of either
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
  /-- Surface and tick of the last picture, if the card does not encode it yet. -/
  waiting : Option (Nat × Nat)
  /-- The surface that was filled last. It may be repeated. -/
  last : Option Nat
  /-- Whether the last picture belonged to Windows. -/
  direct : Bool
  /-- The ticks of all pictures that the card was given, in this order. -/
  sent : List Nat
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

/-- Makes room and starts the frame with the picture of tick `time`. `none` stands for the `expect`
that fails. -/
def submit (z : Sizes) (tick seen : Nat) (surface : Option Nat) (time : Nat) (s : State) :
    Option State :=
  match (collect (z.running - 1) seen s).free with
  | [] => none
  | output :: free => some { s with
      running := (collect (z.running - 1) seen s).running ++ [⟨tick, surface, output⟩]
      free
      sent := s.sent ++ [time] }

/-- Starts the picture that waits, if there is one. -/
def start (z : Sizes) (tick seen : Nat) (s : State) : Option State :=
  match s.waiting with
  | none => some s
  | some (surface, time) => submit z tick seen (some surface) time { s with waiting := none }

def freeSurface (surfaces : Nat) (s : State) : Option Nat :=
  (List.range surfaces).find? fun i => s.last ≠ some i ∧ ∀ f ∈ s.running, f.surface ≠ some i

/-- The picture before starts, and this one waits. After a direct one it does not. The program may
look twice for finished frames. -/
def encode (z : Sizes) (tick : Nat) (seen : Nat × Nat) (surface : Nat) (s : State) : Option State :=
  (start z tick seen.1 s).bind fun m =>
    let next := { m with waiting := some (surface, tick), last := some surface, direct := false }
    if m.direct then start z tick seen.2 next else some next

/-- One tick. `none` if no surface or no buffer is free. -/
def step (z : Sizes) (tick : Nat) (seen : Nat × Nat) (s : State) : Event → Option State
  | .idle => some s
  | .new => (freeSurface z.surfaces s).bind fun i => encode z tick seen i s
  | .again =>
    match s.last with
    | none => some s
    | some i => encode z tick seen i s
  | .direct =>
    (start z tick seen.1 s).bind fun m =>
      (submit z tick seen.2 none tick m).map fun n => collect 0 0 { n with direct := true }

/-- Ticks one after the other, from `tick` on. Each has an event and the numbers of frames that the
program finds finished. -/
def run (z : Sizes) : Nat → State → List (Event × Nat × Nat) → Option State
  | _, s, [] => some s
  | tick, s, (e, seen) :: rest => (step z tick seen s e).bind fun s => run z (tick + 1) s rest

/-- The end of the recording. -/
def flush (z : Sizes) (tick seen : Nat) (s : State) : Option State :=
  (start z tick seen s).map (collect 0 0)

def initial (z : Sizes) : State := ⟨[], List.range z.outputs, none, none, false, []⟩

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

theorem perm_submit {z : Sizes} {tick seen time : Nat} {surface : Option Nat} {s s' : State}
    (h : submit z tick seen surface time s = some s') : s'.buffers.Perm s.buffers := by
  refine List.Perm.trans ?_ (perm_collect (z.running - 1) seen s)
  unfold submit at h
  split at h
  · contradiction
  · next output free e =>
    simp only [Option.some.injEq] at h
    subst h
    simp [State.buffers, e]

theorem perm_start {z : Sizes} {tick seen : Nat} {s s' : State}
    (h : start z tick seen s = some s') : s'.buffers.Perm s.buffers := by
  unfold start at h
  split at h
  · simp only [Option.some.injEq] at h; exact h ▸ .refl _
  · have := perm_submit h; exact this

theorem perm_encode {z : Sizes} {tick surface : Nat} {seen : Nat × Nat} {s s' : State}
    (h : encode z tick seen surface s = some s') : s'.buffers.Perm s.buffers := by
  simp only [encode, Option.bind_eq_some_iff] at h
  obtain ⟨m, h1, h2⟩ := h
  refine List.Perm.trans ?_ (perm_start h1)
  split at h2
  · have := perm_start h2; exact this
  · simp only [Option.some.injEq] at h2; exact h2 ▸ .refl _

theorem perm_step {z : Sizes} {tick : Nat} {seen : Nat × Nat} {s s' : State} {e : Event}
    (h : step z tick seen s e = some s') : s'.buffers.Perm s.buffers := by
  cases e with
  | idle => simp only [step, Option.some.injEq] at h; exact h ▸ .refl _
  | new =>
    simp only [step, Option.bind_eq_some_iff] at h
    obtain ⟨_, _, h⟩ := h
    exact perm_encode h
  | again =>
    simp only [step] at h
    split at h
    · simp only [Option.some.injEq] at h; exact h ▸ .refl _
    · exact perm_encode h
  | direct =>
    simp only [step, Option.bind_eq_some_iff, Option.map_eq_some_iff] at h
    obtain ⟨m, h1, n, h2, rfl⟩ := h
    exact (perm_collect _ _ _).trans ((perm_submit h2).trans (perm_start h1))

theorem perm_run {z : Sizes} {events : List (Event × Nat × Nat)} {tick : Nat} {a s : State}
    (h : run z tick a events = some s) : s.buffers.Perm a.buffers := by
  induction events generalizing tick a with
  | nil => simp only [run, Option.some.injEq] at h; exact h ▸ .refl _
  | cons e rest ih =>
    simp only [run, Option.bind_eq_some_iff] at h
    obtain ⟨b, h1, h2⟩ := h
    exact (ih h2).trans (perm_step h1)

/-- **Every buffer is either free or belongs to one frame at the card.** So the program never hands
over a buffer that is still written or read. -/
theorem buffers_apart {z : Sizes} {events : List (Event × Nat × Nat)} {s : State}
    (h : run z 0 (initial z) events = some s) : s.buffers.Perm (List.range z.outputs) := by
  simpa [initial, State.buffers] using perm_run h

/-! ## The order of the pictures -/

/-- All pictures so far: those that the card was given, and the one that waits. -/
def State.pictures (s : State) : List Nat := s.sent ++ s.waiting.toList.map (·.2)

theorem submit_keeps {z : Sizes} {tick seen time : Nat} {surface : Option Nat} {s s' : State}
    (h : submit z tick seen surface time s = some s') :
    s'.sent = s.sent ++ [time] ∧ s'.waiting = s.waiting ∧ s'.last = s.last ∧
      s'.direct = s.direct := by
  unfold submit at h
  split at h
  · contradiction
  · simp only [Option.some.injEq] at h
    subst h
    exact ⟨rfl, rfl, rfl, rfl⟩

theorem start_keeps {z : Sizes} {tick seen : Nat} {s s' : State}
    (h : start z tick seen s = some s') :
    s'.sent = s.pictures ∧ s'.waiting = none ∧ s'.last = s.last ∧ s'.direct = s.direct := by
  unfold start at h
  split at h
  · next e =>
    simp only [Option.some.injEq] at h
    subst h
    simp [State.pictures, e]
  · next e =>
    have := submit_keeps h
    simp [State.pictures, e, this]

theorem encode_keeps {z : Sizes} {tick surface : Nat} {seen : Nat × Nat} {s s' : State}
    (h : encode z tick seen surface s = some s') :
    s'.pictures = s.pictures ++ [tick] ∧ s'.last = some surface ∧
      (s.direct = true → s'.waiting = none) := by
  simp only [encode, Option.bind_eq_some_iff] at h
  obtain ⟨m, h1, h2⟩ := h
  have ⟨sent, _, _, same⟩ := start_keeps h1
  split at h2
  · have ⟨a, b, c, _⟩ := start_keeps h2
    exact ⟨by simp [State.pictures, a, b, sent], c, fun _ => b⟩
  · next no =>
    simp only [Option.some.injEq] at h2
    subst h2
    exact ⟨by simp [State.pictures, sent], rfl, fun yes => absurd (same.trans yes) no⟩

/-- The ticks that have a picture. Before the first one there is nothing to repeat. -/
def asked (before : Bool) (tick : Nat) : List Event → List Nat
  | [] => []
  | .idle :: rest => asked before (tick + 1) rest
  | .new :: rest => tick :: asked true (tick + 1) rest
  | .again :: rest => (if before then [tick] else []) ++ asked before (tick + 1) rest
  | .direct :: rest => tick :: asked before (tick + 1) rest

theorem run_keeps {z : Sizes} {events : List (Event × Nat × Nat)} {tick : Nat} {a s : State}
    (h : run z tick a events = some s) :
    s.pictures = a.pictures ++ asked a.last.isSome tick (events.map (·.1)) := by
  induction events generalizing tick a with
  | nil => simp only [run, Option.some.injEq] at h; simp [h, asked]
  | cons e rest ih =>
    obtain ⟨e, seen⟩ := e
    simp only [run, Option.bind_eq_some_iff] at h
    obtain ⟨b, h1, h2⟩ := h
    rw [ih h2]
    cases e with
    | idle => simp only [step, Option.some.injEq] at h1; simp [h1, asked]
    | new =>
      simp only [step, Option.bind_eq_some_iff] at h1
      obtain ⟨_, _, h1⟩ := h1
      have ⟨a, c, _⟩ := encode_keeps h1
      simp [a, c, asked]
    | again =>
      simp only [step] at h1
      split at h1
      · next none_ => simp only [Option.some.injEq] at h1; subst h1; simp [asked, none_]
      · next i some_ =>
        have ⟨a, c, _⟩ := encode_keeps h1
        simp [a, c, asked, some_]
    | direct =>
      simp only [step, Option.bind_eq_some_iff, Option.map_eq_some_iff] at h1
      obtain ⟨m, h1, n, h3, rfl⟩ := h1
      have ⟨a, b, c, _⟩ := start_keeps h1
      have ⟨d, e, f, _⟩ := submit_keeps h3
      simp [State.pictures, collect, asked, a, b, c, d, e, f]

/-- **Every picture reaches the card once and in order**, except for the last one, which may still
wait. -/
theorem in_order {z : Sizes} {events : List (Event × Nat × Nat)} {s : State}
    (h : run z 0 (initial z) events = some s) :
    s.pictures = asked false 0 (events.map (·.1)) := by
  simpa [initial, State.pictures] using run_keeps h

/-- **At the end the card gets that one too**, and nothing stays there. -/
theorem flush_sends_all {z : Sizes} {tick seen : Nat} {s s' : State}
    (h : flush z tick seen s = some s') :
    s'.sent = s.pictures ∧ s'.waiting = none ∧ s'.running = [] := by
  simp only [flush, Option.map_eq_some_iff] at h
  obtain ⟨m, h, rfl⟩ := h
  have ⟨a, b, _⟩ := start_keeps h
  exact ⟨a, b, by simp [collect]⟩

/-- **After a picture of Windows no frame is at the card**, so Windows can have it back. -/
theorem direct_leaves_nothing {z : Sizes} {tick : Nat} {seen : Nat × Nat} {s s' : State}
    (h : step z tick seen s .direct = some s') : s'.running = [] ∧ s'.waiting = none := by
  simp only [step, Option.bind_eq_some_iff, Option.map_eq_some_iff] at h
  obtain ⟨m, h1, n, h2, rfl⟩ := h
  have ⟨_, a, _⟩ := start_keeps h1
  have ⟨_, b, _⟩ := submit_keeps h2
  exact ⟨by simp [collect], b.trans a⟩

/-- **A surface right after a picture of Windows does not wait.** If the next picture belongs to
Windows again, that is the only one that starts in its tick. -/
theorem starts_at_once {z : Sizes} {tick tick' : Nat} {seen seen' : Nat × Nat} {s m s' : State}
    (h1 : step z tick seen s .direct = some m) (h2 : step z tick' seen' m .new = some s') :
    s'.waiting = none := by
  have direct : m.direct = true := by
    simp only [step, Option.bind_eq_some_iff, Option.map_eq_some_iff] at h1
    obtain ⟨_, _, n, _, rfl⟩ := h1
    rfl
  simp only [step, Option.bind_eq_some_iff] at h2
  obtain ⟨_, _, h2⟩ := h2
  exact (encode_keeps h2).2.2 direct

/-! ## Enough of both -/

structure Fits (z : Sizes) (s : State) : Prop where
  few : s.running.length ≤ z.running
  buffers : s.running.length + s.free.length = z.outputs

theorem submit_fits {z : Sizes} {s : State} (h : Fits z s) (some_ : 1 ≤ z.running)
    (outputs : z.running ≤ z.outputs) (tick seen time : Nat) (surface : Option Nat) :
    ∃ s', submit z tick seen surface time s = some s' ∧ Fits z s' ∧
      ∃ n output, s'.running = s.running.drop n ++ [⟨tick, surface, output⟩] := by
  have ⟨few, buffers⟩ := h
  have room : (collect (z.running - 1) seen s).running.length ≤ z.running - 1 := by
    simp only [collect, List.length_drop]
    omega
  have both : (collect (z.running - 1) seen s).running.length +
      (collect (z.running - 1) seen s).free.length = z.outputs := by
    simp only [collect, List.length_drop, List.length_append, List.length_reverse, List.length_map,
      List.length_take]
    omega
  cases e : (collect (z.running - 1) seen s).free with
  | nil => simp [e] at both; omega
  | cons output free =>
    simp only [e, List.length_cons] at both
    refine ⟨{ s with
        running := (collect (z.running - 1) seen s).running ++ [⟨tick, surface, output⟩]
        free
        sent := s.sent ++ [time] }, by simp only [submit, e], ⟨?_, ?_⟩, _, output, rfl⟩
    · simp only [List.length_append, List.length_singleton]; omega
    · simp only [List.length_append, List.length_singleton]; omega

theorem start_fits {z : Sizes} {s : State} (h : Fits z s) (some_ : 1 ≤ z.running)
    (outputs : z.running ≤ z.outputs) (tick seen : Nat) :
    ∃ s', start z tick seen s = some s' ∧ Fits z s' ∧
      (s'.running = s.running ∨
        ∃ n surface output, s'.running = s.running.drop n ++ [⟨tick, surface, output⟩]) := by
  cases e : s.waiting with
  | none => exact ⟨s, by simp [start, e], h, .inl rfl⟩
  | some w =>
    obtain ⟨s', a, b, n, output, c⟩ :=
      submit_fits (s := { s with waiting := none }) ⟨h.few, h.buffers⟩ some_ outputs tick seen w.2
        (some w.1)
    exact ⟨s', by simp [start, e, a], b, .inr ⟨n, _, output, c⟩⟩

/-- One frame at most starts in a tick, and all started before `tick`. -/
def Apart (tick : Nat) (l : List Frame) : Prop :=
  l.Pairwise (·.tick < ·.tick) ∧ ∀ f ∈ l, f.tick < tick

theorem apart_later {tick : Nat} {l : List Frame} (h : Apart tick l) : Apart (tick + 1) l :=
  ⟨h.1, fun f hf => Nat.lt_succ_of_lt (h.2 f hf)⟩

theorem apart_add {tick : Nat} {l : List Frame} (h : Apart tick l) (n : Nat) (surface : Option Nat)
    (output : Nat) : Apart (tick + 1) (l.drop n ++ [⟨tick, surface, output⟩]) := by
  refine ⟨List.pairwise_append.mpr ⟨h.1.sublist (List.drop_sublist _ _), by simp, ?_⟩, ?_⟩
  · intro f hf g hg
    simp only [List.mem_singleton] at hg
    exact hg ▸ h.2 f (List.mem_of_mem_drop hf)
  · intro f hf
    rcases List.mem_append.mp hf with hf | hf
    · exact Nat.lt_succ_of_lt (h.2 f (List.mem_of_mem_drop hf))
    · simp only [List.mem_singleton] at hf
      simp [hf]

/-- What holds before every tick. -/
structure Good (z : Sizes) (tick : Nat) (s : State) : Prop where
  fits : Fits z s
  apart : Apart tick s.running
  /-- What waits is the last picture. -/
  tied : ∀ w ∈ s.waiting, s.last = some w.1
  /-- A picture of Windows leaves nothing behind. -/
  alone : s.direct = true → s.running = [] ∧ s.waiting = none

theorem good_encode {z : Sizes} {tick : Nat} {s : State} (h : Good z tick s)
    (some_ : 1 ≤ z.running) (outputs : z.running ≤ z.outputs) (seen : Nat × Nat) (surface : Nat) :
    ∃ s', encode z tick seen surface s = some s' ∧ Good z (tick + 1) s' := by
  obtain ⟨m, e1, fits, running⟩ := start_fits h.fits some_ outputs tick seen.1
  have ⟨_, _, _, same⟩ := start_keeps e1
  cases direct : m.direct with
  | false =>
    refine ⟨{ m with waiting := some (surface, tick), last := some surface, direct := false },
      by simp [encode, e1, direct], ⟨fits.few, fits.buffers⟩, ?_, by simp, by simp⟩
    rcases running with e | ⟨n, i, output, e⟩
    · simp only [e]; exact apart_later h.apart
    · simp only [e]; exact apart_add h.apart n i output
  | true =>
    have ⟨empty, none_⟩ := h.alone (same.symm.trans direct)
    have e : m = s := by simpa [start, none_] using e1.symm
    subst e
    obtain ⟨s', e2, fits', running'⟩ :=
      start_fits (s := { m with waiting := some (surface, tick), last := some surface, direct := false })
        ⟨fits.few, fits.buffers⟩ some_ outputs tick seen.2
    have ⟨_, nothing, _, no⟩ := start_keeps e2
    refine ⟨s', by simp only [encode, e1, Option.bind_some, direct, ite_true, e2], fits', ?_,
      by simp [nothing], by simp [no]⟩
    rcases running' with e | ⟨n, i, output, e⟩
    · simp only [e]; exact apart_later h.apart
    · simp only [e]; exact apart_add h.apart n i output

/-- Fewer than `n` numbers leave one of the first `n` out. -/
theorem one_is_free {n : Nat} {used : List Nat} (few : used.length < n) :
    ∃ i, i < n ∧ i ∉ used := by
  refine Classical.byContradiction fun none_ => ?_
  have all : List.range n ⊆ used := fun i hi =>
    Classical.byContradiction fun out => none_ ⟨i, List.mem_range.mp hi, out⟩
  have := List.nodup_range.length_le_of_subset all
  rw [List.length_range] at this
  omega

theorem surface_there {z : Sizes} {s : State} (few : s.running.length ≤ z.running)
    (surfaces : z.running + 1 < z.surfaces) : ∃ i, freeSurface z.surfaces s = some i := by
  have short : (s.last.toList ++ s.running.filterMap (·.surface)).length < z.surfaces := by
    have := List.length_filterMap_le (·.surface) s.running
    have : s.last.toList.length ≤ 1 := by cases s.last <;> simp
    rw [List.length_append]
    omega
  obtain ⟨i, hi, out⟩ := one_is_free short
  refine Option.isSome_iff_exists.mp ?_
  simp only [freeSurface, List.find?_isSome, List.mem_range, decide_eq_true_eq]
  refine ⟨i, hi, fun e => out ?_, fun f hf e => out ?_⟩
  · exact List.mem_append_left _ (by simp [e])
  · exact List.mem_append_right _ (List.mem_filterMap.mpr ⟨f, hf, e⟩)

theorem good_step {z : Sizes} {tick : Nat} {s : State} (h : Good z tick s)
    (some_ : 1 ≤ z.running) (outputs : z.running ≤ z.outputs)
    (surfaces : z.running + 1 < z.surfaces) (seen : Nat × Nat) (e : Event) :
    ∃ s', step z tick seen s e = some s' ∧ Good z (tick + 1) s' := by
  have later : Good z (tick + 1) s := ⟨h.fits, apart_later h.apart, h.tied, h.alone⟩
  cases e with
  | idle => exact ⟨s, rfl, later⟩
  | new =>
    obtain ⟨i, hi⟩ := surface_there h.fits.few surfaces
    obtain ⟨s', e, good⟩ := good_encode h some_ outputs seen i
    exact ⟨s', by simp [step, hi, e], good⟩
  | again =>
    cases last : s.last with
    | none => exact ⟨s, by simp [step, last], later⟩
    | some i =>
      obtain ⟨s', e, good⟩ := good_encode h some_ outputs seen i
      exact ⟨s', by simp [step, last, e], good⟩
  | direct =>
    obtain ⟨m, e1, fits, _⟩ := start_fits h.fits some_ outputs tick seen.1
    obtain ⟨n, e2, ⟨_, buffers⟩, _⟩ := submit_fits fits some_ outputs tick seen.2 tick none
    have done : step z tick seen s .direct = some (collect 0 0 { n with direct := true }) := by
      simp [step, e1, e2]
    have ⟨empty, nothing⟩ := direct_leaves_nothing done
    refine ⟨_, done, ⟨by simp [empty], ?_⟩, by simp [empty, Apart], by simp [nothing],
      fun _ => ⟨empty, nothing⟩⟩
    simp only [collect, List.length_drop, List.length_append, List.length_reverse, List.length_map,
      List.length_take]
    omega

theorem good_run {z : Sizes} (some_ : 1 ≤ z.running) (outputs : z.running ≤ z.outputs)
    (surfaces : z.running + 1 < z.surfaces) (events : List (Event × Nat × Nat)) {tick : Nat}
    {s : State} (h : Good z tick s) :
    ∃ s', run z tick s events = some s' ∧ Good z (tick + events.length) s' := by
  induction events generalizing tick s with
  | nil => exact ⟨s, rfl, h⟩
  | cons e rest ih =>
    obtain ⟨m, e1, h⟩ := good_step h some_ outputs surfaces e.2 e.1
    obtain ⟨s', e2, h⟩ := ih h
    refine ⟨s', by simp [run, e1, e2], ?_⟩
    rw [List.length_cons, show tick + (rest.length + 1) = tick + 1 + rest.length by omega]
    exact h

theorem good_initial (z : Sizes) : Good z 0 (initial z) :=
  ⟨⟨by simp [initial], by simp [initial]⟩, by simp [initial, Apart], by simp [initial],
    by simp [initial]⟩

/-- **There is always a free surface and a free buffer**, and never too many frames at the card. -/
theorem never_fails {z : Sizes} (some_ : 1 ≤ z.running) (outputs : z.running ≤ z.outputs)
    (surfaces : z.running + 1 < z.surfaces) (events : List (Event × Nat × Nat)) :
    ∃ s, run z 0 (initial z) events = some s ∧ s.running.length ≤ z.running := by
  obtain ⟨s, e, h⟩ := good_run some_ outputs surfaces events (good_initial z)
  exact ⟨s, e, h.fits.few⟩

/-- **The surface for a new picture is not in use**: the card does not read it, no picture waits in
it, and it is not the one that may be repeated. -/
theorem surface_is_free {z : Sizes} (some_ : 1 ≤ z.running) (outputs : z.running ≤ z.outputs)
    (surfaces : z.running + 1 < z.surfaces) {events : List (Event × Nat × Nat)} {s : State}
    (h : run z 0 (initial z) events = some s) {i : Nat} (free : freeSurface z.surfaces s = some i) :
    i < z.surfaces ∧ s.last ≠ some i ∧ (∀ w ∈ s.waiting, w.1 ≠ i) ∧
      ∀ f ∈ s.running, f.surface ≠ some i := by
  obtain ⟨s', e, good⟩ := good_run some_ outputs surfaces events (good_initial z)
  obtain rfl : s = s' := Option.some.inj (h.symm.trans e)
  have inside := List.mem_range.mp (List.mem_of_find?_eq_some free)
  have free := List.find?_some free
  simp only [decide_eq_true_eq] at free
  exact ⟨inside, free.1, fun w hw e => free.1 (e ▸ good.tied w hw), free.2⟩

/-- Frames that started in different ticks before `tick`, `n` of them, are not all young. -/
theorem oldest {l : List Frame} {tick : Nat} (h : Apart tick l) :
    ∀ f ∈ l.head?, f.tick + l.length ≤ tick := by
  induction l with
  | nil => simp
  | cons f l ih =>
    have ⟨first, sorted⟩ := List.pairwise_cons.mp h.1
    simp only [List.head?_cons, Option.mem_def, Option.some.injEq, forall_eq', List.length_cons]
    cases l with
    | nil => have := h.2 f (by simp); simp; omega
    | cons g l =>
      have := ih ⟨sorted, fun f hf => h.2 f (by simp [hf])⟩ g (by simp)
      have := first g (by simp)
      simp only [List.length_cons] at *
      omega

/-- **The program waits only for a frame that began at least `running` ticks ago.** It has to wait
if as many frames are at the card as there can be and the oldest is not finished. -/
theorem waits_only_for_old {z : Sizes} (some_ : 1 ≤ z.running) (outputs : z.running ≤ z.outputs)
    (surfaces : z.running + 1 < z.surfaces) {events : List (Event × Nat × Nat)} {s : State}
    (h : run z 0 (initial z) events = some s) (full : z.running ≤ s.running.length) :
    ∀ f ∈ s.running.head?, f.tick + z.running ≤ events.length := by
  obtain ⟨s', e, good⟩ := good_run some_ outputs surfaces events (good_initial z)
  obtain rfl : s = s' := Option.some.inj (h.symm.trans e)
  intro f hf
  have := oldest good.apart f hf
  omega

/-! ## The encoder -/

/-- `RUNNING`, as many output buffers, and `SURFACES`. -/
def encoder : Sizes := ⟨2, 2, 4⟩

theorem encoder_never_fails (events : List (Event × Nat × Nat)) :
    ∃ s, run encoder 0 (initial encoder) events = some s ∧ s.running.length ≤ 2 :=
  never_fails (by decide) (by decide) (by decide) events

/-- **One buffer or one surface less is not enough**, if the card is slow. -/
theorem fewest :
    run { encoder with outputs := 1 } 0 (initial { encoder with outputs := 1 })
      (List.replicate 3 (.new, 0, 0)) = none ∧
    run { encoder with surfaces := 3 } 0 (initial { encoder with surfaces := 3 })
      (List.replicate 4 (.new, 0, 0)) = none := by decide

end Latch.Buffers

#print axioms Latch.Buffers.never_fails
#print axioms Latch.Buffers.buffers_apart
#print axioms Latch.Buffers.surface_is_free
#print axioms Latch.Buffers.in_order
#print axioms Latch.Buffers.flush_sends_all
#print axioms Latch.Buffers.direct_leaves_nothing
#print axioms Latch.Buffers.starts_at_once
#print axioms Latch.Buffers.waits_only_for_old
#print axioms Latch.Buffers.encoder_never_fails
#print axioms Latch.Buffers.fewest
