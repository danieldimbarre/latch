# Decisions

What Latch does, what was tried and left out, and why. Speeds and sizes are true for one computer only, so the numbers are in [benchmarks/results](../benchmarks/results).

## Principles

- **The game comes first.** The 3D queue and the shader cores of the graphics card are left to it, except for a drawing as small as the mouse cursor, and writing the buffer gives way to its reads.
- **No loss of quality.** A faster way that makes a clip look or sound worse stays out.
- **Tested, not assumed.** An idea counts after a test in native code. It has to save 5 % of the processor cycles of Latch or 10 % of the time to save a clip, or remove a flaw.
- **No FFmpeg.** It decodes clips in some measurements and is not part of Latch.

Almost all processor time of a recording goes to the video driver and to Windows. The code of Latch takes about 1 %, so faster Rust changes next to nothing. What helps is to give the driver fewer frames, or less work per frame.

A test has to look at the card too, next to a game that waits for memory and next to one that calculates. What a game loses follows the bytes that the recording moves in the memory of the card. The speed of the encoder and the size of the file hardly matter for it.

## In use

### Picture

- **Desktop Duplication instead of Windows.Graphics.Capture.** It takes fewer cycles, and on a still screen the other one keeps the compositor of Windows busy. In return it loses more frames when the graphics card is full.
- **A frame goes back to Windows as soon as the card has read it.** Keeping it until the next one halves the captured frames when the card is full.
- **The encoder reads the frame of Windows itself where nothing has to be converted.** That works on an Arc B in full colour with 8 bits, at the size of the screen and without a mouse cursor. It moves the fewest bytes of all ways, so a game loses about half as much. In exchange Windows gets the frame back later, so it stops when the card is too slow.
- **The capture moves to another moment when Windows holds pictures back.** With a full card this avoids most of the lost frames and costs the game nothing.
- **Latch sleeps until the screen changes and skips equal frames.** This saves a third of the cycles on the desktop and nothing in a game.
- **A picture counts from the moment at which it came.** While the mouse moves a cursor that nobody can see, Windows wakes Latch all the time, so it looks for the next picture only four times per frame. If the moment counted at which it was found, a game with fewer pictures than the recording would stutter in the clip.
- **Size and colour in one step of the video engine.** The 3D queue stays free.
- **The mouse cursor is a small drawing.** The video engine can add it as a second picture, but then the driver of Intel does the whole step with the shader cores, and the slowest frames of a game take an eighth longer. The drawing hardly changes them.
- **To record only games, Latch looks at the active window every three seconds.** One look takes next to no time, and it also finds a window that grows or moves to the recorded monitor. The event for another active window misses both.
- **A narrow game can be stretched.** The video processor does it on the way, and the clip fills the screen in every player. The file is about twice as large as one in the size of the game.

### Encoding

