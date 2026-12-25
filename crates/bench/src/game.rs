//! A synthetic game. It draws as fast as the GPU allows and waits for the memory
//! of the GPU most of the time, because that is what a recording shares with a
//! game. The clock of the GPU times every draw, so a busy processor hardly
//! changes the result.

use std::{
    mem::replace,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::{
                D3D_DRIVER_TYPE_UNKNOWN, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
                Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile},
                ID3DBlob,
            },
            Direct3D11::*,
            Dxgi::{
                Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC},
                IDXGIDevice,
            },
        },
    },
    core::{Error, Interface, PCSTR, Result, s},
};

use crate::cycles::hurry;

const SIZE: (u32, u32) = (640, 360);
/// Larger than the cache of any GPU. If it fits just so, a recording costs much
/// more or much less, depending on the place that the texture gets.
const TEXTURE: u32 = 8192;
/// The texture repeats a tile of this size, which is quicker to make.
const TILE: u32 = 2048;
/// A draw should take about this long. Shorter ones cost processor time, and
/// too few of the longer ones fit into a measurement.
const DRAW: Duration = Duration::from_micros(1500);
/// How long an amount of work is tried. The clock of an idle GPU needs a part of
/// it to rise.
const TRY: Duration = Duration::from_millis(40);
/// Draws that have to be timed until then, or the try goes on. Right after the
/// start other work of the driver makes many of them far too slow.
const SAMPLES: usize = 20;
/// Draws that are on their way at the same time. The GPU has work for so long
/// that it does not matter if the processor comes a little late.
const QUEUE: usize = 8;
/// Time between two looks at a draw that has not ended.
const NAP: Duration = Duration::from_micros(500);

const SHADER: &str = "
cbuffer Work : register(b0) { uint rounds; float start; };
Texture2D<float4> image : register(t0);
SamplerState linear_wrap : register(s0);

float4 vertex(uint id : SV_VertexID) : SV_Position {
    return float4(id == 2 ? 3 : -1, id == 1 ? 3 : -1, 0, 1);
}

float4 pixel(float4 at : SV_Position) : SV_Target {
    float2 uv = at.xy / 512 + start;
    float4 sum = 0;
    [loop] for (uint i = 0; i < rounds; i++) {
        float4 texel = image.SampleLevel(linear_wrap, uv, 0);
        uv = frac(uv * 1.07 + texel.xy * 3.7 + texel.zw * 0.013 + 0.13);
        sum += texel * sqrt(abs(sin(sum.wzyx + texel)) + 0.1);
    }
    return frac(sum);
}";

