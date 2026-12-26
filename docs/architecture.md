# Architecture

Latch consists of three programs:

- **`latch.exe`** records and stays in the notification area.
- **`latch-settings.exe`** lives only while its window is open. It talks to `latch.exe` through a local pipe that only the same user can open. The recorder never loads any code of the window.
- **`latch-bench.exe`** lives only while the PC test runs. The window starts it and reads the result from its output. A driver that hangs during the test cannot stop the recording.

## The way of a frame

1. **Capture.** The video thread waits for the next frame time and takes the picture from Desktop Duplication. While nothing changes on the screen, it sleeps.
2. **Conversion.** The video engine of the graphics card turns BGRA into the format of the encoder: P010, NV12 for 8 bits, or Y410 and AYUV for full colour. The same step changes the size, with black bars or by stretching. A small drawing puts the mouse cursor on top. Then the frame goes back to Windows.
3. **Encoding.** The texture goes to the encoder without a copy in main memory. While one picture is converted, the card encodes an earlier one, so that it can rest sooner.
4. **Buffer.** The encoded bytes are added to a block of 1 MiB, together with the sound.
5. **Clip.** To save, Latch writes an MP4 header and copies the blocks behind it.

On an Arc B the encoder can also read the picture of Windows itself, see [below](#pictures-that-need-no-conversion).

## The buffer

The buffer is a row of blocks of 1 MiB. Together they are already the `mdat` of an MP4, so no packet is touched when a clip is saved. An index in memory has the time, size and place of every packet.

Where a block lives is decided when it is full:

- **Memory:** nothing goes to the disk before a clip is saved.
- **Disk:** every block is written once, with low priority. If more than 8 MB wait, the priority is normal until the disk has caught up.
- **Mixed:** some blocks stay in memory until they expire and never reach the disk. Their number follows the free memory of the computer, up to a limit (1 GB by default). When a game needs it, more blocks go to the disk.

On the disk there is one temporary file, which bypasses the cache of Windows. Windows deletes it when Latch ends, even after a crash. It grows in steps of 256 MiB, so that it stays in large pieces.

## Saving a clip

1. Latch waits until picture and sound have reached the moment of the key press. If something clears the replay meanwhile, for example another encoder, the clip shows what there was before.
2. The recording pauses for a fraction of a millisecond, while the clip takes references to blocks and index. From then on nothing can change it.
3. The samples of the clip are listed and the header is written.
4. The blocks are copied. One thread reads ahead of the one that writes.

Long clips are saved one after the other. Requests for the same game, folder and length that arrive meanwhile become one clip that ends with the last of them, as long as nothing recorded gets lost. The oldest waiting one is kept until the running clip is complete, so nothing is lost if that fails.

[Proofs](proofs) shows with Lean what these algorithms guarantee and what they cost.

## Time

Picture and sound use the same clock, the performance counter of Windows. A picture that comes while Latch waits for it gets the frame in which it came, even if it is found a little later. One that is already there gets the frame in which Latch looks. Every packet of sound says when it was recorded. Gaps become silence, and the difference between the clock of the sound card and that of the computer is corrected little by little.

There is a key frame every two seconds of time. Counting frames would not work: a still screen gives only two per second, and a clip can only start at a key frame.

If nothing was recorded for more than five seconds, for example because the computer slept, the replay starts again with the next key frame. So no clip jumps over missing time. Until then the old replay can still be saved.

## Sound

One thread reads all sources every 20 ms. Windows can record the sound of one program, or everything except one program. That keeps Discord out of the desktop track when it has a track of its own.

Microsoft describes both for a program and all processes below it. In a test, a process further down than a direct child was still heard. Discord plays its sound in a direct child.

The track "Tudo" (everything) is the mix of the others. A silent track is not encoded.

While a microphone is recorded, Windows runs noise suppression and other effects for it, also when it is off or muted. So after five seconds of nothing but zeros Latch opens it again in raw mode, which has no effects, and the first other sample changes it back. Silence stays the same in the clip, and only the first tenth of a second of the sound after it comes without effects. A second thread opens microphones, because the sound of programs cannot wait that long. And a microphone has to deliver sound in raw mode once before it is used, otherwise nobody would notice that it is on again. `microphones.txt`, next to the configuration, lists those that did.

## Graphics cards

Every way to an encoder implements the trait `Encoder` in `crates/encode/src/lib.rs`: it gives textures, takes frames and returns packets.

| Way | File | Cards |
|---|---|---|
| Driver of Intel | `intel.rs`, crate `latch-intel` | Arc B, only HEVC |
| oneVPL | `vpl.rs` | Intel |
| NVENC | `nvenc.rs` | NVIDIA |
| Media Foundation | `mf.rs` | Every card whose driver registers an encoder in Windows |

The function `backends` lists the ways for each vendor, the best one first, and `open` uses the first that works. The driver of Intel is not in that list. The recorder and the PC test try it first, see below. The option "Acesso à placa" (access to the card) can choose the one of Windows.

No driver has to accept every option. So each way asks first, and all but the driver of Intel go down a ladder of simpler options. That one does all that is wanted or leaves it to oneVPL. An encoder that cannot do ten bits or full colour gets the usual format.

Key frames, decode times and headers are the same for all and live in `packager.rs`. A new way needs an `Encoder` and a place in `backends`.

### The driver of Intel

oneVPL is a library between a program and the driver of Intel. For HEVC on an Arc B Latch calls the driver itself. With the same settings the frames are the same, but no thread of oneVPL has to wake up for them, and there are fewer calls.

Intel does not document these calls, and a new driver may change them. So oneVPL stays, and Latch uses it unless all of this is true:

- The card belongs to the Arc B series. Others were not tested.
- The driver expects structures of the known sizes.
- A short film came out right. A process of its own encodes it, decodes it with oneVPL and compares every block with the original, in detail and in its mean colour. This happens once for each version of the driver and each kind of video, and takes about two seconds.
- Fewer than three times something went wrong. A crash counts too, if it comes in the first minute of a recording, in the first minute after the encoder has read a picture of Windows, or while the encoder closes. A session that ends does not count, although Windows ends the program without a word.

`intel.txt`, next to the configuration, keeps the results. While it records, Latch also compares the size of nearly every frame with the one that the driver tells. It asks for 256 of them together, and for the rest at the end.

### Pictures that need no conversion

In full colour with 8 bits this encoder takes BGRA, which is what the screen has. If the picture also has the size of the clip, a height that is a multiple of 8 and no mouse cursor, the encoder reads it from the texture of Windows, and nothing is converted or copied. The picture goes back when the frame is finished, after 6 to 8 ms.

It is gone then, and a still screen needs the last picture again. So this is only done while new pictures keep coming, and one in thirty is converted. If the last one was not, Latch opens a new capture, because that begins with the picture on the screen. Windows hands over a black one before it, which Latch leaves out.

If the card takes too long too often, the next 18,000 pictures are converted, which is five minutes at 60 fps. All of them are converted while a clip waits for its end, and if the recording repeats equal pictures.

## The PC test

`latch-bench` records moving pictures with grain, with every codec and every way. HEVC on an Arc B goes through the driver of Intel if its film comes out right and nothing fails, and otherwise through oneVPL. What `intel.txt` says does not count here. The pictures start in the memory of the graphics card, like those of Windows, and take the same way as in a recording:

1. As fast as possible, with every picture converted, to see how much is left.
2. At the speed of a recording, to count the processor time per frame and the size of the file.
3. Next to an artificial game that uses the whole graphics card, in turns with and without a recording. This gives the loss in a game.

A recording uses the 3D part of the card for nothing but the mouse cursor. What it shares with a game is the memory of the card. So the artificial game waits for that memory most of the time, which makes it a hard case: a game that calculates more loses less. The clock of the card times its pictures, so a busy processor hardly changes the result.

The best codec wins that is twice as fast as needed, is not late next to the game, and costs the game no more than the lightest one, apart from the error of the measurement. If several qualify, the interface of the vendor comes before the one of Windows, and then AV1 before HEVC before H.264. If ten bits or full colour are on, only the codecs that come closest to that picture can win. If none qualifies, the frame rate goes down one step. If not even 30 fps work, the test suggests nothing. The size of the recording, the speed of the disk and the memory of the computer decide where the buffer goes. Length, quality, monitor, sound and hotkeys are a matter of taste and stay as they are.

## The window

The pages are in `pages.rs`, sound and test in files of their own. Controls are drawn in `widgets.rs`, colours and fonts are in `theme.rs` and movement is in `motion.rs`.

Changes that do not interrupt the recording count at once, such as hotkeys, volumes and names of tracks. The others wait for the button "Aplicar" (apply), because a new recording starts with an empty replay. `Config::restarts_recording` tells them apart.
