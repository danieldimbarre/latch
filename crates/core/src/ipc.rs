//! Messages between the daemon and its clients, the settings window and the
//! command line.
//!
//! Frames are a little-endian `u32` length followed by a postcard body.

use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::config::Config;

/// Bumped on every change to the messages below. Both executables ship
/// together, so a mismatch means a stale process is still running.
pub const PROTOCOL: u32 = 3;

/// Name of the pipe. It contains the user, because two people can be logged in.
pub fn pipe_name() -> String {
    let user = std::env::var("USERNAME").unwrap_or_default();
    format!(r"\\.\pipe\latch-{}", user.replace('\\', "-"))
}

const MAX_FRAME: usize = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Request {
    Hello {
        protocol: u32,
    },
    /// Everything the settings window shows. Slow, because it lists devices.
    GetState,
    /// Only the part that changes all the time.
    GetStatus,
    SetConfig(#[serde(with = "as_toml")] Box<Config>),
    /// Save the last `seconds`, or the whole buffer.
    Save {
        seconds: Option<u32>,
    },
    SetPaused(bool),
    OpenSettings,
    Quit,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Response {
    Hello { protocol: u32 },
    State(Box<State>),
    Status(Status),
    Ok,
    Error(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    #[serde(with = "as_toml")]
    pub config: Box<Config>,
    pub status: Status,
    /// Where clips go, also if the configuration leaves it open.
    pub clip_folder: String,
    pub monitors: Vec<Monitor>,
    pub microphones: Vec<Device>,
    /// Executables that currently play or recently played sound.
    pub audio_apps: Vec<String>,
    /// Codecs that the GPU can encode.
    pub codecs: Vec<crate::config::Codec>,
    /// Whether it can keep the colour of every pixel.
    pub full_colour: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Monitor {
    pub id: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub recording: bool,
    pub paused: bool,
    pub error: Option<String>,
    pub encoder: String,
    /// Whether the recording really has ten bits, because the GPU can refuse
    /// them. Nothing until the first picture is encoded.
    pub ten_bit: Option<bool>,
    /// The same for the colour of every pixel.
    pub full_colour: Option<bool>,
    pub buffered_seconds: u32,
    pub ram_mb: u32,
    pub disk_mb: u32,
    pub bitrate_kbps: u32,
    /// Disk writes of the buffer since the start.
    pub written_mb: u32,
    pub last_clip: Option<String>,
    /// Shortcuts that belong to another program.
    pub taken: Vec<String>,
    /// Peak of each configured track, 0..=1. Empty while nothing is recorded.
    pub levels: Vec<f32>,
}

/// Postcard is not self-describing, so it cannot carry the tagged and flattened
/// types of the configuration. The configuration is sent as TOML text instead.
mod as_toml {
    use super::Config;
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _, ser::Error as _};

    pub fn serialize<S: Serializer>(config: &Config, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&toml::to_string(config).map_err(S::Error::custom)?)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Box<Config>, D::Error> {
        toml::from_str(&String::deserialize(d)?).map(Box::new).map_err(D::Error::custom)
    }
}

pub fn send<T: Serialize>(to: &mut impl Write, message: &T) -> io::Result<()> {
    let body = postcard::to_stdvec(message).map_err(io::Error::other)?;
    let mut frame = Vec::with_capacity(body.len() + 4);
    frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
    frame.extend_from_slice(&body);
    to.write_all(&frame)?;
    to.flush()
}

pub fn receive<T: DeserializeOwned>(from: &mut impl Read) -> io::Result<T> {
    let mut len = [0; 4];
    from.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "IPC frame is too large"));
    }
    let mut body = vec![0; len];
    from.read_exact(&mut body)?;
    postcard::from_bytes(&body).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip() {
        let request = Request::Save { seconds: Some(30) };
        let mut wire = Vec::new();
        send(&mut wire, &request).unwrap();
        assert_eq!(receive::<Request>(&mut wire.as_slice()).unwrap(), request);
    }

    #[test]
    fn configuration_round_trips() {
        let request = Request::SetConfig(Box::default());
        let mut wire = Vec::new();
        send(&mut wire, &request).unwrap();
        assert_eq!(receive::<Request>(&mut wire.as_slice()).unwrap(), request);
    }

    #[test]
    fn oversized_frames_are_rejected() {
        let wire = u32::MAX.to_le_bytes();
        assert!(receive::<Request>(&mut wire.as_slice()).is_err());
    }
}
