//! Capture streams: one process tree, everything but one, or a microphone.

use std::{mem::ManuallyDrop, slice};

use windows::{
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Foundation::{CloseHandle, HANDLE},
        Media::Audio::*,
        System::{
            Com::{
                BLOB, CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoTaskMemFree, STGM_READ, StructuredStorage::PROPVARIANT,
            },
            Threading::{CreateEventW, SetEvent, WaitForSingleObject},
            Variant::VT_BLOB,
        },
    },
    core::{HRESULT, HSTRING, IUnknown, Interface, PWSTR, Ref, Result, implement},
};

use crate::{SAMPLE_RATE, timeline::Frame};

/// 32 bit float stereo.
const FORMAT: WAVEFORMATEX = WAVEFORMATEX {
    wFormatTag: 3,
    nChannels: 2,
    nSamplesPerSec: SAMPLE_RATE,
    nAvgBytesPerSec: SAMPLE_RATE * 8,
    nBlockAlign: 8,
    wBitsPerSample: 32,
    cbSize: 0,
};

/// Requested buffer, in units of 100 ns. It is long in case a read comes late,
/// but Windows keeps much less for the sound of an application.
const BUFFER: i64 = 5_000_000;

pub struct Stream {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    channels: usize,
    frames: Vec<Frame>,
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Done(isize);

impl IActivateAudioInterfaceCompletionHandler_Impl for Done_Impl {
    fn ActivateCompleted(&self, _: Ref<IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        // SAFETY: the opener keeps the event alive until it is signalled.
        unsafe { SetEvent(HANDLE(self.0 as _)) }
    }
}

impl Stream {
    /// Records the process tree of `pid`, or everything except it.
    pub fn process(pid: u32, exclude: bool) -> Result<Self> {
        let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: pid,
                    ProcessLoopbackMode: if exclude {
                        PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE
                    } else {
                        PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE
                    },
                },
            },
        };
        // Dropping a blob would free `params`, which lives on the stack.
        let mut variant = ManuallyDrop::new(PROPVARIANT::default());
        // SAFETY: `params` and the event outlive the operation.
        unsafe {
            let inner = &mut variant.Anonymous.Anonymous;
            inner.vt = VT_BLOB;
            inner.Anonymous.blob =
                BLOB { cbSize: size_of_val(&params) as u32, pBlobData: (&raw mut params).cast() };
            let event = CreateEventW(None, true, false, None)?;
            let handler: IActivateAudioInterfaceCompletionHandler = Done(event.0 as isize).into();
            let operation = ActivateAudioInterfaceAsync(
                VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
                &IAudioClient::IID,
                Some(&*variant),
                &handler,
            );
            if operation.is_ok() {
                // Closing the event before the callback ran would be a bug, so
                // this waits without a limit. Windows always calls back.
                WaitForSingleObject(event, u32::MAX);
            }
            let _ = CloseHandle(event);
            let (mut status, mut client) = (HRESULT(0), None::<IUnknown>);
            operation?.GetActivateResult(&mut status, &mut client)?;
            status.ok()?;
            let client: IAudioClient = client.unwrap().cast()?;
            Self::start(client, AUDCLNT_STREAMFLAGS_LOOPBACK, &FORMAT, 2)
        }
    }

    /// Records a microphone. An empty or unknown id means the default one for
    /// calls. In raw mode the sound comes without the effects of Windows.
    pub fn microphone(id: &str, raw: bool) -> Result<Self> {
        // SAFETY: `mix` is freed after its last use.
        unsafe {
            let client: IAudioClient2 = endpoint(id)?.Activate(CLSCTX_ALL, None)?;
            if raw {
                client.SetClientProperties(&AudioClientProperties {
                    cbSize: size_of::<AudioClientProperties>() as u32,
                    Options: AUDCLNT_STREAMOPTIONS_RAW,
                    ..Default::default()
                })?;
            }
            let client: IAudioClient = client.into();
            let mix = client.GetMixFormat()?;
            let (rate, channels) = ((*mix).nSamplesPerSec, (*mix).nChannels as usize);
            // The native format keeps Windows from inserting a resampler. A mix
            // format with 32 bits is always float.
            let result = if rate == SAMPLE_RATE && (*mix).wBitsPerSample == 32 {
                Self::start(client, 0, mix, channels)
            } else {
                let convert =
                    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
                Self::start(client, convert, &FORMAT, 2)
            };
            CoTaskMemFree(Some(mix.cast()));
            result
        }
    }

    unsafe fn start(
        client: IAudioClient,
        flags: u32,
        format: *const WAVEFORMATEX,
        channels: usize,
    ) -> Result<Self> {
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, BUFFER, 0, format, None)?;
        let capture = client.GetService()?;
        client.Start()?;
        Ok(Self { client, capture, channels, frames: Vec::new() })
    }

    /// Whether there is something to read.
    pub fn ready(&self) -> Result<bool> {
        // SAFETY: a plain query.
        Ok(unsafe { self.capture.GetNextPacketSize()? } > 0)
    }

    /// Passes on everything Windows has buffered: the counter value of the
    /// first frame and the frames. An error means that the device is gone.
    pub fn read(&mut self, mut sink: impl FnMut(i64, &[Frame])) -> Result<()> {
        // SAFETY: the buffer is only used between `GetBuffer` and `ReleaseBuffer`.
        unsafe {
            while self.capture.GetNextPacketSize()? > 0 {
                let (mut data, mut count, mut flags, mut at) = (std::ptr::null_mut(), 0, 0, 0u64);
                self.capture.GetBuffer(&mut data, &mut count, &mut flags, None, Some(&mut at))?;
                self.frames.clear();
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
                if silent {
                    self.frames.resize(count as usize, [0.0; 2]);
                } else {
                    let samples = count as usize * self.channels;
                    let samples = slice::from_raw_parts(data.cast::<f32>(), samples);
                    let right = (self.channels > 1) as usize;
                    let frames = samples.chunks_exact(self.channels);
                    self.frames.extend(frames.map(|f| [f[0], f[right]]));
                }
                self.capture.ReleaseBuffer(count)?;
                if flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0 {
                    at = crate::counter() as u64;
                }
                sink(at as i64, &self.frames);
            }
        }
        Ok(())
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: stopping twice is harmless.
        let _ = unsafe { self.client.Stop() };
    }
}

