/-!
# The queue of clips

Model of `State::wait` and `State::next` (`crates/daemon/src/saves.rs`). A queue writes one clip at
a time. Clips that are asked for meanwhile wait, and the queue joins those that their neighbours
already show. Short and long clips have a queue each, and this is about one of them.

Proven:

* `wait_asked` and `next_asked`: the number of requests that wait for an answer does not change when
  clips are joined. That each gets one answer follows from `Done`, which can be called only once.
* `wait_shows` and `next_shows`: joining never loses a moment that was asked for, as long as the
  clips that stay are written.
* `wait_two`: equal requests never leave more than two clips waiting if their clips all overlap and
  start in the order in which they end. This is what happens when the hotkey is pressed again and
  again.
* `burst_one_more`: if the running clip is one of these too, is saved, and none ends before it, the
  others together cost one more clip. It ends at the last of them or later.
-/

namespace Latch.Queue

structure Clip where
  /-- Folder, name and length. -/
  request : Nat
  /-- First and last picture. -/
  start : Int
  stop : Int
  /-- How many wait for it: the length of `done`. -/
  asked : Nat
  deriving DecidableEq, Repr

/-- `Span::gives_way_to`: `later` can take the place of `this`, because `earlier` shows the part
that only `this` would show. -/
def givesWay (earlier this later : Clip) : Prop :=
  earlier.request = this.request ∧ this.request = later.request ∧
  earlier.start ≤ this.start ∧ this.stop ≤ later.stop ∧ later.start ≤ earlier.stop

instance (a b c : Clip) : Decidable (givesWay a b c) := by unfold givesWay; infer_instance

/-- `State::join`: whoever waits for `this` now waits for the next clip. -/
def join (this later : Clip) : Clip := { later with asked := later.asked + this.asked }

/-- `partition_point` and `insert`: the queue is sorted by the end of each clip. -/
def place (c : Clip) : List Clip → List Clip
  | [] => [c]
  | x :: xs => if x.stop ≤ c.stop then x :: place c xs else c :: x :: xs

/-- The loop of `wait`. The first argument is the clip before, which stays. -/
def squeeze (prev : Clip) : List Clip → List Clip
  | this :: later :: rest =>
    if givesWay prev this later then squeeze prev (join this later :: rest)
    else this :: squeeze this (later :: rest)
  | l => l
termination_by l => l.length

/-- `State::wait`. -/
def wait (c : Clip) (queue : List Clip) : List Clip :=
  match place c queue with
  | [] => []
  | x :: xs => x :: squeeze x xs

/-- `State::next`. `written` is the clip that was just written, if that worked. -/
def next (written : Option Clip) : List Clip → Option Clip × List Clip
  | first :: second :: rest =>
    match written with
    | none => (some first, second :: rest)
    | some w =>
      if givesWay w first second then next (some w) (join first second :: rest)
      else (some first, second :: rest)
  | first :: [] => (some first, [])
  | [] => (none, [])
termination_by l => l.length

/-! ## Every request is still waiting -/

def asked : List Clip → Nat
  | [] => 0
  | c :: l => c.asked + asked l

theorem place_asked (c : Clip) (l : List Clip) : asked (place c l) = c.asked + asked l := by
  induction l with
  | nil => simp [place, asked]
  | cons x l ih => simp only [place]; split <;> simp only [asked, ih] <;> omega

theorem squeeze_asked (prev : Clip) (l : List Clip) : asked (squeeze prev l) = asked l := by
  fun_induction squeeze prev l with
  | case1 prev this later rest way ih => rw [ih]; simp only [asked, join]; omega
  | case2 prev this later rest stay ih => simp only [asked] at ih ⊢; omega
  | case3 => rfl

theorem wait_asked (c : Clip) (queue : List Clip) :
    asked (wait c queue) = c.asked + asked queue := by
  have h := place_asked c queue
  unfold wait
  split
  · rename_i e; rw [e] at h; exact h
  · rename_i e; rw [e] at h; simp only [asked, squeeze_asked] at h ⊢; exact h

