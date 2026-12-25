/-!
# What the encoder saves

Two programs that encode the same frames, seen as lists of what they do in each tick: calls, the
thread that makes them, and bytes that they read and write. Between two ticks every thread sleeps. A
thread that wakes up starts with cold caches, so a wake-up has a price of its own.

What a call, a wake-up or a byte costs depends on the computer. It can be measured but not proven.
So the theorems hold for every price list, and the prices are left open. The same list can stand for
cycles of the processor, for time of the card or for bytes in memory.

Proven:

* `cheaper_iff`: a program is cheaper at every price exactly if it does not do more of anything. So
  a comparison of counts says all that can be said without prices.
* `wakes_ge`, `one_wake`, `two_wakes`: in a tick at least as many threads wake up as take part. One
  thread that does everything wakes up once, and once more for each time that it waits for the card.
* `saves`: a program that does everything on one thread saves a wake-up in every tick that another
  one spreads over two threads, whatever the order in which they take turns.
* `per_frame`, `cheaper`: for a frame `crates/intel` does nothing more often than oneVPL and some
  things less often. So it is cheaper on every computer.
* `direct_saves`, `direct_cheaper`: the same for a picture that is read straight from Windows, if
  oneVPL waits for the card too. It saves the conversion, but the program has to wait.
* `depends`: whether it is cheaper to read a picture straight from Windows or to convert it is a
  question of prices. No count can answer it.

That both programs really do what the lists say is not part of the proof. The calls and threads of
oneVPL come from a recording, which can be repeated. That it waits is concluded from the event that
it registers for every frame, and the copy inside it was read in its public code for Linux. Its
locks and its lists of tasks are left out, so it does more than the list says. The other two lists
were written after the source.
-/

namespace Latch.Work

inductive Kind where
  /-- Conversion or copy of a picture into a texture of the encoder. -/
  | picture
  /-- The calls for one frame: register the event, submit, end the frame. -/
  | event
  | submit
  | finish
  /-- Waiting for the card. -/
  | wait
  /-- Question for the sizes of finished frames. -/
  | ask
  /-- Mapping an output buffer. -/
  | map
  /-- Handing a frame or its data over to another thread. -/
  | hand
  /-- A thread that wakes up. -/
  | wake
  /-- Encoded bytes. -/
  | read
  | written
  deriving DecidableEq, Repr

def kinds : List Kind :=
  [.picture, .event, .submit, .finish, .wait, .ask, .map, .hand, .wake, .read, .written]

structure Call where
  thread : Nat
  kind : Kind
  read : Nat := 0
  written : Nat := 0
  deriving DecidableEq, Repr

/-- What happens in one tick, in order. -/
abbrev Tick := List Call

/-- How often a thread starts to work, if the threads take turns like this. -/
def wakes : List Nat → Nat
  | [] => 0
  | [_] => 1
  | a :: b :: rest => (if a = b then 0 else 1) + wakes (b :: rest)

/-- How often something happens in a tick. A thread that waits has to wake up again. -/
def Tick.amount (tick : Tick) : Kind → Nat
  | .wake => wakes (tick.map (·.thread)) + tick.countP (·.kind = .wait)
  | .read => (tick.map (·.read)).sum
  | .written => (tick.map (·.written)).sum
  | k => tick.countP (·.kind = k)

def amount (ticks : List Tick) (k : Kind) : Nat := (ticks.map (·.amount k)).sum

/-- Everything has its price. -/
def cost (price amount : Kind → Nat) : Nat := (kinds.map fun k => price k * amount k).sum

/-- **Not more of anything is the same as cheaper at every price.** -/
theorem cheaper_iff (a b : Kind → Nat) :
    (∀ price, cost price a ≤ cost price b) ↔ ∀ k, a k ≤ b k := by
  constructor
  · intro h k
    have := h fun q => if q = k then 1 else 0
    cases k <;> simpa [cost, kinds] using this
  · intro h price
    simp only [cost, kinds, List.map_cons, List.map_nil, List.sum_cons, List.sum_nil]
    have m (k : Kind) := Nat.mul_le_mul_left (price k) (h k)
    have := m .picture; have := m .event; have := m .submit; have := m .finish; have := m .wait
    have := m .ask; have := m .map; have := m .hand; have := m .wake; have := m .read
    have := m .written
    omega