pub struct Game {
    /// What the GPU needed for the draws so far, and their number.
    drawn: Arc<Mutex<(Duration, u32)>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Game {
    /// Starts to draw on the GPU that owns `device`. Returns once it is busy.
    pub fn start(device: &ID3D11Device) -> Result<Self> {
        // SAFETY: only documented calls on objects owned by the scene.
        let mut scene = unsafe { Scene::new(device)? };
        unsafe { scene.calibrate()? };
        let drawn = Arc::new(Mutex::new((Duration::ZERO, 0)));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::spawn({
            let (drawn, stop) = (drawn.clone(), stop.clone());
            move || {
                hurry();
                while !stop.load(Relaxed) {
                    // SAFETY: as above, and only this thread uses the scene.
                    let Ok(took) = (unsafe { scene.draw() }) else { break };
                    if let Some(took) = took {
                        let mut drawn = drawn.lock().unwrap();
                        *drawn = (drawn.0 + took, drawn.1 + 1);
                    }
                }
            }
        });
        Ok(Self { drawn, stop, thread: Some(thread) })
    }

    /// How long the GPU takes for a frame while `work` runs. Nothing if no
    /// frame could be timed.
    pub fn pace(&self, work: impl FnOnce()) -> Option<Duration> {
        let before = *self.drawn.lock().unwrap();
        work();
        let after = *self.drawn.lock().unwrap();
        (after.0 - before.0).checked_div(after.1 - before.1)
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Tells when a draw has ended.
struct Stamp {
    end: ID3D11Query,
    /// How fast the clock of the GPU runs, and whether that has changed.
    clock: ID3D11Query,
    /// Whether the draw came before the GPU was through with the one before.
    /// Otherwise the GPU has waited for the processor.
    in_time: bool,
}

struct Scene {
    context: ID3D11DeviceContext,
    device: ID3D11Device,
    work: ID3D11Buffer,
    /// How often a pixel reads the texture.
    rounds: u32,
    /// Where the first pixel of the next draw starts to read. It moves, so that
    /// no cache can hold what the draws need.
    start: f32,
    /// One for every draw on its way, in turn.
    stamps: Vec<Stamp>,
    next: usize,
    /// When a draw ended last, on the clock of the GPU. Nothing if that clock
    /// has changed.
    ended: Option<u64>,
}

unsafe fn compile(entry: PCSTR, target: PCSTR) -> Result<ID3DBlob> {
    let mut code = None;
    D3DCompile(
        SHADER.as_ptr().cast(),
        SHADER.len(),
        None,
        None,
        None,
        entry,
        target,
        D3DCOMPILE_OPTIMIZATION_LEVEL3,
        0,
        &mut code,
        None,
    )?;
    code.ok_or_else(Error::empty)
}

unsafe fn bytes(blob: &ID3DBlob) -> &[u8] {
    std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize())
}

/// Turns an out parameter into a value.
fn made<T>(f: impl FnOnce(&mut Option<T>) -> Result<()>) -> Result<T> {
    let mut value = None;
    f(&mut value)?;
    value.ok_or_else(Error::empty)
}

impl Scene {
    unsafe fn new(other: &ID3D11Device) -> Result<Self> {
        // A game has a device of its own.
        let adapter = other.cast::<IDXGIDevice>()?.GetAdapter()?;
        let (mut device, mut context) = (None, None);
        D3D11CreateDevice(
            &adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_FLAG(0),
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let device: ID3D11Device = device.ok_or_else(Error::empty)?;
        let context: ID3D11DeviceContext = context.ok_or_else(Error::empty)?;

        let desc = |width, height, bind: D3D11_BIND_FLAG| D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: bind.0 as u32,
            ..Default::default()
        };
        let image: ID3D11Texture2D = made(|out| {
            let desc = desc(TEXTURE, TEXTURE, D3D11_BIND_SHADER_RESOURCE);
            device.CreateTexture2D(&desc, None, Some(out))
        })?;
        let mut noise = 1u32;
        let pixels: Vec<u32> = (0..TILE * TILE)
            .map(|_| {
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                noise
            })
            .collect();
        let tile: ID3D11Texture2D = made(|out| {
            let desc = desc(TILE, TILE, D3D11_BIND_SHADER_RESOURCE);
            let pixels = D3D11_SUBRESOURCE_DATA {
                pSysMem: pixels.as_ptr().cast(),
                SysMemPitch: TILE * 4,
                SysMemSlicePitch: 0,
            };
            device.CreateTexture2D(&desc, Some(&pixels), Some(out))
        })?;
        let row = TEXTURE / TILE;
        for (x, y) in (0..row * row).map(|n| (n % row * TILE, n / row * TILE)) {
            context.CopySubresourceRegion(&image, 0, x, y, 0, &tile, 0, None);
        }
        let screen: ID3D11Texture2D = made(|out| {
            device.CreateTexture2D(&desc(SIZE.0, SIZE.1, D3D11_BIND_RENDER_TARGET), None, Some(out))
        })?;
        let view = made(|out| device.CreateShaderResourceView(&image, None, Some(out)))?;
        let target = made(|out| device.CreateRenderTargetView(&screen, None, Some(out)))?;
        let sampler = made(|out| {
            let wrap = D3D11_TEXTURE_ADDRESS_WRAP;
            let desc = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: wrap,
                AddressV: wrap,
                AddressW: wrap,
                ..Default::default()
            };
            device.CreateSamplerState(&desc, Some(out))
        })?;
        let vertex = compile(s!("vertex"), s!("vs_5_0"))?;
        let pixel = compile(s!("pixel"), s!("ps_5_0"))?;
        let vertex = made(|out| device.CreateVertexShader(bytes(&vertex), None, Some(out)))?;
        let pixel = made(|out| device.CreatePixelShader(bytes(&pixel), None, Some(out)))?;
        let work = made(|out| {
            let desc = D3D11_BUFFER_DESC {
                ByteWidth: 16,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                ..Default::default()
            };
            device.CreateBuffer(&desc, None, Some(out))
        })?;
        let query = |kind| {
            let desc = D3D11_QUERY_DESC { Query: kind, MiscFlags: 0 };
            made(|out| device.CreateQuery(&desc, Some(out)))
        };
        let stamp = || -> Result<_> {
            let clock = query(D3D11_QUERY_TIMESTAMP_DISJOINT)?;
            Ok(Stamp { end: query(D3D11_QUERY_TIMESTAMP)?, clock, in_time: false })
        };
        let stamps = (0..QUEUE).map(|_| stamp()).collect::<Result<Vec<_>>>()?;

        context.OMSetRenderTargets(Some(&[Some(target)]), None);
        context.RSSetViewports(Some(&[D3D11_VIEWPORT {
            Width: SIZE.0 as f32,
            Height: SIZE.1 as f32,
            MaxDepth: 1.0,
            ..Default::default()
        }]));
        context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        context.VSSetShader(&vertex, None);
        context.PSSetShader(&pixel, None);
        context.PSSetShaderResources(0, Some(&[Some(view)]));
        context.PSSetSamplers(0, Some(&[Some(sampler)]));
        context.PSSetConstantBuffers(0, Some(&[Some(work.clone())]));
        for Stamp { end, clock, .. } in &stamps {
            context.Begin(clock);
            context.End(end);
            context.End(clock);
        }
        let (rounds, start) = (1, 0.0);
        Ok(Self { context, device, work, rounds, start, stamps, next: 0, ended: None })
    }

    /// Finds out how much work this GPU does in [`DRAW`].
    unsafe fn calibrate(&mut self) -> Result<()> {
        for _ in 0..10 {
            // The draws on their way still have the work from before.
            for _ in 0..QUEUE {
                self.draw()?;
            }
            let (start, mut draws, mut times) = (Instant::now(), 0, Vec::new());
            while start.elapsed() < TRY || (times.len() < SAMPLES && start.elapsed() < TRY * 10) {
                times.extend(self.draw()?);
                draws += 1;
            }
            // The fastest one counts, because everything else that happens only
            // makes a draw slower. Without a time the draws are too short, or the
            // clock of this GPU cannot be trusted. That of Windows shows which.
            let took = times.into_iter().min().unwrap_or_else(|| start.elapsed() / draws);
            if (DRAW..DRAW * 2).contains(&took) || (self.rounds == 1 && took >= DRAW) {
                break;
            }
            let scale = DRAW.as_secs_f32() / took.as_secs_f32().max(1e-5);
            let rounds = self.rounds as f32 * (scale * 1.05).min(8.0);
            self.rounds = rounds.ceil().min(4096.0) as u32;
        }
        Ok(())
    }

    /// Draws once, then waits until the oldest draw on its way has ended. Returns
    /// how long the GPU took for that one, with everything that it did for other
    /// programs in between. Nothing if the GPU had to wait for the processor.
    unsafe fn draw(&mut self) -> Result<Option<Duration>> {
        // Steps of the golden ratio never come back to the same place.
        self.start = (self.start + 0.618_034).fract();
        let work = [self.rounds, self.start.to_bits(), 0, 0];
        self.context.UpdateSubresource(&self.work, 0, None, work.as_ptr().cast(), 0, 0);
        let Stamp { end, clock, .. } = &self.stamps[self.next];
        self.context.Begin(clock);
        self.context.Draw(3, 0);
        self.context.End(end);
        self.context.End(clock);
        self.context.Flush();
        let before = (self.next + QUEUE - 1) % QUEUE;
        self.stamps[self.next].in_time = self.ended(before)?.is_none();
        self.next = (self.next + 1) % QUEUE;
        let mut wait = Instant::now();
        let (end, clock) = loop {
            if let Some(stamp) = self.ended(self.next)? {
                break stamp;
            }
            std::thread::sleep(NAP);
            if wait.elapsed() > Duration::from_secs(2) {
                self.device.GetDeviceRemovedReason()?;
                wait = Instant::now();
            }
        };
        let end = (!clock.Disjoint.as_bool()).then_some(end);
        let start = replace(&mut self.ended, end).filter(|_| self.stamps[self.next].in_time);
        let took = |(start, end): (u64, u64)| {
            Duration::from_secs_f64(end.saturating_sub(start) as f64 / clock.Frequency as f64)
        };
        Ok(start.zip(end).map(took))
    }

    /// When one of the draws on their way ended, as soon as it has.
    unsafe fn ended(
        &self,
        index: usize,
    ) -> Result<Option<(u64, D3D11_QUERY_DATA_TIMESTAMP_DISJOINT)>> {
        let stamp = &self.stamps[index];
        let (mut end, mut clock) = (0u64, D3D11_QUERY_DATA_TIMESTAMP_DISJOINT::default());
        let size = size_of_val(&clock) as u32;
        self.context.GetData(&stamp.clock, Some((&raw mut clock).cast()), size, 0)?;
        self.context.GetData(
            &stamp.end,
            Some((&raw mut end).cast()),
            size_of_val(&end) as u32,
            0,
        )?;
        Ok((clock.Frequency != 0 && end != 0).then_some((end, clock)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The time that the GPU gives to another program has to show, even if that
    /// one draws on the same queue.
    #[test]
    #[ignore = "needs a GPU"]
    fn two_games_share_the_gpu() {
        let target = latch_capture::Target::open("").unwrap();
        let pace = |game: &Game| {
            let look = || std::thread::sleep(Duration::from_millis(300));
            game.pace(look).unwrap().as_secs_f64() * 1e3
        };
        let first = Game::start(&target.device).unwrap();
        let one = pace(&first);
        let second = Game::start(&target.device).unwrap();
        let both = pace(&first);
        drop(first);
        let other = pace(&second);
        println!("{one:.3} ms and {other:.3} ms alone, {both:.3} ms together");
        assert!((both / (one + other) - 1.0).abs() < 0.1);
    }
}