theorem next_asked (written : Option Clip) (queue : List Clip) :
    asked (next written queue).1.toList + asked (next written queue).2 = asked queue := by
  fun_induction next written queue <;> simp_all [asked, join] <;> omega

/-! ## Nothing that was asked for is lost -/

/-- `c` shows the moment `t` for the request `r`. -/
def Shows (r : Nat) (t : Int) (c : Clip) : Prop := c.request = r ∧ c.start ≤ t ∧ t ≤ c.stop

theorem place_mem (c x : Clip) (l : List Clip) : x ∈ place c l ↔ x = c ∨ x ∈ l := by
  induction l with
  | nil => simp [place]
  | cons y l ih => simp only [place]; split <;> simp only [List.mem_cons, ih] <;> grind

/-- What `this` shows is shown by the clip before it or by the one that takes over. -/
theorem covered {r : Nat} {t : Int} {prev this later : Clip} (way : givesWay prev this later)
    (sees : Shows r t this) : Shows r t prev ∨ Shows r t (join this later) := by
  obtain ⟨a, b, c, d, e⟩ := way
  obtain ⟨p, q, s⟩ := sees
  by_cases h : t ≤ prev.stop
  · exact .inl ⟨by omega, by omega, h⟩
  · exact .inr ⟨by simp only [join]; omega, by simp only [join]; omega, by simp only [join]; omega⟩

theorem squeeze_shows {r : Nat} {t : Int} (prev : Clip) (l : List Clip) :
    (∃ x ∈ prev :: l, Shows r t x) → ∃ x ∈ prev :: squeeze prev l, Shows r t x := by
  fun_induction squeeze prev l with
  | case1 prev this later rest way ih =>
    intro ⟨x, mem, sees⟩
    apply ih
    simp only [List.mem_cons] at mem
    rcases mem with rfl | rfl | rfl | mem
    · exact ⟨x, by simp, sees⟩
    · rcases covered way sees with h | h
      · exact ⟨prev, by simp, h⟩
      · exact ⟨join x later, by simp, h⟩
    · exact ⟨join this x, by simp, sees⟩
    · exact ⟨x, by simp [mem], sees⟩
  | case2 prev this later rest stay ih =>
    intro ⟨x, mem, sees⟩
    simp only [List.mem_cons] at mem ih ⊢
    rcases mem with rfl | mem
    · exact ⟨x, .inl rfl, sees⟩
    · have ⟨y, my, sy⟩ := ih ⟨x, mem, sees⟩
      exact ⟨y, .inr my, sy⟩
  | case3 => exact id

/-- **No moment is lost when a clip starts to wait.** -/
theorem wait_shows {r : Nat} {t : Int} (c : Clip) (queue : List Clip)
    (h : ∃ x ∈ c :: queue, Shows r t x) : ∃ x ∈ wait c queue, Shows r t x := by
  obtain ⟨x, mem, sees⟩ := h
  have mem : x ∈ place c queue := (place_mem c x queue).2 (by simpa using mem)
  unfold wait
  split
  · rename_i e; rw [e] at mem; simp at mem
  · rename_i e; rw [e] at mem; exact squeeze_shows _ _ ⟨x, mem, sees⟩