/-! ## Waking up -/

/-- The threads that take part. -/
def distinct : List Nat → List Nat
  | [] => []
  | a :: rest => if a ∈ rest then distinct rest else a :: distinct rest

/-- **Every thread that takes part has to wake up.** -/
theorem wakes_ge (threads : List Nat) : (distinct threads).length ≤ wakes threads := by
  induction threads with
  | nil => simp [distinct]
  | cons a rest ih =>
    cases rest with
    | nil => simp [distinct, wakes]
    | cons b rest =>
      rw [distinct, wakes]
      by_cases h : a = b
      · subst h
        simpa using ih
      · by_cases m : a ∈ b :: rest
        · rw [ite_eq_left m, ite_eq_right h]
          omega
        · rw [ite_eq_right m, ite_eq_right h, List.length_cons]
          omega

/-- One thread wakes up once, however many calls it makes. -/
theorem one_wake {thread : Nat} {threads : List Nat} (some_ : threads ≠ [])
    (h : ∀ t ∈ threads, t = thread) : wakes threads = 1 := by
  induction threads with
  | nil => contradiction
  | cons a rest ih =>
    cases rest with
    | nil => rfl
    | cons b rest =>
      have ha := h a (by simp)
      have hb := h b (by simp)
      have := ih (by simp) fun t ht => h t (by simp [ht])
      simp [wakes, ha, hb] at this ⊢
      exact this

theorem wakes_pos (a : Nat) (rest : List Nat) : 1 ≤ wakes (a :: rest) := by
  induction rest generalizing a with
  | nil => simp [wakes]
  | cons b rest ih => have := ih b; rw [wakes]; omega

/-- **Two threads that take turns wake up twice at least**, in any order. -/
theorem two_wakes {threads : List Nat} {a b : Nat} (ha : a ∈ threads) (hb : b ∈ threads)
    (h : a ≠ b) : 2 ≤ wakes threads := by
  have same : ∀ l : List Nat, wakes l ≤ 1 → ∀ x ∈ l, ∀ y ∈ l, x = y := by
    intro l
    induction l with
    | nil => simp
    | cons c rest ih =>
      cases rest with
      | nil => simp
      | cons d rest =>
        intro few
        have := wakes_pos d rest
        rw [wakes] at few
        by_cases e : c = d
        · subst e
          have := ih (by omega)
          intro x hx y hy
          exact this x (by simpa using hx) y (by simpa using hy)
        · rw [ite_eq_right e] at few
          omega
  by_cases few : wakes threads ≤ 1
  · exact absurd (same threads few a ha b hb) h
  · omega

theorem amount_cons (tick : Tick) (ticks : List Tick) (k : Kind) :
    amount (tick :: ticks) k = tick.amount k + amount ticks k := by
  simp [amount]

/-- Whether more than one thread takes part. -/
def Tick.shared (tick : Tick) : Bool := tick.any fun a => tick.any fun b => a.thread != b.thread