fn endpoint(id: &str) -> Result<IMMDevice> {
    // SAFETY: COM is initialised by the caller.
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        if !id.is_empty()
            && let Ok(device) = devices.GetDevice(&HSTRING::from(id))
        {
            return Ok(device);
        }
        devices.GetDefaultAudioEndpoint(eCapture, eCommunications)
    }
}

/// Takes ownership of a string that COM allocated.
unsafe fn owned(text: PWSTR) -> String {
    let copy = text.to_string().unwrap_or_default();
    CoTaskMemFree(Some(text.0.cast()));
    copy
}

/// The id of the device that [`Stream::microphone`] would open.
pub fn microphone_id(id: &str) -> Result<String> {
    // SAFETY: the returned string is freed by `owned`.
    unsafe { Ok(owned(endpoint(id)?.GetId()?)) }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
}

/// All microphones that are plugged in.
pub fn microphones() -> std::result::Result<Vec<Device>, crate::Error> {
    // SAFETY: COM objects are released before the function returns.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let list = devices.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        let mut found = Vec::new();
        for i in 0..list.GetCount()? {
            let device = list.Item(i)?;
            let name = device
                .OpenPropertyStore(STGM_READ)
                .and_then(|store| store.GetValue(&PKEY_Device_FriendlyName))
                .map(|value| value.to_string())
                .unwrap_or_default();
            found.push(Device { id: owned(device.GetId()?), name });
        }
        Ok(found)
    }
}
