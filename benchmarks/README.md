# Benchmarks

Speed depends on the computer, so the numbers live here and not in the [decisions](../docs/decisions.md). Every computer has one file in [results](results).

## Test a computer

Close games and all recorders first, Latch too. The test takes three to five minutes, plus the build. No window opens.

```powershell
powershell -ExecutionPolicy Bypass -File benchmarks\run.ps1 -Folder "$HOME\Videos\Latch"
```

`-Folder` is where the clips would be saved. The test writes about 6 GB there and deletes them again. `-Megabytes 256` halves that. Copies smaller than that are too short to compare.

The result is a new file in `benchmarks\results`. It names the processor, the graphics card, the driver and the drive of the clips, but not the computer or its user.

### Without Rust

1. On a computer with Rust, run `cargo build --release -p latch-bench --bins --examples`.
2. Copy the folder `benchmarks`, `target\release\latch-bench.exe` and the three programs of `target\release\examples` into one folder.
3. On the other computer, run the same command with `-Programs` and that folder.

## The programs

| Program | Question |
|---|---|
| `latch-bench [options] [folder]` | How fast is every encoder, how large are its files, and how much does a game lose? |
| `save <folder> [MB] [rounds]` | How fast is a clip saved, and would another order of reading and writing be faster? |
| `ring [minutes] [Mbps]` | How long does the recording wait for the buffer? |
| `usage [seconds] latch obs64` | How much processor time and memory do running programs take? |

`latch-bench` takes about half a minute. With `--maximum`, `--ten-bit` and `--full-colour` it asks for a better picture. A GPU that cannot do that gets the usual format, and the table shows which one it was.

The last three are in [crates/bench/examples](../crates/bench/examples) and run with `cargo run --release -p latch-bench --example <name> -- <arguments>`. They are not part of the installer.

To compare Latch with another recorder, start both with the same settings, let them record and run `usage 60 latch obs64`.

## The picture

The quality in the results compares a clip with the raw picture of the screen, never with a clip of another recorder. The programs for it are not kept here. To repeat it:

1. Open a page of the [UFO Test](https://testufo.com) in full screen.
2. Take a second of pictures from Desktop Duplication and store them without compression.
3. Send the same pictures through the converter and the encoder of Latch.
4. Decode the clip with FFmpeg and take the colour difference (dE2000) of every pixel to the raw picture. Look at the worst 1 % too, not only at the mean: that is where coloured text and thin lines are.

## Rules for a fair test

- Compare only numbers of the same run. The speed of a graphics card or an SSD changes from one hour to the next.
- Repeat every variant and alternate them: A, B, B, A.
- Run nothing else, not even a second copy of Latch.
- Let the drive rest between two copies. Many SSDs get slower after a few gigabytes.
- Count processor cycles, not processor time. Windows measures time in steps of 15 ms.
- Decide before the test what counts as a gain. Latch uses 5 % of its processor cycles or 10 % of the time to save a clip.