/-- **One thread saves a wake-up in every tick that is shared otherwise, at any price.** `one` does
all calls of a tick on one thread, `two` does something in every tick. Everything else is compared
as it was counted. All conditions can be checked on a recording. -/
theorem saves {one two : List Tick} (length : one.length ≤ two.length)
    (calls : ∀ k ≠ .wake, amount one k ≤ amount two k)
    (single : ∀ tick ∈ one, tick.shared = false) (busy : [] ∉ two) (price : Kind → Nat) :
    cost price (amount one) + two.countP (·.shared) * price .wake ≤ cost price (amount two) := by
  have few : amount one .wake ≤ one.length + amount one .wait := by
    clear length calls busy
    induction one with
    | nil => simp [amount]
    | cons tick one ih =>
      have := ih fun t ht => single t (by simp [ht])
      have alone := single tick (by simp)
      have : tick.amount .wake ≤ 1 + tick.amount .wait := by
        cases tick with
        | nil => simp [Tick.amount, wakes]
        | cons c rest =>
          have : wakes ((c :: rest).map (·.thread)) = 1 :=
            one_wake (thread := c.thread) (by simp) fun t ht => by
              obtain ⟨d, hd, rfl⟩ := List.mem_map.mp ht
              simp only [Tick.shared, List.any_eq_false] at alone
              have := alone d hd
              simp only [List.any_eq_true, not_exists] at this
              simpa using this c
          simp only [Tick.amount]
          omega
      rw [amount_cons, amount_cons, List.length_cons]
      omega
  have many : two.length + two.countP (·.shared) + amount two .wait ≤ amount two .wake := by
    clear length calls few single
    induction two with
    | nil => simp [amount]
    | cons tick two ih =>
      have := ih fun h => busy (by simp [h])
      have here : 1 + (if tick.shared then 1 else 0) + tick.amount .wait ≤ tick.amount .wake := by
        simp only [Tick.amount]
        split
        · next h =>
          simp only [Tick.shared, List.any_eq_true, bne_iff_ne] at h
          obtain ⟨a, ha, b, hb, h⟩ := h
          have := two_wakes (List.mem_map_of_mem (f := (·.thread)) ha)
            (List.mem_map_of_mem (f := (·.thread)) hb) h
          omega
        · cases tick with
          | nil => simp at busy
          | cons c rest =>
            have := wakes_pos c.thread (rest.map (·.thread))
            simp only [List.map_cons]
            omega
      rw [amount_cons, amount_cons, List.length_cons, List.countP_cons]
      omega
  have m (k : Kind) (h : k ≠ .wake) := Nat.mul_le_mul_left (price k) (calls k h)
  have waits := calls .wait (by decide)
  have wake := Nat.mul_le_mul_left (price .wake)
    (show amount one .wake + two.countP (·.shared) ≤ amount two .wake by omega)
  rw [Nat.mul_add, Nat.mul_comm (price .wake) (two.countP _)] at wake
  simp only [cost, kinds, List.map_cons, List.map_nil, List.sum_cons, List.sum_nil]
  have := m .picture (by decide); have := m .event (by decide); have := m .submit (by decide)
  have := m .finish (by decide); have := m .wait (by decide); have := m .ask (by decide)
  have := m .map (by decide); have := m .hand (by decide); have := m .read (by decide)
  have := m .written (by decide)
  omega

/-! ## One frame -/

/-- One tick at a steady pace with oneVPL. The program takes the data of an earlier frame, converts
the picture and hands the frame over. The rest happens on a thread of the runtime, which copies the
data once more than needed. `waits`: it sleeps until the card has finished. -/
def runtime (waits : Bool) (bytes : Nat) : Tick :=
  [⟨0, .hand, bytes, bytes⟩, ⟨0, .picture, 0, 0⟩, ⟨0, .hand, 0, 0⟩, ⟨1, .event, 0, 0⟩,
    ⟨1, .submit, 0, 0⟩, ⟨1, .finish, 0, 0⟩] ++ (if waits then [⟨1, .wait, 0, 0⟩] else []) ++
    [⟨1, .ask, 0, 0⟩, ⟨1, .map, bytes, bytes⟩]

/-- Taking a frame: the program reads the data to find their end, copies them once and clears the
buffer. `asks`: once in 256 frames it asks the driver for the sizes too. -/
def take (asks : Bool) (bytes : Nat) : Tick :=
  ⟨0, .map, bytes + bytes, bytes + bytes⟩ :: if asks then [⟨0, .ask, 0, 0⟩] else []

