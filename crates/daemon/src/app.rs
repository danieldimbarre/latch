//! The main thread: a hidden window that receives hotkeys, tray clicks and
//! system events, and decides when to record. It sleeps until one arrives.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    path::{Path, PathBuf},
    process::Child,
    sync::mpsc,
};

use latch_core::{
    config::{Config, LoadError, RecordWhen},
    hotkey::Hotkey,
    ipc::{Request, Response, State, Status},
};
use windows::{
    Win32::{
        Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM},
        System::{
            Com::CoTaskMemFree,
            LibraryLoader::GetModuleHandleW,
            Power::{POWERBROADCAST_SETTING, RegisterPowerSettingNotification},
            RemoteDesktop::{NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification},
            Shutdown::{ShutdownBlockReasonCreate, ShutdownBlockReasonDestroy},
            SystemServices::GUID_CONSOLE_DISPLAY_STATE,
            Threading::GetCurrentThreadId,
        },
        UI::{
            Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
            Input::KeyboardAndMouse::{
                HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
            },
            Shell::{
                FOLDERID_Videos, KF_FLAG_DEFAULT, NIN_SELECT, SHGetKnownFolderPath, ShellExecuteW,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, PCWSTR, Result, w},
};

use crate::{
    autostart, foreground, log,
    recorder::Recorder,
    saves::{ClipRequest, Saved},
    server::Call,
    sound,
    tray::{self, Command, Tray},
};

/// The icon was chosen with the keyboard. Missing from the bindings.
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;

/// Another thread has put something into a channel.
const WAKE: u32 = WM_APP + 2;
/// How the settings window can be found.
pub const SETTINGS_TITLE: PCWSTR = w!("Configurações do Latch");
/// Seconds of the short replay.
const SHORT: u32 = 30;
/// Leaving a game for less than this does not stop the recording.
const LEAVE_MS: u32 = 120_000;
/// A game may take a while to cover the screen after it got the focus.
const LOOK_MS: u32 = 3_000;

const LEAVE: usize = 1;
const LOOK: usize = 2;

enum Event {
    Hotkey(usize),
    Tray(u32),
    /// Explorer has restarted and forgot the icon.
    TaskbarCreated,
    Locked(bool),
    Display(bool),
    Suspended(bool),
    Foreground,
    Timer(usize),
    Wake,
    Quit,
}

thread_local! {
    /// Filled by the callbacks of Windows, emptied by the main loop. The menu
    /// runs a message loop of its own, so handling messages right away would
    /// re-enter [`App`].
    static EVENTS: RefCell<VecDeque<Event>> = const { RefCell::new(VecDeque::new()) };
    /// Save requests that are not finished.
    static SAVING: Cell<u32> = const { Cell::new(0) };
    static TASKBAR_CREATED: u32 = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
}

fn emit(event: Event) {
    EVENTS.with_borrow_mut(|events| events.push_back(event));
    // Power broadcasts and changes of the active window arrive inside
    // `GetMessageW`, which only returns for a posted message.
    // SAFETY: posts to the calling thread.
    let _ = unsafe {
        PostThreadMessageW(GetCurrentThreadId(), WM_NULL, WPARAM::default(), LPARAM::default())
    };
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_HOTKEY => emit(Event::Hotkey(wparam.0)),
        tray::MESSAGE => match lparam.0 as u32 & 0xffff {
            WM_MOUSEMOVE => emit(Event::Tray(WM_MOUSEMOVE)),
            m @ (WM_CONTEXTMENU | NIN_SELECT | NIN_KEYSELECT) => emit(Event::Tray(m)),
            _ => {}
        },
        WAKE => emit(Event::Wake),
        WM_TIMER => emit(Event::Timer(wparam.0)),
        WM_WTSSESSION_CHANGE => match wparam.0 as u32 {
            WTS_SESSION_LOCK | WTS_CONSOLE_DISCONNECT => emit(Event::Locked(true)),
            WTS_SESSION_UNLOCK | WTS_CONSOLE_CONNECT => emit(Event::Locked(false)),
            _ => {}
        },
        WM_POWERBROADCAST => {
            match wparam.0 as u32 {
                PBT_APMSUSPEND => emit(Event::Suspended(true)),
                PBT_APMRESUMEAUTOMATIC => emit(Event::Suspended(false)),
                PBT_POWERSETTINGCHANGE => {
                    let setting = &*(lparam.0 as *const POWERBROADCAST_SETTING);
                    if setting.PowerSetting == GUID_CONSOLE_DISPLAY_STATE {
                        // 0 off, 1 on, 2 dimmed.
                        emit(Event::Display(setting.Data[0] != 0));
                    }
                }
                _ => {}
            }
            return LRESULT(1);
        }
        WM_CLOSE => emit(Event::Quit),
        // Windows shows the reason and waits, or the user shuts down anyway.
        WM_QUERYENDSESSION => return LRESULT((SAVING.get() == 0) as isize),
        m if m == TASKBAR_CREATED.with(|m| *m) => emit(Event::TaskbarCreated),
        _ => return DefWindowProcW(window, message, wparam, lparam),
    }
    LRESULT(0)
}