/-- **No moment is lost when the next clip is chosen.** It is in the clip that was just written, in
the next one or in one that still waits. -/
theorem next_shows {r : Nat} {t : Int} (written : Option Clip) (queue : List Clip) :
    (∃ x ∈ queue, Shows r t x) →
      (∃ x ∈ written, Shows r t x) ∨ (∃ x ∈ (next written queue).1, Shows r t x) ∨
        ∃ x ∈ (next written queue).2, Shows r t x := by
  fun_induction next written queue with
  | case1 first second rest =>
    intro ⟨x, mem, sees⟩
    simp only [List.mem_cons] at mem
    rcases mem with rfl | mem
    · exact .inr (.inl ⟨x, rfl, sees⟩)
    · exact .inr (.inr ⟨x, by simpa using mem, sees⟩)
  | case2 first second rest w way ih =>
    intro ⟨x, mem, sees⟩
    simp only [List.mem_cons] at mem
    rcases mem with rfl | rfl | mem
    · rcases covered way sees with h | h
      · exact .inl ⟨w, rfl, h⟩
      · exact ih ⟨join x second, by simp, h⟩
    · exact ih ⟨join first x, by simp, sees⟩
    · exact ih ⟨x, by simp [mem], sees⟩
  | case3 first second rest w stay =>
    intro ⟨x, mem, sees⟩
    simp only [List.mem_cons] at mem
    rcases mem with rfl | mem
    · exact .inr (.inl ⟨x, rfl, sees⟩)
    · exact .inr (.inr ⟨x, by simpa using mem, sees⟩)
  | case4 first =>
    intro ⟨x, mem, sees⟩
    simp only [List.mem_singleton] at mem
    subst mem
    exact .inr (.inl ⟨x, rfl, sees⟩)
  | case5 => intro ⟨x, mem, _⟩; simp at mem

/-! ## How many clips wait -/

/-- Equal requests in a row: every clip overlaps every other, and one that ends later does not start
earlier. -/
def Burst (l : List Clip) : Prop := ∀ a ∈ l, ∀ b ∈ l,
  a.request = b.request ∧ b.start ≤ a.stop ∧ (a.stop ≤ b.stop → a.start ≤ b.start)

def Sorted : List Clip → Prop
  | [] => True
  | x :: l => (∀ y ∈ l, x.stop ≤ y.stop) ∧ Sorted l

theorem place_sorted (c : Clip) (l : List Clip) (h : Sorted l) : Sorted (place c l) := by
  induction l with
  | nil => simp [place, Sorted]
  | cons x l ih =>
    obtain ⟨least, rest⟩ := h
    simp only [place]
    split
    · refine ⟨fun y my => ?_, ih rest⟩
      rcases (place_mem c y l).1 my with rfl | my
      · assumption
      · exact least y my
    · refine ⟨fun y my => ?_, least, rest⟩
      simp only [List.mem_cons] at my
      rcases my with rfl | my
      · omega
      · have := least y my; omega

/-- Two clips that differ only in who waits for them. -/
def Same (a b : Clip) : Prop := a.request = b.request ∧ a.start = b.start ∧ a.stop = b.stop

theorem Burst.weaken {l m : List Clip} (h : Burst l) (sub : ∀ x ∈ m, ∃ y ∈ l, Same x y) :
    Burst m := by
  intro a ma b mb
  obtain ⟨a', ma', ha1, ha2, ha3⟩ := sub a ma
  obtain ⟨b', mb', hb1, hb2, hb3⟩ := sub b mb
  have ⟨p, q, s⟩ := h a' ma' b' mb'
  exact ⟨by omega, by omega, fun o => by have := s (by omega); omega⟩

theorem joined {this later : Clip} {l : List Clip} :
    ∀ x ∈ join this later :: l, ∃ y ∈ this :: later :: l, Same x y := by
  intro x mx
  simp only [List.mem_cons] at mx
  rcases mx with rfl | mx
  · exact ⟨later, by simp, rfl, rfl, rfl⟩
  · exact ⟨x, by simp [mx], rfl, rfl, rfl⟩

