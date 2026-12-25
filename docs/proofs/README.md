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

Five more are about [`crates/intel`](../../crates/intel), which drives Intel GPUs without oneVPL:

| File | About | Proven | What came of it |
|---|---|---|---|
| [Follow.lean](Follow.lean) | What each frame is predicted from | Every decoder has the pictures that it needs, and no texture is overwritten too early. 4 textures are enough and 3 never are | The order of the frames, without B-frames |
| [Buffers.lean](Buffers.lean) | Surfaces and output buffers | A free one of each is always there, and every picture is encoded once and in order. A picture of Windows is free again when the program gives it back. 4 surfaces and 2 buffers are enough, and one less of either is not | The least video memory |
| [Scan.lean](Scan.lean) | Where a frame ends and where its parts begin | The first 16 zeros are always behind the data, so the end can be found without a question to the driver. A start code is the same one, no matter how many places are looked at together | A call less per frame, and a search that takes a fifth of the time |
| [Bits.lean](Bits.lean) | Writing the headers of the stream | A reader gets every value back, and no start code appears inside a header | Headers without oneVPL |
| [Work.lean](Work.lean) | Calls, threads and copies per frame | Compared with a recording of oneVPL, the library does nothing more often and some things less often. So it is cheaper on every computer, whatever a call or a copy costs there | The library itself |

The first comment of each file says exactly what is proven and what is not part of the model.

## Check them

Install [elan](https://github.com/leanprover/elan), which brings Lean, and run this from the root of the repository:

```powershell
docs\proofs\check.ps1
```

It takes less than a minute and needs no library. `lean docs\proofs\Limit.lean` checks a single file. Lean reports an error if a step is wrong. Otherwise it lists the axioms behind each theorem: `propext`, `Classical.choice` and `Quot.sound` are the usual ones, and `sorryAx` would mean that a part is missing. The proofs were checked with Lean 4.37.1.

## Do the models match the program?

A proof is about the model, not about the Rust code. So [Expected.lean](Expected.lean) prints what `Bits.lean`, `Follow.lean` and `Scan.lean` come to for 250 cases, among them every texture, reference and header of 180 frames. `cargo test` compares `crates/intel` with these lines, which are kept in [expected.txt](expected.txt). After a change in a model, `check.ps1 -Update` writes them again.

The buffer, the freezing of clips, the block count and the queue were compared once: the same random events went through both, 108,000 for the buffer and 24,000 queues, and every result was the same. Changes made on purpose in the models were noticed. The programs for that are not part of the repository, so after a change in `ring.rs` or `saves.rs` the models have to be read against the code again. The same goes for `Buffers.lean` and `Work.lean`, which are about calls to the GPU.
