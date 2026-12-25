<p align="center"><img src="assets/latch-128.png" width="96" alt=""></p>

# Latch

Instant replay for Windows that uses as little as possible. Latch stays in the notification area, records the last minutes of the screen and saves a clip when you press a hotkey. No window is open meanwhile: the settings are a program of their own, drawn by the graphics card, that leaves memory when you close it.

It is written in Rust and talks directly to Windows and to the video driver. There is no FFmpeg and no OBS inside.

The window and the messages are in Portuguese.

## What it does

- Records a monitor with Desktop Duplication. The video engine of the graphics card does size and colour, so the 3D part is left to the game.
- Encodes AV1, HEVC or H.264 with the encoder chip of the card. HEVC can keep the colour of every pixel, which coloured text and thin lines need.
- Tests your PC with one button and suggests the codec, the frame rate and the place of the buffer.
- Keeps the buffer **in memory**, **on the disk** or in a **mixed** mode, which uses free memory and gives it back when a game needs it.
- Records separate sound tracks: the microphone, a single program such as Discord, and everything else **without** that program.
- Saves a clip by copying the buffer, which already has the final format. A short clip takes about a second. Twenty minutes take as long as the drive needs for a few gigabytes.
- Stops while the screen is locked or off, and while the PC sleeps.

## What it costs

A still desktop at 2560×1440 and 60 fps, on a Ryzen 5 PRO 4650G with an Arc B580. OBS held the same replay at the same time:

| | Latch | OBS |
|---|---|---|
| Processor, share of one core | 5.6 % | 13.9 to 15.9 % |
| Memory without the buffer | 13 MB | 187 MB |
| Threads | 26 | 89 |

[Decisions](docs/decisions.md) says what was tried to get there and what was left out. [Benchmarks](benchmarks) has all numbers and a script that measures another computer.

## Requirements

- Windows 11, or Windows 10 version 2004 or newer
- A graphics card with a video encoder

| Card | Interface | State |
|---|---|---|
| Intel | oneVPL, from the driver. The driver itself for HEVC on an Arc B | Tested on an Arc B580 |
| NVIDIA | NVENC, from the driver (522.25 or newer) | Tested only with a simulated driver, **not yet on a real card** |
| AMD, Qualcomm and others | Media Foundation, from Windows | Tested on the Arc B580, with the encoder that Intel registers in Windows |

Media Foundation also takes over when oneVPL or NVENC fails. AV1 needs an Arc, a GeForce RTX 40 or a Radeon RX 7000, or something newer. Latch starts with AV1. With other cards choose HEVC or H.264 first, otherwise nothing is recorded. **Geral > Testar este PC** (General > Test this PC) measures them and suggests one.

If you have a card from NVIDIA or AMD, please run `latch-bench` in a terminal (see [Use](#use)) and open an issue with the result.

## Install

Download the `.msi` from [Releases](https://github.com/danieldimbarre/latch/releases) and open it. It installs for your user only and does not ask for an administrator. The installer is not signed yet, so SmartScreen may warn you.

## Use

Start Latch. Its icon appears in the notification area and the recording begins. `Alt+F10` saves a clip, unless you choose another hotkey. A click on the icon opens the settings, and so does starting Latch again.

The programs are in `%LOCALAPPDATA%\Programs\Latch`, which is not in the PATH. Open a terminal in that folder and write `.\latch --save`.

| Command | Effect |
|---|---|
| `latch --save` | Saves the whole replay |
| `latch --save 30` | Saves the last 30 seconds |
| `latch --quit` | Ends Latch |
| `latch --config <file>` | Uses another configuration file |

The configuration is in `%APPDATA%\Latch\config.toml`, with the log next to it. Clips go to the folder `Latch` in your videos, unless you choose another one.

The player of Windows may need the AV1 or HEVC extension from the Microsoft Store to show a clip.

## Build

You need stable Rust and the C++ tools of Visual Studio with the Windows SDK.

```powershell
cargo build --release
```

`latch.exe`, `latch-settings.exe` and `latch-bench.exe` are then in `target\release`. Keep them in one folder.

## Test

```powershell
cargo test --workspace
```

Tests that need the graphics card, the screen or sound do not run by default:

```powershell
cargo test --workspace -- --ignored --test-threads=1
```

## Source

| Crate | Job |
|---|---|
| `core` | Buffer, configuration, hotkeys, clock, and messages between the programs |
| `capture` | Screen capture and conversion on the graphics card |
| `encode` | Video encoders behind one interface |
| `intel` | HEVC on Arc B cards without oneVPL |
| `audio` | Sound tracks with WASAPI and the AAC encoder of Windows |
| `mux` | MP4 header around the blocks of the buffer |
| `daemon` | `latch.exe`: icon, hotkeys, recording and clips |
| `settings` | `latch-settings.exe` |
| `bench` | `latch-bench.exe`: tests the PC and suggests a configuration |

[Architecture](docs/architecture.md) follows a frame from the screen to the file. [Proofs](docs/proofs) shows with Lean what the algorithms guarantee.