/-- Behind the first clip at most one is left, and it ends with the last request. -/
theorem squeeze_one (prev : Clip) (l : List Clip) (burst : Burst (prev :: l))
    (sorted : Sorted (prev :: l)) : squeeze prev l = [] ∧ l = [] ∨
      ∃ x, squeeze prev l = [x] ∧ (∀ y ∈ l, y.stop ≤ x.stop) ∧ ∃ y ∈ l, Same x y := by
  fun_induction squeeze prev l with
  | case1 prev this later rest way ih =>
    have order : this.stop ≤ later.stop := sorted.2.1 later (by simp)
    have burst' : Burst (prev :: join this later :: rest) := burst.weaken (by
      intro x mx
      simp only [List.mem_cons] at mx
      rcases mx with rfl | rfl | mx
      · exact ⟨x, by simp, rfl, rfl, rfl⟩
      · exact ⟨later, by simp, rfl, rfl, rfl⟩
      · exact ⟨x, by simp [mx], rfl, rfl, rfl⟩)
    have sorted' : Sorted (prev :: join this later :: rest) := by
      refine ⟨fun y my => ?_, sorted.2.2.1, sorted.2.2.2⟩
      simp only [List.mem_cons] at my
      rcases my with rfl | my
      · exact sorted.1 later (by simp)
      · exact sorted.1 y (by simp [my])
    rcases ih burst' sorted' with ⟨_, no⟩ | ⟨x, eq, last, y, my, same⟩
    · simp at no
    · refine .inr ⟨x, eq, fun z mz => ?_, ?_⟩
      · have top : later.stop ≤ x.stop := last (join this later) (by simp)
        simp only [List.mem_cons] at mz
        rcases mz with rfl | rfl | mz
        · omega
        · exact top
        · exact last z (by simp [mz])
      · obtain ⟨z, mz, s⟩ := joined y my
        exact ⟨z, mz, same.1.trans s.1, same.2.1.trans s.2.1, same.2.2.trans s.2.2⟩
  | case2 prev this later rest stay ih =>
    exfalso
    apply stay
    have a := burst prev (by simp) this (by simp)
    have b := burst this (by simp) later (by simp)
    have c := burst prev (by simp) later (by simp)
    exact ⟨a.1, b.1, a.2.2 (sorted.1 this (by simp)), sorted.2.1 later (by simp), c.2.1⟩
  | case3 prev l short =>
    match l, short with
    | [], _ => exact .inl ⟨rfl, rfl⟩
    | [x], _ => exact .inr ⟨x, rfl, by simp, x, by simp, rfl, rfl, rfl⟩
    | a :: b :: m, short => exact absurd rfl (short a b m)

/-- What `wait` leaves after equal requests. -/
theorem wait_shape (c : Clip) (queue : List Clip) (burst : Burst (c :: queue))
    (sorted : Sorted queue) :
    (∃ x, wait c queue = [x] ∧ queue = [] ∧ x = c) ∨
    ∃ x y, wait c queue = [x, y] ∧ x.stop ≤ y.stop ∧ (∀ z ∈ c :: queue, z.stop ≤ y.stop) ∧
      ∀ z ∈ [x, y], ∃ o ∈ c :: queue, Same z o := by
  have mem := fun x => place_mem c x queue
  have order := place_sorted c queue sorted
  unfold wait
  split
  · rename_i e; have := (mem c).2 (.inl rfl); rw [e] at this; simp at this
  · rename_i x xs e
    rw [e] at order
    have from_ : ∀ z ∈ x :: xs, z ∈ c :: queue := fun z mz => by
      have := (mem z).1 (e ▸ mz); simpa using this
    have burst' : Burst (x :: xs) :=
      burst.weaken fun z mz => ⟨z, from_ z mz, rfl, rfl, rfl⟩
    rcases squeeze_one x xs burst' order with ⟨eq, none⟩ | ⟨y, eq, last, o, mo, same⟩
    · subst none
      refine .inl ⟨x, by rw [eq], ?_, ?_⟩
      · cases queue with
        | nil => rfl
        | cons q qs =>
          exfalso
          have : (place c (q :: qs)).length = (q :: qs).length + 1 := place_length c _
          rw [e] at this
          simp at this
      · have := (mem c).2 (.inl rfl)
        rw [e] at this
        simp only [List.mem_cons, List.not_mem_nil, or_false] at this
        exact this.symm
    · refine .inr ⟨x, y, by rw [eq], ?_, fun z mz => ?_, fun z mz => ?_⟩
      · have := order.1 o mo; have := same.2.2; omega
      · have : z ∈ x :: xs := e ▸ (mem z).2 (by simpa using mz)
        simp only [List.mem_cons] at this
        rcases this with rfl | mz
        · have := order.1 o mo; have := same.2.2; omega
        · exact last z mz
      · simp only [List.mem_cons, List.not_mem_nil, or_false] at mz
        rcases mz with rfl | rfl
        · exact ⟨z, from_ z (by simp), rfl, rfl, rfl⟩
        · exact ⟨o, from_ o (by simp [mo]), same⟩