/-- The same tick without oneVPL. The card converts this picture and encodes the one before. The
frame that started a tick ago is finished by now. -/
def own (asks : Bool) (bytes : Nat) : Tick :=
  ⟨0, .picture, 0, 0⟩ :: take asks bytes ++ [⟨0, .event, 0, 0⟩, ⟨0, .submit, 0, 0⟩,
    ⟨0, .finish, 0, 0⟩]

/-- The card reads the picture straight from Windows, and the program waits for it. -/
def direct (asks : Bool) (bytes : Nat) : Tick :=
  [⟨0, .event, 0, 0⟩, ⟨0, .submit, 0, 0⟩, ⟨0, .finish, 0, 0⟩, ⟨0, .wait, 0, 0⟩] ++ take asks bytes

/-- **Per frame the encoder saves the question for the size, both handovers, the wait and two
wake-ups.** Everything else is the same. -/
theorem per_frame (bytes : Nat) (price : Kind → Nat) :
    cost price (runtime true bytes).amount = cost price (own false bytes).amount +
      price .ask + 2 * price .hand + price .wait + 2 * price .wake := by
  simp only [cost, kinds, List.map_cons, List.map_nil, List.sum_cons, List.sum_nil, Tick.amount,
    runtime, own, take, wakes, List.countP_cons, List.countP_nil, ite_true, Bool.false_eq_true,
    ite_false, List.cons_append, List.nil_append]
  simp [Nat.mul_add]
  omega

/-- **Cheaper at every price**, whether oneVPL waits or not, and also in the ticks that ask. -/
theorem cheaper (asks waits : Bool) (bytes : Nat) (price : Kind → Nat) :
    cost price (own asks bytes).amount ≤ cost price (runtime waits bytes).amount := by
  refine (cheaper_iff _ _).mpr (fun k => ?_) price
  cases asks <;> cases waits <;> cases k <;> simp [Tick.amount, runtime, own, take, wakes]

/-- **A picture straight from Windows saves the conversion, the question, both handovers and a
wake-up.** -/
theorem direct_saves (bytes : Nat) (price : Kind → Nat) :
    cost price (runtime true bytes).amount = cost price (direct false bytes).amount +
      price .picture + price .ask + 2 * price .hand + price .wake := by
  simp only [cost, kinds, List.map_cons, List.map_nil, List.sum_cons, List.sum_nil, Tick.amount,
    runtime, direct, take, wakes, List.countP_cons, List.countP_nil, ite_true, Bool.false_eq_true,
    ite_false, List.cons_append, List.nil_append]
  simp [Nat.mul_add]
  omega

theorem direct_cheaper (asks : Bool) (bytes : Nat) (price : Kind → Nat) :
    cost price (direct asks bytes).amount ≤ cost price (runtime true bytes).amount := by
  refine (cheaper_iff _ _).mpr (fun k => ?_) price
  cases asks <;> cases k <;> simp [Tick.amount, runtime, direct, take, wakes]

/-- **Straight from Windows or converted is a question of prices**: a wait and a wake-up against a
conversion. -/
theorem depends (asks : Bool) (bytes : Nat) (price : Kind → Nat) :
    cost price (direct asks bytes).amount + price .picture =
      cost price (own asks bytes).amount + price .wait + price .wake := by
  cases asks <;>
  · simp only [cost, kinds, List.map_cons, List.map_nil, List.sum_cons, List.sum_nil, Tick.amount,
      direct, own, take, wakes, List.countP_cons, List.countP_nil, ite_true, Bool.false_eq_true,
      ite_false, List.cons_append, List.nil_append]
    simp [Nat.mul_add]
    omega

end Latch.Work

#print axioms Latch.Work.cheaper_iff
#print axioms Latch.Work.wakes_ge
#print axioms Latch.Work.one_wake
#print axioms Latch.Work.two_wakes
#print axioms Latch.Work.saves
#print axioms Latch.Work.per_frame
#print axioms Latch.Work.cheaper
#print axioms Latch.Work.direct_saves
#print axioms Latch.Work.direct_cheaper
#print axioms Latch.Work.depends