unsafe extern "system" fn foreground_changed(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    emit(Event::Foreground);
}

/// Wakes the main thread. Can be copied into other threads.
#[derive(Clone, Copy)]
pub struct Waker(isize);

impl Waker {
    pub fn new(window: HWND) -> Self {
        Self(window.0 as isize)
    }

    pub fn wake(self) {
        // SAFETY: posting to a window that is gone fails without harm.
        let _ = unsafe {
            PostMessageW(Some(HWND(self.0 as _)), WAKE, WPARAM::default(), LPARAM::default())
        };
    }
}

pub fn create_window() -> Result<HWND> {
    // SAFETY: the class refers to a static procedure and name.
    unsafe {
        let module = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: module.into(),
            lpszClassName: w!("LatchDaemon"),
            ..Default::default()
        };
        RegisterClassW(&class);
        // A message-only window does not receive broadcasts such as
        // `TaskbarCreated`, so this is a normal one that is never shown.
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("LatchDaemon"),
            w!("Latch"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        )?;
        let _ = WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION);
        let _ = RegisterPowerSettingNotification(
            HANDLE(window.0),
            &GUID_CONSOLE_DISPLAY_STATE,
            DEVICE_NOTIFY_WINDOW_HANDLE,
        );
        Ok(window)
    }
}

pub struct App {
    window: HWND,
    tray: Tray,
    config: Config,
    path: PathBuf,
    /// The file is from a newer version and must not be overwritten.
    read_only: bool,
    recorder: Recorder,
    calls: mpsc::Receiver<Call>,
    saves: (mpsc::Sender<Saved>, mpsc::Receiver<Saved>),
    paused: bool,
    locked: bool,
    display_off: bool,
    suspended: bool,
    fullscreen: bool,
    hook: Option<HWINEVENTHOOK>,
    settings: Option<Child>,
    last_clip: Option<PathBuf>,
    /// Hotkeys that another program owns.
    taken: Vec<String>,
}

impl App {
    pub fn new(window: HWND, path: PathBuf, calls: mpsc::Receiver<Call>) -> Self {
        let tray = Tray::new(window);
        let first_run = !path.exists();
        let (config, read_only) = match Config::load(&path) {
            Ok(config) => (config, false),
            Err(e) => {
                log!("{}: {e}", path.display());
                tray.complain("A configuração não pôde ser lida. Usando os valores padrão.");
                let newer = matches!(e, LoadError::Newer(_));
                if !newer {
                    let _ = std::fs::copy(&path, path.with_extension("toml.broken"));
                }
                (Config::default(), newer)
            }
        };
        let mut app = Self {
            window,
            tray,
            recorder: Recorder::new(&config, &buffer_folder(&config)),
            config,
            path,
            read_only,
            calls,
            saves: mpsc::channel(),
            paused: false,
            locked: false,
            display_off: false,
            suspended: false,
            fullscreen: false,
            hook: None,
            settings: None,
            last_clip: None,
            taken: Vec::new(),
        };
        app.bind_hotkeys();
        app.watch_foreground();
        app.update();
        if first_run {
            let _ = app.config.store(&app.path);
            app.open_settings();
        }
        app
    }