where
  place_length (c : Clip) (l : List Clip) : (place c l).length = l.length + 1 := by
    induction l with
    | nil => rfl
    | cons x l ih => simp only [place]; split <;> simp [ih]

/-- **Never more than two clips wait**, however many of these requests come. -/
theorem wait_two (c : Clip) (queue : List Clip) (burst : Burst (c :: queue))
    (sorted : Sorted queue) : (wait c queue).length ≤ 2 := by
  rcases wait_shape c queue burst sorted with ⟨x, h, _⟩ | ⟨x, y, h, _⟩ <;> simp [h]

/-- The queue after several requests, from the first to the last. -/
def press (queue : List Clip) : List Clip → List Clip
  | [] => queue
  | c :: more => press (wait c queue) more

/-- The queue during a row of requests: at most two clips, sorted, and for every request one of them
ends when it does or later. -/
theorem press_shape (more : List Clip) : ∀ (queue all : List Clip), Burst all →
    (∀ c ∈ more, c ∈ all) → queue.length ≤ 2 → Sorted queue →
    (∀ z ∈ queue, ∃ o ∈ all, Same z o) →
    (press queue more).length ≤ 2 ∧ Sorted (press queue more) ∧
    (∀ z ∈ press queue more, ∃ o ∈ all, Same z o) ∧
    (∀ c ∈ queue ++ more, ∃ z ∈ press queue more, c.stop ≤ z.stop) ∧
    asked (press queue more) = asked queue + asked more := by
  induction more with
  | nil =>
    intro queue all _ _ two sorted origin
    refine ⟨two, sorted, origin, fun c mc => ⟨c, ?_, Int.le_refl _⟩, by simp [press, asked]⟩
    simpa [press] using mc
  | cons c more ih =>
    intro queue all burst sub two sorted origin
    have here : Burst (c :: queue) := burst.weaken fun x mx => by
      simp only [List.mem_cons] at mx
      rcases mx with rfl | mx
      · exact ⟨x, sub x (by simp), rfl, rfl, rfl⟩
      · exact origin x mx
    have back : ∀ z ∈ c :: queue, ∃ o ∈ all, Same z o := fun z mz => by
      simp only [List.mem_cons] at mz
      rcases mz with rfl | mz
      · exact ⟨z, sub z (by simp), rfl, rfl, rfl⟩
      · exact origin z mz
    have total := wait_asked c queue
    have ⟨len, sorted', origin', ends⟩ : (wait c queue).length ≤ 2 ∧ Sorted (wait c queue) ∧
        (∀ z ∈ wait c queue, ∃ o ∈ all, Same z o) ∧
        ∀ d ∈ c :: queue, ∃ z ∈ wait c queue, d.stop ≤ z.stop := by
      rcases wait_shape c queue here sorted with ⟨x, h, empty, rfl⟩ | ⟨x, y, h, order, last, from_⟩
      · rw [h]
        refine ⟨by simp, by simp [Sorted], fun z mz => back z (by simp_all), fun d md => ?_⟩
        subst empty
        simp only [List.mem_singleton] at md
        exact ⟨x, by simp, by rw [md]; exact Int.le_refl _⟩
      · rw [h]
        refine ⟨by simp, by simp [Sorted, order], fun z mz => ?_,
          fun d md => ⟨y, by simp, last d md⟩⟩
        obtain ⟨o, mo, s⟩ := from_ z mz
        obtain ⟨p, mp, t⟩ := back o mo
        exact ⟨p, mp, s.1.trans t.1, s.2.1.trans t.2.1, s.2.2.trans t.2.2⟩
    have ⟨a, b, d, e, f⟩ :=
      ih (wait c queue) all burst (fun x mx => sub x (by simp [mx])) len sorted' origin'
    refine ⟨a, b, d, fun x mx => ?_, ?_⟩
    · simp only [List.mem_append, List.mem_cons] at mx
      have : x ∈ c :: queue ∨ x ∈ more := by simp only [List.mem_cons]; grind
      rcases this with mx | mx
      · obtain ⟨z, mz, le⟩ := ends x mx
        obtain ⟨y, my, le'⟩ := e z (by simp [mz])
        exact ⟨y, my, Int.le_trans le le'⟩
      · exact e x (by simp [mx])
    · simp only [press, asked, f, total]
      omega

