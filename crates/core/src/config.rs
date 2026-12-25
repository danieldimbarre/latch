//! User configuration, stored as TOML. The daemon is the only writer.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{media::VideoCodec, ring::Limits};

pub const SCHEMA: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub schema: u32,
    pub capture: Capture,
    pub video: Video,
    pub buffer: Buffer,
    pub audio: Audio,
    pub save: Save,
    pub hotkeys: Hotkeys,
    pub behaviour: Behaviour,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Capture {
    /// Display device name such as `\\.\DISPLAY1`. Empty means the primary.
    pub monitor: String,
    pub fps: u32,
    pub cursor: bool,
    /// Skip frames that did not change instead of encoding a repeat. This saves
    /// CPU time on a still desktop. The file then has a variable frame rate,
    /// which some editors do not handle well.
    pub skip_static: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    Av1,
    Hevc,
    H264,
}

impl From<Codec> for VideoCodec {
    fn from(codec: Codec) -> Self {
        match codec {
            Codec::Av1 => VideoCodec::Av1,
            Codec::Hevc => VideoCodec::Hevc,
            Codec::H264 => VideoCodec::H264,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    Economy,
    Balanced,
    High,
    Maximum,
}

impl Quality {
    /// Quantiser in the codec's own scale: 0..=255 for AV1, 0..=51 otherwise.
    pub fn quantiser(self, codec: Codec) -> u16 {
        match (codec, self) {
            (Codec::Av1, Quality::Economy) => 130,
            (Codec::Av1, Quality::Balanced) => 104,
            (Codec::Av1, Quality::High) => 80,
            (Codec::Av1, Quality::Maximum) => 56,
            (_, Quality::Economy) => 32,
            (_, Quality::Balanced) => 28,
            (_, Quality::High) => 25,
            (_, Quality::Maximum) => 21,
        }
    }
}

/// How to reach the video encoder of the GPU.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EncoderPath {
    /// The interface of the GPU vendor. The one of Windows is the fallback.
    Auto,
    /// The interface of Windows.
    Windows,
}

/// Size of the picture in a clip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Resolution {
    /// The size the screen has when the recording starts.
    #[serde(rename = "screen")]
    Screen,
    #[serde(rename = "720p")]
    P720,
    #[serde(rename = "1080p")]
    P1080,
    #[serde(rename = "1440p")]
    P1440,
}

impl Resolution {
    /// Width and height, unless the screen decides them.
    pub fn size(self) -> Option<(u32, u32)> {
        match self {
            Self::Screen => None,
            Self::P720 => Some((1280, 720)),
            Self::P1080 => Some((1920, 1080)),
            Self::P1440 => Some((2560, 1440)),
        }
    }
}

impl Video {
    /// Size of a clip of a screen with `screen` pixels.
    pub fn clip_size(&self, screen: (u32, u32)) -> (u32, u32) {
        // Encoders want even sizes.
        self.resolution.size().unwrap_or((screen.0 & !1, screen.1 & !1))
    }

    /// Whether ten bits per colour exist with this codec.
    pub fn allows_ten_bit(&self) -> bool {
        self.codec != Codec::H264
    }

