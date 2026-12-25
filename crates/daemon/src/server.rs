//! The named pipe that the settings window talks to.

use std::{
    fs::File,
    os::windows::io::FromRawHandle,
    sync::{OnceLock, mpsc},
};

use latch_core::{
    config::Codec,
    ipc::{self, PROTOCOL, Request, Response},
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, LocalFree},
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                SDDL_REVISION_1,
            },
            GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
            TOKEN_USER, TokenUser,
        },
        Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX},
        System::{
            Pipes::{
                ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
            },
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
    },
    core::{HSTRING, PWSTR, Result},
};

/// A request and where to send the answer.
pub type Call = (Request, mpsc::SyncSender<Response>);

pub struct Server {
    first: HANDLE,
    security: Security,
}

// SAFETY: pipe handles can be used from any thread.
unsafe impl Send for Server {}

/// Allows access for the current user only. The default would let everybody on
/// the machine read, and a clip path is nobody else's business.
struct Security(PSECURITY_DESCRIPTOR);

impl Security {
    fn new() -> Result<Self> {
        // SAFETY: buffers are sized as the calls demand, strings are freed.
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
            let mut buffer = [0u64; 32];
            let mut used = 0;
            let size = size_of_val(&buffer) as u32;
            let to = buffer.as_mut_ptr().cast();
            let result = GetTokenInformation(token, TokenUser, Some(to), size, &mut used);
            let _ = CloseHandle(token);
            result?;
            let user = &*buffer.as_ptr().cast::<TOKEN_USER>();
            let mut sid = PWSTR::null();
            ConvertSidToStringSidW(user.User.Sid, &mut sid)?;
            let sddl = format!("D:P(A;;FA;;;{})", sid.to_string().unwrap_or_default());
            LocalFree(Some(HLOCAL(sid.0.cast())));
            let mut descriptor = PSECURITY_DESCRIPTOR::default();
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                &HSTRING::from(sddl),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )?;
            Ok(Self(descriptor))
        }
    }
}

impl Drop for Security {
    fn drop(&mut self) {
        // SAFETY: allocated by the conversion above.
        unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
    }
}

impl Server {
    /// Fails if another daemon of this user is running.
    pub fn new() -> Result<Self> {
        let security = Security::new()?;
        let first = create(&security, true)?;
        Ok(Self { first, security })
    }

    /// Accepts clients forever. `call` hands a request to the main thread.
    pub fn run(self, call: impl Fn(Call) + Clone + Send + 'static) {
        let mut pipe = self.first;
        loop {
            // SAFETY: the handle belongs to this loop until a client owns it.
            unsafe {
                let connected = match ConnectNamedPipe(pipe, None) {
                    Ok(()) => true,
                    Err(e) => e.code() == ERROR_PIPE_CONNECTED.to_hresult(),
                };
                let file = File::from_raw_handle(pipe.0);
                if connected {
                    let call = call.clone();
                    let _ = std::thread::Builder::new()
                        .name("client".into())
                        .stack_size(256 << 10)
                        .spawn(move || serve(file, call));
                }
            }
            pipe = match create(&self.security, false) {
                Ok(pipe) => pipe,
                Err(e) => {
                    crate::log!("the settings window cannot connect any more: {e}");
                    return;
                }
            };
        }
    }
}

fn create(security: &Security, first: bool) -> Result<HANDLE> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: security.0.0,
        bInheritHandle: false.into(),
    };
    let mut mode = PIPE_ACCESS_DUPLEX;
    if first {
        mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    // SAFETY: all arguments outlive the call.
    let pipe = unsafe {
        CreateNamedPipeW(
            &HSTRING::from(ipc::pipe_name()),
            mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            16 << 10,
            16 << 10,
            0,
            Some(&attributes),
        )
    };
    if pipe.is_invalid() { Err(windows::core::Error::from_thread()) } else { Ok(pipe) }
}

/// Answers one client until it disconnects.
fn serve(mut pipe: File, call: impl Fn(Call)) {
    while let Ok(request) = ipc::receive::<Request>(&mut pipe) {
        let response = match request {
            Request::Hello { protocol: PROTOCOL } => Response::Hello { protocol: PROTOCOL },
            Request::Hello { .. } => Response::Error("outra versão do Latch está aberta".into()),
            request => {
                let (send, receive) = mpsc::sync_channel(1);
                call((request, send));
                // The sender is dropped if the main thread is shutting down.
                let Ok(mut response) = receive.recv() else { return };
                if let Response::State(state) = &mut response {
                    list_devices(state);
                }
                response
            }
        };
        if ipc::send(&mut pipe, &response).is_err() {
            return;
        }
    }
}

/// Asks the running daemon for something. Returns `None` if there is none.
pub fn ask(request: &Request) -> Option<Response> {
    let mut pipe =
        std::fs::OpenOptions::new().read(true).write(true).open(ipc::pipe_name()).ok()?;
    ipc::send(&mut pipe, request).ok()?;
    ipc::receive(&mut pipe).ok()
}

/// Fills in what can be chosen. This takes a few hundred milliseconds, so it
/// must not happen on the main thread.
fn list_devices(state: &mut ipc::State) {
    static ABILITIES: OnceLock<(Vec<Codec>, bool)> = OnceLock::new();
    let monitors = latch_capture::monitors().unwrap_or_default();
    state.monitors = monitors
        .into_iter()
        .map(|m| ipc::Monitor {
            id: m.id,
            name: m.name,
            width: m.width,
            height: m.height,
            primary: m.primary,
        })
        .collect();
    state.microphones = latch_audio::microphones()
        .unwrap_or_default()
        .into_iter()
        .map(|d| ipc::Device { id: d.id, name: d.name })
        .collect();
    state.audio_apps = latch_audio::playing_apps().unwrap_or_default();
    let abilities = ABILITIES.get_or_init(|| {
        let Ok(target) = latch_capture::Target::open("") else { return Default::default() };
        let supports = |codec: Codec, full_colour| {
            let vendor = target.monitor.vendor;
            latch_encode::supports(vendor, &target.device, codec.into(), full_colour)
        };
        let codecs = [Codec::Av1, Codec::Hevc, Codec::H264];
        let codecs = codecs.into_iter().filter(|codec| supports(*codec, false)).collect();
        (codecs, supports(Codec::Hevc, true))
    });
    (state.codecs, state.full_colour) = abilities.clone();
}