/-- **All requests of a row cost one more clip.** While `running` is written, the requests `more`
arrive. If it is saved, the next clip answers all of them, ends at the last one or later, and the
queue is empty. -/
theorem burst_one_more (running : Clip) (more : List Clip) (some_ : more ≠ [])
    (burst : Burst (running :: more)) (later : ∀ c ∈ more, running.stop ≤ c.stop) :
    ∃ last, next (some running) (press [] more) = (some last, []) ∧ last.asked = asked more ∧
      ∀ c ∈ more, c.stop ≤ last.stop := by
  have ⟨two, sorted, origin, ends, total⟩ := press_shape more [] more
    (burst.weaken fun x mx => ⟨x, by simp [mx], rfl, rfl, rfl⟩) (fun _ h => h) (by simp)
    (by simp [Sorted]) (by simp)
  simp only [asked, Nat.zero_add, List.nil_append] at total ends
  match h : press [] more with
  | [] =>
    obtain ⟨c, mc⟩ := List.exists_mem_of_ne_nil _ some_
    obtain ⟨z, mz, _⟩ := ends c mc
    simp [h] at mz
  | [x] =>
    rw [h] at total ends
    refine ⟨x, by simp [next], by simpa [asked] using total, fun c mc => ?_⟩
    obtain ⟨z, mz, le⟩ := ends c mc
    simp only [List.mem_singleton] at mz
    exact mz ▸ le
  | [x, y] =>
    rw [h] at total origin sorted ends
    obtain ⟨ox, mox, sx⟩ := origin x (by simp)
    obtain ⟨oy, moy, sy⟩ := origin y (by simp)
    have a := burst running (by simp) ox (by simp [mox])
    have b := burst ox (by simp [mox]) oy (by simp [moy])
    have c := burst running (by simp) oy (by simp [moy])
    have order := sorted.1 y (by simp)
    have way : givesWay running x y := by
      obtain ⟨sx1, sx2, sx3⟩ := sx
      obtain ⟨sy1, sy2, sy3⟩ := sy
      have := a.2.2 (later ox mox)
      exact ⟨by omega, by omega, by omega, by omega, by omega⟩
    refine ⟨join x y, by simp [next, way], ?_, fun d md => ?_⟩
    · simp only [asked, join] at total ⊢
      omega
    · obtain ⟨z, mz, le⟩ := ends d md
      simp only [List.mem_cons, List.not_mem_nil, or_false] at mz
      rcases mz with rfl | rfl
      · simp only [join]; omega
      · exact le
  | _ :: _ :: _ :: _ => rw [h] at two; simp at two

end Latch.Queue

#print axioms Latch.Queue.wait_asked
#print axioms Latch.Queue.next_asked
#print axioms Latch.Queue.wait_shows
#print axioms Latch.Queue.next_shows
#print axioms Latch.Queue.wait_two
#print axioms Latch.Queue.burst_one_more