    /// Whether full colour exists with this codec and this way to the GPU.
    pub fn allows_full_colour(&self) -> bool {
        self.codec == Codec::Hevc && self.encoder == EncoderPath::Auto
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Video {
    pub codec: Codec,
    pub encoder: EncoderPath,
    pub quality: Quality,
    /// Ten bits per colour instead of eight, where the encoder can do it. A
    /// better quality costs games less than this.
    pub ten_bit: bool,
    /// The colour of every pixel instead of every fourth. Only HEVC can do it,
    /// and not every player opens such a file.
    pub full_colour: bool,
    pub resolution: Resolution,
    /// Fill the clip with a picture of another shape, such as a game in 4:3,
    /// instead of putting black bars beside it.
    pub stretch: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BufferMode {
    /// Everything in memory. No disk writes until a clip is saved.
    Ram,
    /// Everything on disk. Memory use stays at a few megabytes.
    Disk,
    /// Memory while there is room for games, disk for the remainder.
    Hybrid,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Buffer {
    pub mode: BufferMode,
    pub seconds: u32,
    /// Limit for the whole buffer in megabytes.
    pub max_mb: u32,
    /// Hybrid: the most memory the buffer may use. The disk mode has the same
    /// limit while the disk cannot be used.
    pub ram_mb: u32,
    /// Hybrid: physical memory that is left free for games.
    pub keep_free_mb: u32,
    /// Folder of the temporary buffer file. Empty means the clip folder.
    pub dir: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", tag = "source")]
pub enum Source {
    /// Every other enabled track mixed together. Most players only play the
    /// first track, so this one makes a clip useful without editing.
    Mix,
    /// Empty `device` means the default communication device.
    Microphone {
        #[serde(default)]
        device: String,
    },
    /// Only the process tree of this executable.
    App { app: String },
    /// Everything the PC plays, except the process tree of `except`.
    Desktop {
        #[serde(default)]
        except: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub name: String,
    #[serde(flatten)]
    pub source: Source,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Linear gain.
    #[serde(default = "unity")]
    pub gain: f32,
}

fn yes() -> bool {
    true
}

fn unity() -> f32 {
    1.0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Audio {
    pub bitrate_kbps: u32,
    pub tracks: Vec<Track>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Save {
    /// Empty means `Videos\Latch`.
    pub dir: PathBuf,
    /// Group clips in one folder per game.
    pub game_folders: bool,
    pub sound: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotkeys {
    pub save: String,
    /// Saves only the last 30 seconds.
    pub save_short: String,
    pub toggle: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordWhen {
    Always,
    /// Only while the active window covers the whole monitor that is recorded.
    Fullscreen,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Behaviour {
    pub record: RecordWhen,
    pub autostart: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema: SCHEMA,
            capture: Default::default(),
            video: Default::default(),
            buffer: Default::default(),
            audio: Default::default(),
            save: Default::default(),
            hotkeys: Default::default(),
            behaviour: Default::default(),
        }
    }
}

impl Default for Capture {
    fn default() -> Self {
        Self { monitor: String::new(), fps: 60, cursor: true, skip_static: true }
    }
}

impl Default for Video {
    fn default() -> Self {
        Self {
            codec: Codec::Av1,
            encoder: EncoderPath::Auto,
            quality: Quality::High,
            ten_bit: false,
            full_colour: false,
            resolution: Resolution::Screen,
            stretch: false,
        }
    }
}

impl Default for Buffer {
    fn default() -> Self {
        Self {
            mode: BufferMode::Hybrid,
            seconds: 20 * 60,
            max_mb: 6 * 1024,
            ram_mb: 1024,
            keep_free_mb: 3 * 1024,
            dir: PathBuf::new(),
        }
    }
}

impl Default for Audio {
    fn default() -> Self {
        let track =
            |name: &str, source| Track { name: name.into(), source, enabled: true, gain: 1.0 };
        let discord = || "Discord.exe".to_string();
        Self {
            bitrate_kbps: 160,
            tracks: vec![
                track("Tudo", Source::Mix),
                track("Microfone", Source::Microphone { device: String::new() }),
                track("Discord", Source::App { app: discord() }),
                track("Desktop", Source::Desktop { except: discord() }),
            ],
        }
    }
}

impl Default for Save {
    fn default() -> Self {
        Self { dir: PathBuf::new(), game_folders: false, sound: true }
    }
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self { save: "Alt+F10".into(), save_short: String::new(), toggle: String::new() }
    }
}

impl Default for Behaviour {
    fn default() -> Self {
        Self { record: RecordWhen::Always, autostart: false }
    }
}

/// Why a file could not be used as it is.
#[derive(Debug)]
pub enum LoadError {
    Io(io::Error),
    Parse(String),
    /// Written by a newer version. It must not be overwritten.
    Newer(u32),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Parse(e) => write!(f, "{e}"),
            Self::Newer(v) => write!(f, "written by a newer version (schema {v})"),
        }
    }
}

impl std::error::Error for LoadError {}

impl Config {
    /// Brings every value into the range the pipeline supports.
    pub fn sanitise(mut self) -> Self {
        self.capture.fps = self.capture.fps.clamp(24, 240);
        self.buffer.seconds = self.buffer.seconds.clamp(10, 4 * 3600);
        self.buffer.max_mb = self.buffer.max_mb.clamp(128, 256 * 1024);
        self.buffer.ram_mb = self.buffer.ram_mb.clamp(16, self.buffer.max_mb);
        self.buffer.keep_free_mb = self.buffer.keep_free_mb.min(64 * 1024);
        // The bitrates that the Media Foundation AAC encoder accepts.
        self.audio.bitrate_kbps = *[96u32, 128, 160, 192]
            .iter()
            .min_by_key(|b| b.abs_diff(self.audio.bitrate_kbps))
            .unwrap();
        self.audio.tracks.truncate(8);
        for track in &mut self.audio.tracks {
            track.gain = if track.gain.is_finite() { track.gain.clamp(0.0, 4.0) } else { 1.0 };
        }
        self
    }

    /// Whether switching to `new` starts a new recording with an empty buffer.
    /// Names and volumes of tracks can change while recording.
    pub fn restarts_recording(&self, new: &Self) -> bool {
        let folder = |c: &Self| {
            if c.buffer.dir.as_os_str().is_empty() {
                c.save.dir.clone()
            } else {
                c.buffer.dir.clone()
            }
        };
        let recorded = |c: &Self| {
            c.audio
                .tracks
                .iter()
                .filter(|t| t.enabled)
                .map(|t| t.source.clone())
                .collect::<Vec<_>>()
        };
        (&self.capture, &self.video, &self.buffer, self.audio.bitrate_kbps)
            != (&new.capture, &new.video, &new.buffer, new.audio.bitrate_kbps)
            || recorded(self) != recorded(new)
            || folder(self) != folder(new)
    }

    /// The part of `new` that works without a new recording. The rest stays as
    /// it is, so that a small change does not empty the buffer.
    pub fn harmless(&self, new: &Self) -> Self {
        let mut config = self.clone();
        (config.hotkeys, config.behaviour) = (new.hotkeys.clone(), new.behaviour.clone());
        (config.save.game_folders, config.save.sound) = (new.save.game_folders, new.save.sound);
        for part in [
            |to: &mut Self, from: &Self| to.save.dir.clone_from(&from.save.dir),
            |to: &mut Self, from: &Self| to.audio.tracks.clone_from(&from.audio.tracks),
        ] {
            let mut more = config.clone();
            part(&mut more, new);
            if !self.restarts_recording(&more) {
                config = more;
            }
        }
        // A new source, or a track switched on or off, has to wait. Names and
        // volumes of tracks with the same source do not, unless the number of
        // tracks changes.
        if config.audio.tracks != new.audio.tracks
            && config.audio.tracks.len() == new.audio.tracks.len()
        {
            for (to, from) in config.audio.tracks.iter_mut().zip(&new.audio.tracks) {
                if to.source == from.source {
                    (to.gain, to.name) = (from.gain, from.name.clone());
                }
            }
        }
        config
    }

    pub fn limits(&self) -> Limits {
        Limits { seconds: self.buffer.seconds, max_bytes: (self.buffer.max_mb as u64) << 20 }
    }

    /// A missing file yields the defaults.
    pub fn load(path: &Path) -> Result<Self, LoadError> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(LoadError::Io(e)),
        };
        let config: Self = toml::from_str(&text).map_err(|e| LoadError::Parse(e.to_string()))?;
        if config.schema > SCHEMA {
            return Err(LoadError::Newer(config.schema));
        }
        Ok(config.sanitise())
    }

    /// Replaces the file in one step, so a crash leaves the old or the new one.
    pub fn store(&self, path: &Path) -> io::Result<()> {
        let text = toml::to_string_pretty(self).map_err(io::Error::other)?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let temp = path.with_extension("toml.tmp");
        let mut file = fs::File::create(&temp)?;
        io::Write::write_all(&mut file, text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_a_round_trip() {
        let config = Config::default();
        let text = toml::to_string_pretty(&config).unwrap();
        assert_eq!(toml::from_str::<Config>(&text).unwrap(), config);
    }

    #[test]
    fn missing_fields_use_defaults() {
        let config: Config = toml::from_str("[buffer]\nseconds = 60\n").unwrap();
        assert_eq!(config.buffer.seconds, 60);
        assert_eq!(config.audio, Audio::default());
    }

    #[test]
    fn tracks_are_readable_by_hand() {
        let text = "[[audio.tracks]]\nname = \"Game\"\nsource = \"app\"\napp = \"game.exe\"\n";
        let config: Config = toml::from_str(text).unwrap();
        let track = &config.audio.tracks[0];
        assert_eq!(track.source, Source::App { app: "game.exe".into() });
        assert!(track.enabled && track.gain == 1.0);
    }

    #[test]
    fn extreme_values_are_brought_into_range() {
        let text = "[capture]\nfps = 100000\n[audio]\nbitrate_kbps = 999\n[buffer]\nseconds = 0\n";
        let config = toml::from_str::<Config>(text).unwrap().sanitise();
        assert_eq!(
            (config.capture.fps, config.audio.bitrate_kbps, config.buffer.seconds),
            (240, 192, 10)
        );
    }

    #[test]
    fn only_what_needs_it_restarts_the_recording() {
        let old = Config::default();
        let mut new = old.clone();
        new.audio.tracks[1].gain = 0.5;
        new.audio.tracks[2].name = "Amigos".into();
        new.save.sound = false;
        new.hotkeys.save = "Alt+X".into();
        assert!(!old.restarts_recording(&new));
        assert_eq!(old.harmless(&new), new);

        let volume = new.clone();
        new.audio.tracks[3].enabled = false;
        new.video.quality = Quality::Maximum;
        assert!(old.restarts_recording(&new));
        assert_eq!(old.harmless(&new), volume);
    }

    #[test]
    fn the_clip_folder_waits_if_the_buffer_lies_in_it() {
        let mut old = Config::default();
        let moved = |old: &Config| {
            let mut new = old.clone();
            new.save.dir = "D:\\Clips".into();
            new
        };
        assert_eq!(old.harmless(&moved(&old)), old);
        old.buffer.dir = "C:\\Buffer".into();
        assert_eq!(old.harmless(&moved(&old)), moved(&old));
    }

    #[test]
    fn newer_files_are_left_alone() {
        let dir = std::env::temp_dir().join(format!("latch-config-{}", std::process::id()));
        let path = dir.join("config.toml");
        Config { schema: SCHEMA + 1, ..Default::default() }.store(&path).unwrap();
        assert!(matches!(Config::load(&path), Err(LoadError::Newer(_))));
        fs::remove_dir_all(dir).unwrap();
    }
}
