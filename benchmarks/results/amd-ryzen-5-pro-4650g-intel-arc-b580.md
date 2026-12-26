# Ryzen 5 PRO 4650G, Arc B580

| | |
|---|---|
| Processor | AMD Ryzen 5 PRO 4650G |
| Memory | 16 GB |
| Graphics card | Intel Arc B580, driver 32.0.101.9175 |
| System | Windows 11, build 26200 |
| Monitor | 2560×1440 at 60 Hz, 1920×1080 in the later tests |
| Drive of the clips and the buffer | WD Green 240 GB, SATA SSD |
| Second drive | Kingston NV3 1 TB, NVMe SSD |
| Latch | 0.1.0 to 0.1.6 and the version after it, December 2026 |

These numbers are true for this computer only. "Mc/s" means million processor cycles per second, for all threads of the program together. VMAF compares a clip with the original, 100 is the best. Speeds and cycles change from one run to the next, so compare only numbers of the same table.

- [Tests that can be repeated](#tests-that-can-be-repeated)
- [One-off tests](#one-off-tests), made with changed copies of the code that are not kept here

## Tests that can be repeated

### Latch and OBS

Both held the same replay at the same time. Still desktop, 2560×1440, 60 fps.

| | Latch | OBS |
|---|---|---|
| Processor, share of one core | 5.6 % | 13.9 to 15.9 % |
| Memory without the buffer | 13 MB | 187 MB |
| Threads | 26 | 89 |

### Encoders

`latch-bench` at 1920×1080 and 60 fps. Every cell has the loss of the artificial game, median of at least five runs, and the size in Mbps, median of at least two.

| | 8 bits, High | 8 bits, Maximum | 10 bits, High | Full colour in 8 bits, Maximum | Full colour in 10 bits, Maximum |
|---|---|---|---|---|---|
| AV1 | 1.1 %, 7 | 1.1 %, 14 | 1.8 %, 7 |  |  |
| HEVC | 1.1 %, 8 | 1.1 %, 19 | 1.9 %, 8 | 1.7 %, 19 | 2.5 %, 18 |
| H.264 | 1.1 %, 10 | 1.1 %, 19 |  |  |  |
| AV1 through Windows | 1.1 %, 17 | 1.1 %, 26 | 1.8 %, 18 |  |  |
| HEVC through Windows | 1.2 %, 14 | 1.2 %, 28 | 1.9 %, 14 |  |  |
| H.264 through Windows | 1.3 %, 13 | 1.3 %, 23 |  |  |  |

- No frame was late next to the game. Without it the speed changes a lot from run to run, from 130 to 680 fps.
- The processor time per frame is 1.1 to 2.3 ms. It is lower when the clock of the processor is higher, for example while other programs keep it busy.
- The loss stays within 0.2 points of these values, even while other programs use the whole processor.
- A game makes files that are about two and a half times as large as those of the test.
- Full colour in 8 bits at High takes 1.7 %, with 8 Mbps.
- Through Windows the files are larger, because the driver uses fewer or no B-frames there. The quantiser is the same: at 130, 104, 80 and 56 the key frames of AV1 have 81, 128, 175 and 232 KB directly, and 84, 126, 173 and 230 KB through Windows.
- AV1 with three B-frames through Windows drops to 34 fps. Another speed preset did not help.
- The quality scale of Windows is not the quantiser: it gave 9 KB per AV1 frame instead of 60 to 73 KB.

### Loss in a game

An artificial game that uses the whole graphics card, Latch at 1440p60.

| | Without Latch | With Latch |
|---|---|---|
| Average | 190.9 fps | 189.0 fps |
| Slowest 1 % of the frames | 6.12 ms | 6.32 ms |
| Slowest 0.1 % of the frames | 6.39 ms | 6.79 ms |

A harder scene, at the highest quality, with 64 MB of memory for the buffer (177 Mbps):

| | |
|---|---|
| Game | 462 fps without Latch, 448 fps with it |
| Processor | 12 % of one core |
| Clip of 30 s, 663 MB | saved in 0.9 s, on the NVMe SSD |
| Recorded frames | 95 % of 60 per second |

The encoder and the drive kept up. Windows did not deliver the missing frames.

With the card at 100 % Windows holds pictures back for two or three refreshes. In some recordings that almost never happens, in others with two of five pictures. OBS was open during these tests and may have had an influence.

### Saving a clip

A replay of 20 minutes is about 2.2 GB. Buffer and clips on the same SATA SSD.

| | 0.1.3 and older | 0.1.4 |
|---|---|---|
| 2,200 MB, one request | 16.5 to 17.6 s in real use | 15.8 s |
| 700 MB, only the copy | 6.0 to 6.7 s | 3.9 to 4.4 s |
| 700 MB, four requests in 3 s: first clip ready | 15.1 s | 6.0 s |
| 700 MB, four requests in 3 s: all ready | 19.0 s | 10.4 s |
| 700 MB, four requests in 3 s: files | 4 | 2 |

- Eight requests in less than two minutes took 67 to 144 s each in version 0.1.3.
- After a few gigabytes in a row this SSD gets much slower. A second clip of 2,200 MB right after the first took 23 s.
- At this speed a clip of 256 MB takes about one and a half seconds.

### Copying in another order

`save`, 403 MB, four rounds on the NVMe SSD:

| | Time | Speed | Against Latch |
|---|---|---|---|
| Latch | 0.31 s | 1,319 MB/s | |
| Same order, without the code of Latch | 0.31 s | | +1 % |
| Turns of 8 MB | 0.38 s | | +23 % |
| Turns of 64 MB | 0.37 s | | +21 % |
| No reading, replay in memory | 0.18 s | | −42 % |

Writing the buffer: 921 and 1,127 MB/s in two runs. On the SATA SSD, with an earlier version of this test:

| | |
|---|---|
| Turns of 8 MB | 800 MB in 3.60 and 3.73 s, Latch 3.96 and 4.03 s: 8 % less |
| Turns of 16 MB | 3.61 and 3.64 s: 9 % less |
| Turns of 64 MB | 3.90 s: 2 % less. In another run with 1,600 MB 7.70 and 7.97 s, Latch 8.70 and 9.05 s: 12 % less |
| No reading, the whole replay in memory | 2,200 MB in 6.5 and 7.6 s, Latch 13.7 and 15.2 s: half the time |

Turns are a little faster on the SATA SSD and much slower on the NVMe SSD.

### The buffer itself

`ring`, twenty minutes of 60 fps video and four sound tracks, 297,256 packets. Median and longest time.

| | 15.7 Mbps | 40 Mbps |
|---|---|---|
| Adding one second of recording | 0.54 and 0.82 ms | 1.25 and 1.61 ms |
| Freezing a clip of the whole replay, which the recording waits for | 0.20 and 0.27 ms | 0.22 and 0.28 ms |
| Listing its samples afterwards | 2.71 and 2.97 ms | 2.72 and 2.92 ms |
| Freezing a clip in 0.1.4 | 5.96 and 6.75 ms | 6.39 and 7.65 ms |

## One-off tests

### Where the processor time goes

A trace of 8 s while Latch records.

| Part | Share |
|---|---|
| Intel driver and oneVPL runtime | more than half |
| Windows kernel and graphics system | about 30 % |
| Sound threads, those of Windows included | about 10 % |
| Code of Latch | about 1 % |

A recording takes 7 to 9 % of one core, less than 1 % of the whole processor.

| Thread | Share | | Module | Share |
|---|---|---|---|---|
| Two threads of oneVPL | 37 and 21 % | | `igddxvacommon64` | 23 % |
| Video thread of Latch | 32 % | | `ntoskrnl` | 16 % |
| Sound | 9 % | | `libmfx64-gen` | 15 % |
| | | | `igd11dxva64` | 14 % |
| | | | `ntdll` | 8 % |
| | | | `dxgkrnl` | 5 % |
| | | | `igdkmdnd64` | 4 % |
| | | | `dxgmms2` | 3 % |
| | | | `d3d11` | 2 % |

Parts of the graphics card at 1440p60: 3D, copy and compute 0 %, video processing 8 to 15 %, video decode, which includes the encoder, 31 to 39 %.

### What a recording takes from a game

1100×1080 stretched to 1920×1080 at 60 fps, next to the artificial game of `latch-bench`. The clock of the card times every draw. Six pairs each, all within 0.15 points. Without a recording the loss is 0.0 %.

It is the memory of the card that both share. The more a game waits for it, the more it loses. AV1 in 8 bits at High:

| Size of the picture that the game reads | 1 and 4 MB, fits into the cache | 16 MB | 64 MB | 256 MB |
|---|---|---|---|---|
| Loss | 0.0 % | 0.9 to 1.3 % | 0.4 to 0.8 % | 0.7 to 0.9 % |

- The conversion takes 0.3 points of the loss and the encoder 0.7. With full colour these are 0.5 and 1.1.
- Speed preset, reference frames, number of B-frames and intra block copy change nothing.
- The slowest 1 % of the draws take 1.57 to 1.60 ms instead of 1.52 ms.
- The card takes less than 1 W more, with full colour 1.9 W.
- Full colour takes no more processor time than AV1.

### Capture

| Test | Result |
|---|---|
| Desktop Duplication or Windows.Graphics.Capture, with a game | 87 or 115 Mc/s |
| The same, still screen | Windows.Graphics.Capture makes the compositor of Windows work 60 % more |
| The same, graphics card at 100 % | Windows.Graphics.Capture delivered 50 to 56 fps, Desktop Duplication 41 to 59 |
| Moving the moment of the capture when pictures are held back, card at 100 % | Lost frames out of 60 fell from 21 to 8, from 7.8 to 3.9 and from 5 to 0.7 in three recordings |
| Keeping the picture of Windows until the next one | Half of the frames with a full card |
| First picture of a new Desktop Duplication, still screen | Black in 30 of 30 tries on each of two monitors. The real one came 25 and 29 ms later, 36 ms at most |
| Opening the conversion of the video engine again | 10 ms and 36 Mc, and the driver never closes 6 events |
| Sleeping until the screen changes, skipping equal frames | 31 % fewer cycles on the desktop, no change in games |
| Game with half as many pictures as the recording, each with the time at which it was found. Real timers, game and mouse made up | While the mouse moves a hidden cursor, up to 10 % of the steps in the clip are uneven. With the mouse at rest up to 3 % |
| The same, each with the time at which it came | 0.2 %, with and without the mouse |
| Game with 59.94 fps recorded at 60 in the same test, every move of a hidden cursor ends the wait | 0.5 % of the pictures lost. None if Latch looks again four times per frame |
| A normal sleep of 20 ms | Can take 31 ms |
| Asking for the picture in steps of 1 or 4 ms, or at graphics priority 7 | Same loss |
| Lower graphics priority, -2 and -7 | Same fps in the game, same captured frames |
| Keeping the compositor awake with `DwmFlush`, `DCompositionWaitForCompositorClock` or `DCompositionBoostCompositorClock` | Same loss |
| Accepting RGBA too, with a game that draws RGBA | Windows delivered BGRA both times |
| Worst recordings with the card at 100 % | Up to 40 % of the frames lost at the worst moments, 1 to 13 % with the automatic adjustment |
| Card at 60 % | At most 1 frame lost in 360 |

### Encoding with oneVPL

| Test | Result |
|---|---|
| oneVPL instead of Direct3D 12 Video | Same picture, one fifth of the processor time |
| AV1 with blocks copied inside the frame and the game streaming scenario, 720p60 | VMAF 96.5 at 19.3 Mbps, 84.2 at 6.8 Mbps |
| Blocks copied inside the frame | Free in games, a third fewer bits for text that scrolls |
| Palette mode | Up to 2 % larger in games |
| `mfxExtAIEncCtrl`, saliency encoder or adaptive target usage | Refused, `Query` returns -3 |
| Three B-frames | Same processor time as one or seven. Better picture than none at the same size, as good as seven |
| Frames in flight | Two are as smooth as four and take 67 MB less. One stalls for up to 25 ms |
| `TargetUsage` 1 or 7 instead of 4 | Same processor time within 3 %. 1, 2 and 3 need the same size for the same picture within 2 %, 7 needs more |
| ICQ instead of a constant quantiser | Same picture at the same size |
| A thread that waits for the output | 2 % more cycles |
| Frames sent in groups of 4 or 8 | No gain with 4. With 8 more cycles and late frames |
| A key frame every 3 to 6 s instead of 2 s | At most 1.5 % smaller, VMAF 0.06 to 0.14 lower |
| `StrictGOP` | Same bytes |
| One worker thread in oneVPL | 1.0 % more cycles, 167 instead of 292 thread switches per second |
| Keeping the input views of the converter | 1.7 % fewer cycles |
| BGRA through the video engine | 1.6 % more cycles |

**BGRA straight to the encoder**, without the conversion to NV12. Only possible when the picture is not resized. Tested in 8 bits without the mouse cursor.

| | NV12, as in Latch | BGRA |
|---|---|---|
| Card at 100 %, seven pairs of runs | 195 to 310 Mc/s, mean 225 | 140 to 201 Mc/s, mean 161 |
| Handing over a frame, median and slowest 1 % | 0.37 and 0.43 ms | 0.10 and 0.14 ms |
| Game | 187.4 and 188.8 fps | 187.7 and 188.2 fps |
| Card not busy, three rounds | 305 Mc/s | 238 Mc/s |
| Power of the whole card, not busy | 37.7 W | 47.6 W |
| VMAF at quantiser 60, 80 and 110 | 97.78, 97.39, 92.38 | 97.78, 97.39, 92.39 |

BGRA used fewer cycles in each of the seven pairs, 28.6 % on average. The files are 0.1 to 0.5 % smaller, but one of the two colour channels is about 0.7 dB worse, which VMAF does not see. The card alone takes 35.1 W without a recording.

### HEVC without oneVPL

All tests at 1920×1080 and 60 fps in full colour with 8 bits, unless a table says otherwise. "Mc" means million processor cycles per frame, for all threads of the program. The times are those that the engines of the card work for a frame. A game is an artificial one, drawn next to the recording and without it in turns. One kind waits for the memory of the card most of the time, the other calculates.

**0.1.6 against the version after it.** "Converted" is the way for a picture that has to be scaled or shows the mouse cursor. "Direct" is the way of a game at the size of the screen. Power is what the whole card takes on top of its 40 W, or of the game.

| 1920×1080 | 0.1.6 | Converted | Direct |
|---|---|---|---|
| Processor | 5.45 Mc | 4.04 Mc | 2.68 Mc |
| Encoder and conversion | 6.12 + 2.53 ms | 6.26 + 2.59 ms | 6.32 + 0.09 ms |
| Memory of the card, and shared | 103 + 39 MB | 82 + 39 MB | 82 + 32 MB |
| Read and written per frame | 37.3 and 20.7 MB | 40.5 and 21.0 MB | 24.5 and 5.1 MB |
| Power, nothing else runs | 14.7 W | 14.2 W | 13.3 W |
| Frame handed over after | 0.8 ms | 1.1 ms | 7.5 ms |
| Game that waits for memory loses | 1.87 % | 1.67 % | 0.93 % |
| Its slowest 1 % | 2.02 % | 1.55 % | 1.01 % |
| Power on top of it (122 W) | 0.1 W | 0.1 W | 0.4 W |
| Game that calculates loses | 0.09 % | 0.08 % | 0.05 % |
| Its slowest 1 % | −0.11 % | −0.15 % | −0.06 % |
| Power on top of it (184 W) | 1.0 W | 0.9 W | 0.8 W |

| 1100×1080 stretched to 1920×1080 | 0.1.6 | After it |
|---|---|---|
| Processor | 5.85 Mc | 4.18 Mc |
| Encoder and conversion | 6.31 + 2.60 ms | 6.27 + 2.60 ms |
| Memory of the card, and shared | 103 + 39 MB | 82 + 39 MB |
| Read and written per frame | 29.5 and 20.5 MB | 32.9 and 20.7 MB |
| Power, nothing else runs | 15.1 W | 13.0 W |
| Game that waits for memory loses | 1.83 % | 1.65 % |
| Its slowest 1 % | 2.98 % | 2.67 % |
| Game that calculates loses | 0.00 % | −0.01 % |
| Its slowest 1 % | −0.04 % | 0.02 % |

| 1920×1080 | Economy, 0.1.6 | Converted | Direct | 4:2:0 at Maximum, 0.1.6 | After it |
|---|---|---|---|---|---|
| Processor | 6.22 Mc | 4.41 Mc | 2.87 Mc | 5.60 Mc | 3.99 Mc |
| Encoder and conversion | 6.26 + 2.58 ms | 4.67 + 2.58 ms | 4.74 + 0.09 ms | 5.54 + 2.60 ms | 5.54 + 2.60 ms |
| Memory of the card, and shared | 103 + 39 MB | 82 + 39 MB | 82 + 32 MB | 58 + 33 MB | 42 + 29 MB |
| Power, nothing else runs | 15.1 W | 11.4 W | 11.2 W | 14.3 W | 13.3 W |
| Game that waits for memory loses | 1.87 % | 1.60 % | 0.84 % | 1.05 % | 1.15 % |
| Its slowest 1 % | 1.92 % | 1.72 % | 0.37 % | 0.79 % | 0.83 % |

- Six to eight pairs of runs with a game and three or four without one. Less than 0.1 % is noise.
- The bitrate of this drawn scene is low, 6.8 Mbps. With the grain of the PC test it is 18.1 Mbps in 0.1.6 and 19.8 after it. The three ways then take 6.42, 4.51 and 3.32 Mc and 16.2, 15.2 and 14.1 W.

PC test at Maximum in full colour, HEVC with "Auto":

| | 0.1.6 | After it |
|---|---|---|
| Highest speed | 588 fps | 567 fps |
| Processor time per frame | 1.35 ms | 0.63 ms |
| Bitrate | 18.9 Mbps | 19.3 Mbps |
| Game loses | 1.8 % | 0.7 % |

Mean of two and of seven runs. The encoder needs up to a second to reach its full clock. Runs that ended before that showed about 200 fps for both.

**What gives how much**, next to the game that waits for memory (1.82 ms per draw alone):

| Way | Game loses | Its slowest 1 % | Written per frame |
|---|---|---|---|
| oneVPL, as in 0.1.6 | 2.02 % | 2.48 % | 25.1 MB |
| Driver, picture copied once | 1.62 % | 2.56 % | 11.6 MB |
| Driver, encoder reads the picture itself, three references | 1.04 % | 0.86 % | 6.8 MB |
| The same with two references | 0.94 % | 0.48 % | 6.9 MB |
| The same with one reference | 0.94 % | 0.36 % | 6.9 MB |
| Three references, speed setting 4 instead of 6 | 0.96 % | 1.37 % | 6.9 MB |

- Next to the game that calculates, a copy costs 0.67 %, oneVPL 0.07 % and reading the picture itself 0.02 %.
- With the same conversion and the same order of frames the driver takes 5.76 instead of 6.96 Mc, and the game loses the same.
- Finding the end of a frame by the zeros behind it, instead of asking the driver, saves 0.6 Mc.
- Encoding a picture while the next one is converted takes 14.2 W when nothing else runs, one after the other 18.3 W, and oneVPL 15.5 W. A tick later the picture is not in the cache of the card any more, so 9 MB more are read per frame. A game does not notice that: 1.69 instead of 1.75 % next to the first kind, and nothing next to the second.
- Looking for start codes at 32 places together takes 0.35 cycles per byte, one place after the other 2.0. That is 0.07 Mc per frame at 20 Mbps and 0.15 Mc at 45 Mbps.
- The faster speed setting (6) saves 0.7 Mc, 1.3 ms of the encoder and about 2 W when the card has nothing else to do.
- 7,600 converted pictures in a row, and 6,300 that the encoder reads itself: memory, handles and video memory do not grow. After opening the encoder 40 or 200 times the memory is the same, as with oneVPL.

**Size at the same quality**, against oneVPL with three B-frames. Four drawn scenes of a game, difference in size at the same PSNR and SSIM:

| | PSNR | SSIM |
|---|---|---|
| Quantisers 5, 4, 5, 4, 5, 4, 5, 1 above that of the key frame, three references | −5.3 % | −6.6 % |
| 7, 6, 7, 6, 7, 6, 7, 1 | −6.8 % | −10.2 % |
| The first pattern with two references | −2.6 % | −3.6 % |
| The first pattern, speed setting 6 | +6.1 % | +1.8 % |
| The first pattern, speed setting 7 | +23.5 % | +14.3 % |

Latch uses the first pattern and starts it 3 below the quantiser of oneVPL. Against 0.1.6 at Maximum the files of the four scenes are 6, 7, 21 and 12 % larger, with a mean PSNR that is 0.05, 0.22, 0.61 and 0.75 dB higher. The worst 5 % of the frames are 0.27 dB worse in the first scene, which runs fast, and 0.15 to 0.51 dB better in the others. The second pattern saves more on average, but single frames get visibly worse than their neighbours.

**Formats.** Mean squared error of the worst block of 64×64 pixels in 24 frames, 1920×1080, quantiser 21:

| | Full colour, 8 bits | Full colour, 10 bits | 8 bits | 10 bits |
|---|---|---|---|---|
| oneVPL | 0.7 | 1.0 | 1.2 | 1.6 |
| Driver | 0.8 | 0.9 | 1.2 | 1.4 |

**Highest speed**, small pictures from a loop, frames per second with oneVPL and with the driver:

| | Full colour, quantiser 21 | Full colour, 32 | 4:2:0, 21 | 4:2:0, 32 |
|---|---|---|---|---|
| 1920×1080 | 588 and 589 | 588 and 591 | 672 and 671 | 668 and 890 |
| 2560×1440 | 329 and 329 | 329 and 336 | 375 and 374 | 371 and 500 |
| 3440×1440 | 244 and 244 | 244 and 251 | 279 and 277 | 274 and 374 |
| 3840×2160 | 149 and 149 | 148 and 151 | 170 and 169 | 167 and 226 |

**Heights that are not a multiple of 8.** In full colour the driver spoils the upper rows, through oneVPL as well as without it. Versions up to 0.1.6 had this flaw. Mean squared error of the worst block with oneVPL, 8 and 10 bits:

| | 1680×1050 | 1600×900 | 1440×900 | 1280×722 |
|---|---|---|---|---|
| Surface as high as the picture | 1161, 1106 | 413, 343 | 747, 744 | 666, 652 |
| Surface rounded up to a multiple of 8 | 0.8 to 1.8 | 0.8 to 1.8 | 0.8 to 1.8 | 0.8 to 1.8 |

**The real screen against its raw picture**, full colour at quantiser 21:

| | Y | U | V |
|---|---|---|---|
| Converted | 53.0 dB | 58.7 dB | 58.7 dB |
| Read by the encoder itself | 53.1 dB | 58.7 dB | 58.7 dB |

**The film that checks a driver.** The worst block of all formats and quantisers from 21 to 32, and what mistakes with the colours would do to it. Latch refuses more than 60 or 2.5.

| | Mean squared error | Change of the mean |
|---|---|---|
| Encoded right | 0.7 to 12.9 | 0.3 to 1.8 |
| BT.2020 instead of BT.709 | 3.3 | 2.8 |
| Full range instead of limited | 19.9 | 4.5 |
| BT.601 instead of BT.709 | 15.8 | 6.0 |
| Both of them | 60.4 | 11.1 |

**A narrow game, 1100×1080 stretched to 1920×1080**, next to the game that waits for memory:

| Way | Processor | Written per frame | Game loses | Its slowest 1 % |
|---|---|---|---|---|
| oneVPL, as in 0.1.6 | 6.86 Mc | 27.8 MB | 1.64 % | 2.00 % |
| Driver, conversion as today | 4.89 Mc | 27.7 MB | 1.64 % | 1.95 % |
| Driver, video engine to BGRA | 4.80 Mc | 26.7 MB | 1.61 % | 1.68 % |
| Driver, scaled by a shader | 4.38 Mc | 10.7 MB | 1.38 % | 2.54 % |
| Driver, recorded at 1100×1080 | 3.29 Mc | 4.4 MB | 0.34 % | 0.05 % |

**The conversion through Direct3D 12**, 1100×1080 to 1920×1080. The same pixels, with a list of commands that is recorded once:

| | Direct3D 11 | Direct3D 12 |
|---|---|---|
| Recording, processor | 4.94 Mc | 3.69 Mc |
| Memory of the card | 127 MB | 239 MB |
| Power of the card | 16.3 W | 17.3 W |
| Read and written per frame | 24.3 and 20.1 MB | 25.4 and 20.7 MB |

The time to synchronise both is not part of this.

### The mouse cursor

oneVPL, full colour, four pairs of runs. Until 0.1.6 the video engine added the cursor as a second picture. For that the driver does the whole step with the shader cores.

| Game | Cursor | Game loses | Its slowest 1 % | Slowest 1 % of the frames handed over |
|---|---|---|---|---|
| Calculates | Second picture | 0.75 % | 11.99 % | 22.5 ms |
| | Drawing | 0.25 % | 0.79 % | 1.0 ms |
| Waits for memory | Second picture | 1.42 % | 11.29 % | 20.8 ms |
| | Drawing | 1.96 % | 3.37 % | 1.1 ms |

Next to the second kind the mean loss gets a little higher, because the video engine writes more bytes than the shader cores did.

### Quality

One-off test against the raw picture of the screen: pages of the UFO Test in a browser, and one in the size of a narrow game. 60 fps, 8 bits. Every cell has the size in Mbps, the mean colour error and that of the worst 1 % of the pixels (dE2000).

| | AV1, High | AV1, Maximum | Full colour, High | Full colour, Maximum |
|---|---|---|---|---|
| Moving objects | 1.70, 1.98, 20.17 | 2.05, 1.80, 19.99 | 2.63, 0.92, 4.74 | 3.38, 0.70, 3.56 |
| Coloured text | 2.73, 6.28, 43.28 | 3.09, 6.15, 43.20 | 3.83, 0.23, 2.58 | 4.56, 0.18, 1.90 |
| Moving photo | 2.37, 1.70, 5.86 | 2.98, 1.46, 5.21 | 2.85, 1.25, 3.70 | 3.97, 0.97, 2.79 |
| The photo at an eighth of the light | 1.27, 1.62, 5.49 | 1.65, 1.43, 4.75 | 1.49, 1.30, 3.96 | 2.27, 1.07, 3.16 |
| 1100×1080 stretched to 1920×1080 | 3.73, 1.69, 14.34 | 4.90, 1.54, 14.01 | 4.01, 1.05, 6.50 | 6.26, 0.85, 5.78 |
| The same, not stretched | 1.70, 1.95, 21.36 | 2.13, 1.76, 21.24 | 2.18, 0.95, 4.42 | 2.98, 0.71, 3.17 |

- These pages are almost still. Half to nearly all of their bytes are in the first picture, in games it is 2 to 3 %. So these sizes say nothing about a game.
- One colour for four pixels gives coloured text a mean error of 6.82 even without compression.

The same for two seconds of a street in GTA V, drawn by CodeWalker at 1100×1080, with the text of a role-play server on top. The camera walks and turns. Stretched to 1920×1080. World and text have the mean colour error and that of the worst 1 % of the pixels.

| | AV1, High | AV1, Maximum | Full colour, High | Full colour, Maximum |
|---|---|---|---|---|
| Day, size | 16 Mbps | 24 Mbps | 20 Mbps | 36 Mbps |
| Day, world | 1.31, 8.4 | 1.20, 7.8 | 1.08, 5.5 | 0.89, 4.2 |
| Day, text | 2.80, 18.3 | 2.66, 18.0 | 1.69, 8.5 | 1.51, 7.8 |
| Night, size | 21 Mbps | 31 Mbps | 24 Mbps | 45 Mbps |
| Night, world | 1.82, 9.0 | 1.65, 8.2 | 1.54, 6.6 | 1.27, 5.3 |
| Night, text | 2.59, 17.4 | 2.42, 17.0 | 1.72, 8.4 | 1.49, 7.5 |

- Full colour at High is closer to the colours of the screen than AV1 at Maximum, and the file is smaller.
- Maximum also keeps the fine pattern of a floor in motion. In brightness the world is 1.3 to 2.5 dB better than at High.
- Ten bits at High lower the mean error by about 0.1 at the same size.
- The films of games in other one-off tests came from another recorder. They only compare two settings with each other.

| Other ideas | Result |
|---|---|
| Smooth scaling of the driver | Softer, 16 % smaller files, no clear gain at the same size |
| Own shader for scaling and colour | 0.08 to 0.10 ms of the 3D queue per frame, 9 % smaller files. Coloured text 36 instead of 33 dB in brightness, but 26.9 instead of 27.6 dB in RGB |
| Equal quantisers for all B-frames, instead of 32 and 40 more from the driver | 0.5 dB less in brightness and 1 dB less in colour at the same size |
| Perceptual tuning (`TUNE`) | Same bytes |
| Lower quantiser only for dark frames | Works. Estimated gain 0.4 VMAF and 0.9 dB in dark scenes |

Desktop Duplication delivers colours exactly. Two things change what the eye sees: Windows can correct the colours of a monitor on its own, and the saturation of the graphics driver is not part of a recording.

### Sound

| Test | Result |
|---|---|
| Sound of a moment, how much later than the moment | 147 to 181 ms, the picture about 83 ms. Clips of 0.1.4 end 62 to 101 ms too early in sound |
| Reading every 20 ms | 24 Mc/s, 49 wake-ups per second |
| Reading when Windows says so | 32 to 38 Mc/s, 301 wake-ups per second |
| Reading every 25 ms | The longest pause that never lost sound |
| Reading every 100 ms | A quarter to a half of the sound is lost: Windows keeps about 30 ms of the sound of a program |

**Effects of Windows for microphones.** Work of `audiodg.exe` while a microphone is recorded, without anything else that plays or records:

| | |
|---|---|
| Nothing is recorded | 0.7 Mc/s |
| Headset that is off, normal mode | 284 to 324 Mc/s |
| The same in raw mode | 86 to 88 Mc/s |
| The same while another program records it in normal mode | 306 to 324 Mc/s in raw mode, 292 Mc/s in normal mode: nothing to gain |
| Changing the mode once | 70 to 139 Mc, and 15 to 65 Mc in the program |

- A recording of picture and sound took about 400 Mc/s in `latch.exe` in 0.1.6.
- The headset delivers exact zeros while it is off, in both modes. The webcam never does.
- A microphone takes 23 to 47 ms to open. Both modes give the same time to the same sound within 0.1 ms, so a change leaves no gap.
- An open microphone does not lower other sounds. A stream for calls lowers them to an eighth.

### Buffer

| Test | Result |
|---|---|
| Low disk priority while another program reads 3.5 GB/s | About one write of 1 MB per second got through, at normal priority all 25. Latch grew to 305 MB of memory |
| The same, changing to normal priority after 8 MB | 40 MB of memory |
| Reserving the file in steps | A third of the processor time per block in the first round, same speed |
| Counting the blocks in memory again and again | 0.08 ms per second of recording at 15.7 Mbps, 0.32 ms at 40 Mbps |
| Giving back the memory of the start after 10 s | 13 MB instead of 179 MB |
| Direct3D without threads of its own | Slowest frame 3.6 ms instead of 6 to 7 ms |

What the SSD has to take: at 15.7 Mbps and with four sound tracks, the buffer for a replay of 20 minutes is 2,349 blocks of 1 MB. With 256 MB of memory for the buffer, 2,093 of every 2,349 blocks are written.

### Copying a clip

| Test | Result |
|---|---|
| Pieces of 4 MB, one is read while the other is written | 160 to 165 MB/s instead of 137 MB/s |
| Pieces of 32 MB | At most 5 % faster than 4 MB. Another program on the same drive waits up to 92 ms instead of 28 ms, and the copy takes 64 MB of memory instead of 8 MB |
| Buffer on the NVMe SSD, clip on the SATA SSD | 2,200 MB in 5.8 s |
| Reading alone, 1, 2 or 4 pieces of 4 MB at a time | 487 to 495, 530 and 468 to 476 MB/s |
| Buffer left in the low priority cache of Windows | 2,200 MB in 11.9 and 14.0 s right after writing. A third of the cache is gone after a minute, all after four |
| Written memory offered to Windows (`OfferVirtualMemory`) | 500 of 500 pieces were gone |
| Buffer file turned into the clip, no copy | The MP4 reader of Windows delivered no picture or hung. With an edit list it played 40 s of a video of 20 s. According to its source code, Chromium drops the sound after the jump |

### Freezing a clip in two steps

First only the groups of pictures are referenced while the recording waits, then the index is built. A second thread added sound all the time. Median and longest time in 15 clips of 20 minutes, two runs.

| | 0.1.4 | Two steps |
|---|---|---|
| The recording waits, 15.7 Mbps | 7.6 and 10.2 ms; 10.7 and 20.7 ms | 0.23 and 0.28 ms; 0.33 and 2.5 ms |
| The recording waits, 40 Mbps | 7.0 and 8.6 ms; 8.3 and 9.3 ms | 0.17 and 0.37 ms; 0.25 and 0.5 ms |

Both ways gave the same clip in 2,078 random cases.

### Twenty minutes

A recording with a signal in sound and picture, 64 MB of memory for the buffer.

| | |
|---|---|
| Processor | 5.2 to 5.6 % of one core from start to end |
| Memory | no growth |
| Clip of 1,264 MB | saved in 1.8 s, on the NVMe SSD |
| Length of the video | 1,201.15 s |
| Sound after the picture | 34.0 ms at the start, 33.7 ms at the end |

### Playing a clip

| | |
|---|---|
| Windows Media Foundation | Opens H.264 only. AV1 fails with `0xC00D5212`, because this Windows has no AV1 decoder |
| Chromium, 40 s, 1080p60, first picture | 72 ms |
| Chromium, 40 s, jump to a random picture | median 68 ms, slowest 303 ms |
| Chromium, 20 minutes, 1.3 GB, 1440p, first picture | 246 ms |
| Chromium, 20 minutes, jump to a random picture | median 38 ms, slowest 141 ms |
| LosslessCut 3.69.0, full colour in 8 bits | Opens, with the colours of the screen (mean error 0.18) |
