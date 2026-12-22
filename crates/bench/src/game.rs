//! A stand-in for a game: it draws as fast as the GPU allows, with a shader
//! that reads textures and calculates.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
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

const SIZE: (u32, u32) = (1920, 1080);
const TEXTURE: u32 = 2048;
/// A draw should take about this long. Shorter ones cost processor time,
/// longer ones make the count imprecise.
const DRAW: Duration = Duration::from_micros(1500);

const SHADER: &str = "
cbuffer Work : register(b0) { uint rounds; };
Texture2D<float4> image : register(t0);
SamplerState linear_wrap : register(s0);

float4 vertex(uint id : SV_VertexID) : SV_Position {
    return float4(id == 2 ? 3 : -1, id == 1 ? 3 : -1, 0, 1);
}

float4 pixel(float4 at : SV_Position) : SV_Target {
    float2 uv = at.xy / 512;
    float4 sum = 0;
    [loop] for (uint i = 0; i < rounds; i++) {
        float4 texel = image.SampleLevel(linear_wrap, uv, 0);
        uv = uv * 1.07 + texel.xy * 0.05 + 0.13;
        sum += texel * sqrt(abs(sin(sum.wzyx + texel)) + 0.1);
    }
    return frac(sum);
}";

pub struct Game {
    drawn: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Game {
    /// Starts to draw on the GPU that owns `device`. Returns once it is busy.
    pub fn start(device: &ID3D11Device) -> Result<Self> {
        // SAFETY: only documented calls on objects owned by the scene.
        let mut scene = unsafe { Scene::new(device)? };
        unsafe { scene.calibrate()? };
        let drawn = Arc::new(AtomicU32::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = std::thread::spawn({
            let (drawn, stop) = (drawn.clone(), stop.clone());
            move || {
                while !stop.load(Relaxed) {
                    // SAFETY: as above, and only this thread uses the scene.
                    if unsafe { scene.draw() }.is_err() {
                        break;
                    }
                    drawn.fetch_add(1, Relaxed);
                }
            }
        });
        Ok(Self { drawn, stop, thread: Some(thread) })
    }

    /// Frames per second while `work` runs.
    pub fn speed(&self, work: impl FnOnce()) -> f64 {
        let (start, before) = (Instant::now(), self.drawn.load(Relaxed));
        work();
        (self.drawn.load(Relaxed) - before) as f64 / start.elapsed().as_secs_f64()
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

struct Scene {
    context: ID3D11DeviceContext,
    device: ID3D11Device,
    work: ID3D11Buffer,
    /// Finished draws, used in turn. Two are on their way at any time, like in
    /// a game that is limited by the GPU.
    fences: [ID3D11Query; 2],
    next: usize,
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
        let mut noise = 1u32;
        let pixels: Vec<u32> = (0..TEXTURE * TEXTURE)
            .map(|_| {
                noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                noise
            })
            .collect();
        let content = D3D11_SUBRESOURCE_DATA {
            pSysMem: pixels.as_ptr().cast(),
            SysMemPitch: TEXTURE * 4,
            SysMemSlicePitch: 0,
        };
        let image: ID3D11Texture2D = made(|out| {
            let desc = desc(TEXTURE, TEXTURE, D3D11_BIND_SHADER_RESOURCE);
            device.CreateTexture2D(&desc, Some(&content), Some(out))
        })?;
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
        let fence = || {
            made(|out| {
                let desc = D3D11_QUERY_DESC { Query: D3D11_QUERY_EVENT, MiscFlags: 0 };
                device.CreateQuery(&desc, Some(out))
            })
        };
        let fences = [fence()?, fence()?];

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
        let mut scene = Self { context, device, work, fences, next: 0 };
        for fence in 0..scene.fences.len() {
            scene.context.End(&scene.fences[fence]);
        }
        scene.set_rounds(4);
        Ok(scene)
    }

    unsafe fn set_rounds(&mut self, rounds: u32) {
        let data = [rounds, 0, 0, 0];
        self.context.UpdateSubresource(&self.work, 0, None, data.as_ptr().cast(), 0, 0);
    }

    /// Finds out how much work this GPU does in [`DRAW`].
    unsafe fn calibrate(&mut self) -> Result<()> {
        let mut rounds = 4u32;
        loop {
            self.set_rounds(rounds);
            for _ in 0..4 {
                self.draw()?;
            }
            let start = Instant::now();
            for _ in 0..16 {
                self.draw()?;
            }
            let took = start.elapsed() / 16;
            if took >= DRAW || rounds >= 4096 {
                return Ok(());
            }
            let scale = DRAW.as_secs_f32() / took.as_secs_f32().max(1e-5);
            rounds = (rounds as f32 * (scale * 1.05).clamp(1.2, 8.0)).ceil() as u32;
        }
    }

    /// Draws once, after the draw before the last one has finished.
    unsafe fn draw(&mut self) -> Result<()> {
        self.context.Draw(3, 0);
        self.context.End(&self.fences[self.next]);
        self.context.Flush();
        self.next = (self.next + 1) % self.fences.len();
        let mut wait = Instant::now();
        while !self.finished()? {
            // Sleeping is too coarse here. Yielding leaves the core to the
            // encoder when it needs it.
            std::thread::yield_now();
            if wait.elapsed() > Duration::from_secs(2) {
                self.device.GetDeviceRemovedReason()?;
                wait = Instant::now();
            }
        }
        Ok(())
    }

    unsafe fn finished(&self) -> Result<bool> {
        let mut done = 0i32;
        let size = size_of_val(&done) as u32;
        let query = &self.fences[self.next];
        self.context.GetData(query, Some((&raw mut done).cast()), size, 0)?;
        Ok(done != 0)
    }
}
