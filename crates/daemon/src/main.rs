//! The part of Latch that is always running.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod autostart;
mod clip;
mod foreground;
mod installer;
mod log;
mod recorder;
mod saves;
mod server;
mod sound;
mod store;
mod tray;
mod trust;

use std::{path::PathBuf, process::ExitCode, sync::mpsc, time::Duration};

use latch_core::ipc::Request;
use windows::Win32::System::Threading::{
    GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
    PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, SetProcessInformation,
};

/// Options for scripts and shortcuts. Without one the daemon starts, or the
/// settings open if it is running already.
#[derive(Default)]
struct Options {
    /// `--config <file>`
    config: Option<PathBuf>,
    /// `--save [seconds]` or `--quit`, sent to the running daemon.
    request: Option<Request>,
    /// `--close`: the installer is about to replace the files.
    close: bool,
    /// `--uninstall`: the same, and Latch does not start with Windows any more.
    uninstall: bool,
}

fn options() -> Options {
    let mut options = Options::default();
    let mut args = std::env::args_os().skip(1).peekable();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--config") => options.config = args.next().map(PathBuf::from),
            Some("--quit") => options.request = Some(Request::Quit),
            Some("--close") => options.close = true,
            Some("--uninstall") => options.uninstall = true,
            Some("--save") => {
                let seconds = args.peek().and_then(|a| a.to_str()?.parse().ok());
                options.request = Some(Request::Save { seconds });
            }
            _ => {}
        }
    }
    options
}

/// Windows slows down processes without a visible window and makes their timers
/// less precise. Both would delay frames, so this turns them off.
fn stay_awake() {
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED
            | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        StateMask: 0,
    };
    // SAFETY: the structure matches the information class.
    let _ = unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            (&raw const state).cast(),
            size_of_val(&state) as u32,
        )
    };
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1).map(|arg| arg.to_string_lossy().into_owned());
    if args.next().is_some_and(|first| first == trust::OPTION) {
        return trust::try_encoder(args);
    }
    let options = options();
    if options.close || options.uninstall {
        installer::close_everything();
        if options.uninstall {
            let _ = autostart::set(false);
        }
        return ExitCode::SUCCESS;
    }
    if let Some(request) = options.request {
        return match server::ask(&request) {
            Some(_) => ExitCode::SUCCESS,
            None => ExitCode::FAILURE,
        };
    }
    let mut tries = 0..50;
    let server = loop {
        match server::Server::new() {
            Ok(server) => break server,
            // Latch runs already, so this start only opens the settings.
            Err(_) if server::ask(&Request::OpenSettings).is_some() => return ExitCode::SUCCESS,
            // A daemon that does not answer is ending. This one takes its place.
            Err(_) if tries.next().is_some() => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => return ExitCode::FAILURE,
        }
    };
    let own = options.config.is_none();
    let config = options.config.unwrap_or_else(|| {
        let folder = std::env::var_os("APPDATA").map_or_else(std::env::temp_dir, PathBuf::from);
        folder.join("Latch").join("config.toml")
    });
    if let Some(folder) = config.parent() {
        let _ = std::fs::create_dir_all(folder);
        log::open(&folder.join("latch.log"));
    }
    log!("Latch {} started", env!("CARGO_PKG_VERSION"));
    std::panic::set_hook(Box::new(|info| log!("{info}")));
    stay_awake();

    let window = match app::create_window() {
        Ok(window) => window,
        Err(e) => {
            log!("no window: {e}");
            return ExitCode::FAILURE;
        }
    };
    let waker = app::Waker::new(window);
    let (send, calls) = mpsc::channel();
    let _ =
        std::thread::Builder::new().name("pipe".into()).stack_size(256 << 10).spawn(move || {
            server.run(move |call| {
                let _ = send.send(call);
                waker.wake();
            });
        });
    let mut app = app::App::new(window, config, calls);
    // A start with another configuration must not change the PC.
    if own {
        app.restore_autostart();
    }
    app.run();
    log!("Latch stopped");
    ExitCode::SUCCESS
}