    /// Makes Latch start with Windows again if the configuration says so.
    pub fn restore_autostart(&self) {
        if self.config.behaviour.autostart
            && let Err(e) = autostart::restore()
        {
            log!("autostart: {e}");
        }
    }

    /// Handles events until the user quits.
    pub fn run(&mut self) {
        let mut message = MSG::default();
        // SAFETY: a standard message loop.
        while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            while let Some(event) = EVENTS.with_borrow_mut(VecDeque::pop_front) {
                if !self.handle(event) {
                    return self.finish_saves();
                }
            }
        }
    }

    /// Waits for unfinished clips, because they are lost when the process ends.
    fn finish_saves(&mut self) {
        self.recorder.stop();
        if SAVING.get() > 0 {
            log!("waiting for a clip");
            self.tray.tip("Latch: terminando de salvar o clipe");
        }
        while SAVING.get() > 0 {
            let Ok(result) = self.saves.1.recv() else { return };
            self.saved(result);
        }
    }

    /// Returns false to quit.
    fn handle(&mut self, event: Event) -> bool {
        match event {
            Event::Hotkey(1) => self.save(None),
            Event::Hotkey(2) => self.save(Some(SHORT)),
            Event::Hotkey(_) => self.set_paused(!self.paused),
            Event::Tray(WM_MOUSEMOVE) => self.tray.tip(&self.summary()),
            Event::Tray(WM_CONTEXTMENU) => {
                let chosen = self.tray.menu(&self.config.hotkeys.save, !self.paused);
                return chosen.is_none_or(|command| self.command(command));
            }
            Event::Tray(_) => self.open_settings(),
            Event::TaskbarCreated => self.tray.add(),
            Event::Locked(locked) => {
                self.locked = locked;
                self.update();
            }
            Event::Display(on) => {
                self.display_off = !on;
                self.update();
            }
            Event::Suspended(suspended) => {
                self.suspended = suspended;
                self.update();
            }
            Event::Foreground => {
                self.look();
                // SAFETY: the window belongs to this thread.
                unsafe { SetTimer(Some(self.window), LOOK, LOOK_MS, None) };
            }
            Event::Timer(id) => {
                // SAFETY: as above. Both timers fire once.
                let _ = unsafe { KillTimer(Some(self.window), id) };
                match id {
                    LOOK => self.look(),
                    _ => {
                        self.fullscreen = self.is_fullscreen();
                        self.update();
                    }
                }
            }
            Event::Wake => {
                while let Ok(result) = self.saves.1.try_recv() {
                    self.saved(result);
                }
                while let Ok((request, answer)) = self.calls.try_recv() {
                    let quit = request == Request::Quit;
                    let _ = answer.send(self.answer(request));
                    if quit {
                        // Gives the client thread time to send the answer.
                        std::thread::sleep(std::time::Duration::from_millis(50));
                        return false;
                    }
                }
            }
            Event::Quit => return false,
        }
        true
    }

    fn command(&mut self, command: Command) -> bool {
        match command {
            Command::Save => self.save(None),
            Command::SaveShort => self.save(Some(SHORT)),
            Command::Toggle => self.set_paused(!self.paused),
            Command::OpenFolder => {
                let folder = clip_folder(&self.config);
                let _ = std::fs::create_dir_all(&folder);
                // SAFETY: the strings outlive the call.
                unsafe {
                    let folder = HSTRING::from(folder.as_path());
                    ShellExecuteW(None, w!("explore"), &folder, None, None, SW_SHOWNORMAL);
                }
            }
            Command::Settings => self.open_settings(),
            Command::Quit => return false,
        }
        true
    }

    /// Starts or stops the recorder to match the current situation.
    fn update(&mut self) {
        let wanted = !(self.paused || self.locked || self.display_off || self.suspended)
            && (self.config.behaviour.record == RecordWhen::Always || self.fullscreen);
        match (wanted, self.recorder.is_running()) {
            (true, false) => self.recorder.start(),
            (false, true) => self.recorder.stop(),
            _ => return,
        }
        log!("{}", if wanted { "recording" } else { "not recording" });
    }

    fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
        self.update();
        if self.config.save.sound {
            sound::play(!paused);
        }
    }

    /// Follows the active window, but only if recording depends on it.
    fn watch_foreground(&mut self) {
        let wanted = self.config.behaviour.record == RecordWhen::Fullscreen;
        if wanted == self.hook.is_some() {
            return;
        }
        // SAFETY: the callback is static and runs on this thread.
        unsafe {
            if let Some(hook) = self.hook.take() {
                let _ = UnhookWinEvent(hook);
                return;
            }
            let event = EVENT_SYSTEM_FOREGROUND;
            let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
            self.hook =
                Some(SetWinEventHook(event, event, None, Some(foreground_changed), 0, 0, flags));
        }
        self.fullscreen = self.is_fullscreen();
    }

    fn is_fullscreen(&self) -> bool {
        foreground::is_fullscreen(&self.config.capture.monitor)
    }

    fn look(&mut self) {
        let now = self.is_fullscreen();
        // SAFETY: the window belongs to this thread.
        unsafe {
            if now {
                let _ = KillTimer(Some(self.window), LEAVE);
                self.fullscreen = true;
                self.update();
            } else if self.fullscreen {
                SetTimer(Some(self.window), LEAVE, LEAVE_MS, None);
            }
        }
    }

    fn bind_hotkeys(&mut self) {
        let keys = &self.config.hotkeys;
        let mut taken = Vec::new();
        // All of them first, because a key may move from one to another.
        for id in 1..=3 {
            // SAFETY: the window belongs to this thread.
            let _ = unsafe { UnregisterHotKey(Some(self.window), id) };
        }
        for (id, text) in [(1, &keys.save), (2, &keys.save_short), (3, &keys.toggle)] {
            // SAFETY: the window belongs to this thread.
            unsafe {
                let Some(key) = Hotkey::parse(text) else { continue };
                let modifiers = HOT_KEY_MODIFIERS(key.modifiers) | MOD_NOREPEAT;
                if RegisterHotKey(Some(self.window), id, modifiers, key.key).is_err() {
                    taken.push(key.to_string());
                }
            }
        }
        if !taken.is_empty() {
            let problem = format!("Outro programa já usa o atalho {}.", taken.join(" e "));
            log!("{problem}");
            self.tray.complain(&problem);
        }
        self.taken = taken;
    }

    fn save(&self, seconds: Option<u32>) {
        let name = foreground::program();
        let mut folder = clip_folder(&self.config);
        if self.config.save.game_folders {
            folder.push(&name);
        }
        let (sender, waker) = (self.saves.0.clone(), Waker::new(self.window));
        SAVING.set(SAVING.get() + 1);
        // SAFETY: the window belongs to this thread.
        let _ = unsafe { ShutdownBlockReasonCreate(self.window, w!("Salvando um clipe")) };
        self.recorder.save(ClipRequest { seconds, folder, name }, move |result| {
            let _ = sender.send(result);
            waker.wake();
        });
        // The sound confirms the key press. A long clip takes many seconds to
        // write, and without the sound the user presses again. It comes after
        // the call above, which sets the end of the clip.
        if self.config.save.sound {
            sound::play(true);
        }
    }

    fn saved(&mut self, result: Saved) {
        SAVING.set(SAVING.get() - 1);
        if SAVING.get() == 0 {
            // SAFETY: the window belongs to this thread.
            let _ = unsafe { ShutdownBlockReasonDestroy(self.window) };
        }
        if self.config.save.sound && result.is_err() {
            sound::play(false);
        }
        match result {
            Ok(path) => self.last_clip = Some(path),
            Err(e) => {
                log!("saving failed: {e}");
                self.tray.complain(&format!("O clipe não foi salvo: {e}"));
            }
        }
    }

    fn open_settings(&mut self) {
        if let Some(child) = &mut self.settings
            && child.try_wait().is_ok_and(|status| status.is_none())
        {
            // SAFETY: a window that is not found gives an error.
            unsafe {
                if let Ok(window) = FindWindowW(None, SETTINGS_TITLE) {
                    let _ = ShowWindow(window, SW_RESTORE);
                    let _ = SetForegroundWindow(window);
                }
            }
            return;
        }
        let exe = std::env::current_exe().map(|p| p.with_file_name("latch-settings.exe"));
        match exe.and_then(|exe| std::process::Command::new(exe).spawn()) {
            Ok(child) => self.settings = Some(child),
            Err(e) => {
                log!("settings window: {e}");
                self.tray.complain("A janela de configurações não foi encontrada.");
            }
        }
    }

    fn answer(&mut self, request: Request) -> Response {
        match request {
            Request::GetState => Response::State(Box::new(State {
                config: Box::new(self.config.clone()),
                status: self.status(),
                clip_folder: clip_folder(&self.config).display().to_string(),
                // The client thread adds what takes time to find out.
                monitors: Vec::new(),
                microphones: Vec::new(),
                audio_apps: Vec::new(),
                codecs: Vec::new(),
                full_colour: false,
            })),
            Request::GetStatus => Response::Status(self.status()),
            Request::SetConfig(config) => match self.reconfigure(config.sanitise()) {
                Ok(()) => Response::Ok,
                Err(e) => Response::Error(e),
            },
            Request::Save { seconds } => {
                self.save(seconds);
                Response::Ok
            }
            Request::SetPaused(paused) => {
                self.set_paused(paused);
                Response::Ok
            }
            Request::OpenSettings => {
                self.open_settings();
                Response::Ok
            }
            Request::Hello { .. } | Request::Quit => Response::Ok,
        }
    }

    fn reconfigure(&mut self, config: Config) -> std::result::Result<(), String> {
        if self.read_only {
            return Err("a configuração foi criada por uma versão mais nova do Latch".into());
        }
        if config == self.config {
            return Ok(());
        }
        config.store(&self.path).map_err(|e| format!("não foi possível salvar: {e}"))?;
        let old = std::mem::replace(&mut self.config, config);
        let new = &self.config;
        let restart = old.restarts_recording(new);
        if old.behaviour.autostart != new.behaviour.autostart
            && let Err(e) = autostart::set(new.behaviour.autostart)
        {
            log!("autostart: {e}");
        }
        if restart {
            self.recorder.stop();
            self.recorder = Recorder::new(&self.config, &buffer_folder(&self.config));
        } else {
            self.recorder.adjust(&self.config);
        }
        if old.hotkeys != self.config.hotkeys {
            self.bind_hotkeys();
        }
        self.watch_foreground();
        self.update();
        Ok(())
    }

    fn status(&self) -> Status {
        let status = self.recorder.status();
        Status {
            recording: self.recorder.is_running(),
            paused: self.paused,
            error: status.error,
            taken: self.taken.clone(),
            encoder: status.encoder,
            ten_bit: status.ten_bit,
            full_colour: status.full_colour,
            buffered_seconds: status.seconds,
            ram_mb: status.ram_mb,
            disk_mb: status.disk_mb,
            bitrate_kbps: status.bitrate_kbps,
            written_mb: status.written_mb,
            last_clip: self.last_clip.as_ref().map(|p| p.display().to_string()),
            levels: status.levels,
        }
    }

    /// Text of the tooltip.
    fn summary(&self) -> String {
        let status = self.status();
        if let Some(error) = status.error {
            return format!("Latch: {error}");
        }
        let time = format!("{}:{:02}", status.buffered_seconds / 60, status.buffered_seconds % 60);
        if status.recording {
            format!("Latch: {time} no buffer")
        } else if self.paused {
            format!("Latch: pausado, {time} no buffer")
        } else {
            format!("Latch: em espera, {time} no buffer")
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.recorder.stop();
    }
}

fn clip_folder(config: &Config) -> PathBuf {
    if !config.save.dir.as_os_str().is_empty() {
        return config.save.dir.clone();
    }
    // SAFETY: the returned string is copied and freed.
    let videos = unsafe {
        SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None).map(|path| {
            let copy = path.to_string().unwrap_or_default();
            CoTaskMemFree(Some(path.0.cast()));
            copy
        })
    };
    videos.map_or_else(|_| std::env::temp_dir(), PathBuf::from).join("Latch")
}

fn buffer_folder(config: &Config) -> PathBuf {
    let folder: &Path = &config.buffer.dir;
    if folder.as_os_str().is_empty() { clip_folder(config) } else { folder.into() }
}