- **The interface of the vendor first, the one of Windows second.** The quantiser is the number that sets the quality: a lower one looks better and makes a larger file. With the same one the interface of Windows makes larger files.
- **oneVPL instead of Direct3D 12 Video.** Same picture for a fifth of the processor time.
- **The driver of Intel instead of oneVPL, for HEVC on an Arc B.** A quarter less processor time, because no thread of the library has to wake up for a frame, and half of it where the encoder also reads the frame of Windows itself. Nobody documents these calls, so they have to pass a [test](architecture.md#the-driver-of-intel) on every computer, and oneVPL stays for everything else.
- **No B-frames there.** With them a frame has to wait for later ones, and the encoder could not read the picture of Windows. Eight quantisers in turn and three reference frames do better than the B-frames of oneVPL: files are 4 to 7 % smaller at the same mean quality. Latch spends that and more on the picture. The quantiser is 3 lower, so files get larger and nearly every frame looks better.
- **A picture is encoded while the next one is converted.** Encoding it at once keeps the card awake for longer, which takes about 4 W while nothing else runs. A game loses the same, and a frame comes out one tick later.
- **The fast setting of the encoder at the two lower qualities.** It takes less time and power, and the files get larger. At the two higher ones the picture counts more.
- **Start codes are searched for at 32 places together.** HEVC and H.264 mark the parts of a frame with them, and a file has lengths instead. One place after the other took 3 % of the processor time at 45 Mbps. Now it is a fifth of that.
- **Surfaces for Intel cards have a height that is a multiple of 8.** In full colour the driver spoiled the upper rows of other heights, such as 900.
- **Constant quality without a bitrate limit.** A hard scene makes the file larger, not worse. The size limit of the buffer then shortens the replay.
- **Ten bits are a choice.** They come a little closer to the screen at the same size, but a better quality in eight bits does at least as much and costs a game less. H.264 stays at eight, because few players can decode ten.
- **Full colour is a choice.** The usual formats store one colour for four pixels, so coloured text and thin lines turn grey. HEVC can keep the colour of every pixel, and then comes closer to the colours of the screen than AV1 one step higher, with a smaller file. It costs a game a little more, and not every program opens such a file, so it is off by default.
- **AV1 may copy blocks inside a frame.** That is free in games and saves a third of the size for text that scrolls.
- **Three B-frames in a pyramid.** Better than none at the same size, and as fast as one or seven.
- **Two frames at once in oneVPL.** With one the capture sometimes waits. Four take more memory and are not smoother.
- **A key frame every two seconds.** A clip can only start at one. Time counts and not frames, because a still screen gives only two frames per second.

### Sound

- **One thread reads all sources every 20 ms.** Events would wake it six times as often. With longer pauses sound gets lost, because Windows keeps only about 30 ms of a program. So another thread opens microphones, which takes longer than that.
- **A microphone that is off or muted is recorded without the effects of Windows.** They take about half as much processor time as the rest of the recording and change nothing about silence. With any other sound they stay, because without them it would sound different.
- **A clip waits for its last sound**, and so does a recording that stops. Sound arrives a little later than the picture of the same moment.
- **The buffer keeps a few seconds more than the replay shows.** The first sound of a clip can lie before its first picture, and a key frame can arrive between the key press and the clip.
- **The confirmation sound stays out of the clips.** Windows can hide a sound from every recording of programs. The flag for it is in the headers of Windows 10 but not in the documentation, so if it is refused, the sound plays without it. A recording of the whole device, such as the one of a remote desktop, still has the sound.

### Buffer and clips

- **The buffer has the layout of a clip**, so saving is copying.
- **The mixed mode is the default.** The whole replay in memory halves the time to save a clip, but twenty minutes take about 2 GB that a game may need. The PC test suggests it when an eighth of the memory is enough.
- **A full block goes to the disk at once or stays in memory until it expires.** Moving the oldest blocks later would write all of them.
- **Writes of the buffer have low priority, except while more than 8 MB wait.** With low priority alone a busy disk hardly serves them.
- **The buffer file grows in steps.** This takes less processor time than growing for every block.
- **Buffer and clips share a drive.** Two drives save faster, but the second one is usually that of the game, and the buffer writes all the time.
- **Long clips are saved one at a time.** Together they share the drive, and all of them get slow. Clips of up to 256 MB do not wait for them.
- **Requests that wait become one clip**, but only if no recorded moment is lost and game, folder and length are the same.
- **Clips are copied in pieces of 4 MB.** One is read while the one before is written. Larger pieces are hardly faster, and a game on the same drive waits longer.
- **The recording waits only until the clip is frozen.** The list of its samples is made afterwards.
- **After ten seconds, memory that only the start of the graphics driver needed goes back to Windows.**
- **Direct3D runs without threads of its own.** The slowest frames get faster.

## Tested and refused

| Picture | Reason |
|---|---|
| BGRA straight to the encoder, without the conversion | Only in full colour, see above. In the usual formats the colours get slightly worse |
| A copy of the picture instead of the conversion | A game that calculates loses more, because the 3D queue copies |
| BGRA through the video engine, or keeping its input views | More cycles, or a gain that is too small |
| Own shader for size and colour | It moves half of the bytes and a game loses a little less, but its slowest frames get slower, and it uses the 3D queue |
| The conversion with Direct3D 12 | Same pixels for a quarter fewer cycles, but it takes twice the video memory and more power |
| The smooth scaling of the driver | Softer picture |
| Lower or higher priority on the graphics card | Same game, same captured frames |
| Asking for the picture in short steps, keeping the compositor awake | The same frames are lost when the card is full |
| Taking the picture at a fixed moment of the monitor refresh | The best moment changes from one recording to the next |
| Accepting RGBA too | Windows delivers BGRA anyway |
| `SINGLETHREADED` in Direct3D | oneVPL refuses such a device |

| Encoding | Reason |
|---|---|
| A thread that waits for the output, or a single thread in oneVPL | More cycles |
| Other speed settings (`TargetUsage`) in oneVPL | Same processor time, almost the same picture |
| The fastest setting (7) without oneVPL | Files are a fifth larger at the same quality, and a game loses the same as with 6 |
| One or two reference frames, without oneVPL | Larger files, and a game loses the same as with three |
| The middle picture of a group as a reference | Larger files at the same quality |
| Frames in groups of 4 or 8 | No gain, and late frames with 8 |
| A key frame every 3 to 6 s | Hardly smaller, and clips start less exactly |
| Other quantisers per frame type | Worse picture at the same size |
| ICQ instead of a constant quantiser | Same picture at the same size |
| Palette mode | Larger files in games |
| `StrictGOP`, perceptual tuning | The same bytes |
| QVBR, LA_ICQ, ROI, dirty rectangles, `SkipFrame`, and in AV1 HyperEncode and the AI options (`mfxExtAIEncCtrl`) | The driver refuses or ignores them. Worth another try with a new driver |
| Mixing the sound only when a clip is saved | One track is about 1 % of the work, an estimate |

| Buffer and clips | Reason |
|---|---|
| Normal disk priority all the time | Not needed, and the game would wait |
| Reserving the whole file at the start | Not faster, and the space is gone from the start |
| Turning the buffer file into the clip | The end of the video comes before its start. The MP4 reader of Windows shows no picture, hangs, or plays the wrong length |
| A file that only grows and gives its start back | The clip would look as large as the whole session, and sending it would send the empty part too |
| The low priority cache of Windows for the buffer | Empty after a few minutes of use |
| Offering written memory to Windows (`OfferVirtualMemory`) | Windows takes all of it at once |
| Reading several pieces at the same time | Two are hardly faster, four are slower |
| Counting blocks in memory once instead of again and again | Counting takes less than 0.1 % of one core |
| `target-cpu=native` | Changes only the 1 % that is Latch and stops it from running on other computers |

| Sound | Reason |
|---|---|
| Recording every microphone without the effects of Windows | The largest gain that is left, but voices would have more noise |
| An own AAC encoder, or a faster transform | All sound together is a tenth of the work. No idea saves 5 % |

## Tested, not built

- **A stretched game recorded at its own size** loses a fifth of what it loses today, because nothing is converted. The clip then says how wide its pixels are. Most players follow that, but some programs do not, and the file does not have the size of the screen.
- **Reading and writing in turns** saves a clip a little faster on a SATA SSD and much slower on an NVMe SSD. Latch would have to know the drive.
- **A lower quantiser only for dark frames** works. A lower one for all frames helps them just as much and costs only space.

## Encoders of Windows (Media Foundation)

- **AV1 without B-frames.** With three, the tested card does not reach 60 fps.
- **The range of the quantiser depends on the driver.** AV1 has 0 to 255, but the encoder that Intel registers in Windows takes 1 to 63. Latch asks for the range and converts. The driver tells it for one property only, and it is true for both. With the wrong scale, files of AV1 at the quality "Máxima" (maximum) were almost empty.
- **The quantiser goes into two properties.** `AVEncVideoEncodeQP` has a common value in front of the ones for each frame type, `AVEncVideoEncodeFrameTypeQP` has not. The driver of Intel reads only the common value. The second property alone leaves the key frames of AV1 five times too large. If a driver takes neither, the quality scale is left, which is something else than the quantiser.

## NVIDIA (NVENC)

Nothing here is measured. The choices follow the documentation of NVIDIA.

- Constant quantiser, preset P4, tuned for high quality.
- Three B-frames, with the middle one as a reference if the card can do it.
- No second pass, look-ahead, adaptive quantisation or weighted prediction. They use the CUDA cores, which belong to the game.
- Three spare surfaces besides the B-frames, the fewest that NVIDIA allows.
- When the encoder is busy, Latch collects what is ready and tries again for up to 5 s.
- GeForce cards limit the number of recordings at the same time. The error message says so.
- The quantiser of the B-frames is a guess: 6/5 of the normal one in AV1, 2 more in the others.

## Known limits

- **Full colour does not play everywhere.** Browsers and Discord need a graphics card that decodes it: recent ones from Intel, and NVIDIA from GTX 16 on, but none from AMD. Elsewhere there may be sound without a picture.
- **On NVIDIA full colour has eight bits only**, and it is untested.
- **A graphics card at 100 % can lose frames.** Desktop Duplication then holds pictures back for two or three refreshes, in some recordings almost never and in others often. The cause is not known. On the screen of the player nothing is missing, only in the clip. A frame limit in the game avoids it.
- **The size of a clip depends on the scene**, see above.
- **Skipping equal frames makes a file with a variable frame rate.** Some editors have trouble with it, so it can be turned off.
- **The desktop track leaves out a program and its direct children.** A process further down was still heard in a test, although Windows promises the whole tree.
- **Laptops with two graphics cards** show the screen only to the card that the monitor is connected to. If Windows starts Latch on the other one, the window explains which setting helps.
- **Windows cannot play AV1 and HEVC everywhere.** Its own player may need an extension from the Microsoft Store. VLC plays both, and most browsers bring a decoder for AV1.
- **HDR is recorded as SDR.** Windows converts the picture, and nobody has checked how well.
- **The PC test repeats the loss of a game within 0.2 points.** Its game waits for the memory of the graphics card most of the time. One that calculates more loses less.

## Not tested yet

- The driver of Intel without oneVPL on other cards, and its encoders for AV1 and H.264.
- A game with about as many pictures per second as the recording, while the mouse moves a cursor that can be seen. In a model some pictures get lost.
- Speed, loss in a game and quality with NVIDIA and AMD. `latch-bench` shows the first two in about half a minute.
- Preset P3 and the quantisers of NVENC.
- AMF, the direct path of AMD. These cards use the one of Windows.
- Copying blocks without copying data. This needs a drive with ReFS, such as a Dev Drive, and is the only way to save a clip without waiting for the drive.
- AV1 in 1080p on the Radeon RX 7000. It encodes 1082 lines, and the player has to cut the rest.
