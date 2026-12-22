//! The icon in the notification area and its menu.

use windows::{
    Win32::{
        Foundation::{HWND, POINT},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Shell::{
                NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_ERROR, NIIF_NOSOUND,
                NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NOTIFYICON_VERSION_4,
                NOTIFYICONDATAW, Shell_NotifyIconW,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, PCWSTR},
};

/// Callback message of the icon.
pub const MESSAGE: u32 = WM_APP + 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Command {
    Save = 1,
    SaveShort,
    Toggle,
    OpenFolder,
    Settings,
    Quit,
}

pub struct Tray {
    window: HWND,
    icon: HICON,
}

fn copy(text: &str, to: &mut [u16]) {
    let last = to.len() - 1;
    let mut end = 0;
    for (slot, unit) in to[..last].iter_mut().zip(text.encode_utf16()) {
        *slot = unit;
        end += 1;
    }
    to[end] = 0;
}

impl Tray {
    pub fn new(window: HWND) -> Self {
        // SAFETY: resource 1 is the icon that the build script embeds.
        let icon = unsafe {
            let module = GetModuleHandleW(None).unwrap_or_default();
            let size = GetSystemMetrics(SM_CXSMICON);
            LoadImageW(Some(module.into()), PCWSTR(1 as _), IMAGE_ICON, size, size, LR_DEFAULTCOLOR)
                .map(|h| HICON(h.0))
                .unwrap_or_default()
        };
        let tray = Self { window, icon };
        tray.add();
        tray
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: 1,
            ..Default::default()
        }
    }

    /// Shows the icon. Explorer forgets it when it restarts.
    pub fn add(&self) {
        let mut data = self.data();
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = MESSAGE;
        data.hIcon = self.icon;
        copy("Latch", &mut data.szTip);
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        // SAFETY: the structure is complete for the flags that are set.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &data);
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
        }
    }

    pub fn tip(&self, text: &str) {
        let mut data = self.data();
        data.uFlags = NIF_TIP | NIF_SHOWTIP;
        copy(text, &mut data.szTip);
        // SAFETY: as above.
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }

    /// Shows a notification about something that went wrong.
    pub fn complain(&self, text: &str) {
        let mut data = self.data();
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = NIIF_ERROR | NIIF_NOSOUND;
        copy("Latch", &mut data.szInfoTitle);
        copy(text, &mut data.szInfo);
        // SAFETY: as above.
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
    }

    /// Opens the menu at the mouse and returns what was chosen.
    pub fn menu(&self, save: &str, recording: bool) -> Option<Command> {
        let items = [
            (Command::Save, format!("Salvar replay\t{save}")),
            (Command::SaveShort, "Salvar os últimos 30 segundos".into()),
            (Command::Toggle, if recording { "Pausar" } else { "Continuar" }.into()),
            (Command::OpenFolder, "Abrir a pasta de clipes".into()),
            (Command::Settings, "Configurações".into()),
            (Command::Quit, "Sair".into()),
        ];
        // SAFETY: the menu is destroyed after use.
        unsafe {
            let menu = CreatePopupMenu().ok()?;
            for (command, text) in &items {
                if matches!(command, Command::Toggle | Command::Settings | Command::Quit) {
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
                }
                let _ = AppendMenuW(menu, MF_STRING, *command as usize, &HSTRING::from(text));
            }
            let _ = SetMenuDefaultItem(menu, Command::Settings as u32, 0);
            let mut at = POINT::default();
            let _ = GetCursorPos(&mut at);
            // Without focus the menu would stay open after a click elsewhere.
            let _ = SetForegroundWindow(self.window);
            let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
            let chosen = TrackPopupMenu(menu, flags, at.x, at.y, None, self.window, None).0;
            let _ =
                PostMessageW(Some(self.window), WM_NULL, Default::default(), Default::default());
            let _ = DestroyMenu(menu);
            items.iter().map(|i| i.0).find(|c| *c as i32 == chosen)
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        // SAFETY: removes the icon that `add` created.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
            let _ = DestroyIcon(self.icon);
        }
    }
}
