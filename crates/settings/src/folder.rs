//! The folder dialog of Windows.

use std::{path::PathBuf, sync::mpsc::Receiver};

use eframe::egui::Context;
use windows::Win32::{
    System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize,
    },
    UI::Shell::{
        FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH,
    },
};

/// Opens the dialog on a new thread, because it runs its own message loop. The
/// receiver yields nothing if the user cancels.
pub fn pick(ctx: Context) -> Receiver<PathBuf> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        if let Ok(path) = show() {
            let _ = sender.send(path);
        }
        drop(sender);
        ctx.request_repaint();
    });
    receiver
}

fn show() -> windows::core::Result<PathBuf> {
    // SAFETY: COM is initialised for this thread, which ends afterwards.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = (|| {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
            dialog.Show(None)?;
            let name = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = name.to_string().unwrap_or_default().into();
            CoTaskMemFree(Some(name.0.cast()));
            Ok(path)
        })();
        CoUninitialize();
        result
    }
}
