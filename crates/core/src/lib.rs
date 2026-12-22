//! Platform independent parts of Latch.
//!
//! Nothing here touches Win32 or a GPU, so the replay policy can be tested
//! on any machine.

pub mod config;
pub mod hotkey;
pub mod ipc;
pub mod media;
pub mod ring;
