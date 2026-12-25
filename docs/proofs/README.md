# Proofs

Every file describes one algorithm of Latch in [Lean](https://lean-lang.org) and proves what it guarantees or what it costs. Lean checks each step, so a proof holds for every order of events and every size, not only for those that a test tries.

| File | About | Proven | What came of it |
|---|---|---|---|
| [Limit.lean](Limit.lean) | What the buffer drops, and when | Unless the size limit is reached, dropping never shortens a clip. The open group of pictures can pass that limit | A flaw was found: a clip could start without its first sound. The buffer now keeps one group more |
| [Freeze.lean](Freeze.lean) | Taking a clip while the recording goes on | The list of its samples stays as it was at that moment, whatever happens next | Built. The recording waits only a fraction of the time it used to |
| [Queue.lean](Queue.lean) | Several requests in a short time | No requested moment is lost if the clips that stay are written. Pressing the hotkey again and again costs at most one more clip, if the running one is saved | Confirmed as it was |
| [Writes.lean](Writes.lean) | How much the buffer writes to the drive | With the same memory, no other choice of blocks writes less and can still save the whole replay | Nothing to gain from another choice of blocks |
| [Copy.lean](Copy.lean) | The order in which a clip is copied | Reading and writing in turns changes direction the fewest times | Measured and left out: a little faster on a SATA drive, slower on NVMe |
| [Counter.lean](Counter.lean) | Counting the blocks in memory | The count is never too low, and too high only while another thread finishes a block. A counter would always be exact | Left out: counting takes less than 0.1 % of one core |

The first comment of each file says exactly what is proven and what is not part of the model.

## Check them

Install [elan](https://github.com/leanprover/elan), which brings Lean, and run each file from the root of the repository:

```powershell
lean docs\proofs\Limit.lean
```

It takes a few seconds and needs no library. Lean reports an error if a step is wrong. Otherwise it lists the axioms behind each theorem: `propext`, `Classical.choice` and `Quot.sound` are the usual ones, and `sorryAx` would mean that a part is missing. The proofs were checked with Lean 4.37.1.

## Do the models match the program?

A proof is about the model, not about the Rust code. So the buffer, the freezing of clips, the block count and the queue were also compared with it: the same random events went through both, 108,000 for the buffer and 24,000 queues, and every result was the same. Changes made on purpose in the models were noticed. The programs for that are not part of the repository, so after a change in `ring.rs` or `saves.rs` the models have to be read against the code again.
