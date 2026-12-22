//! The AAC encoder that ships with Windows.

use std::mem::ManuallyDrop;

use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
    },
    core::{GUID, Result},
};

use crate::{BLOCK, SAMPLE_RATE};

/// `CLSID_AACMFTEncoder` and `CLSID_CMSAACDecMFT`.
const ENCODER: GUID = GUID::from_u128(0x93af0c51_2275_45d2_a35b_f2ba21caed00);
const DECODER: GUID = GUID::from_u128(0x32d186a7_218f_4c75_8876_dd77273a8999);

/// A stereo AAC-LC packet that decodes to silence.
pub const SILENCE: [u8; 6] = [0x21, 0x10, 0x04, 0x60, 0x8c, 0x1c];

/// Bitrates the encoder accepts, in kbit/s.
const RATES: [u32; 4] = [96, 128, 160, 192];

/// Duration of a block in units of 100 ns.
const BLOCK_TIME: i64 = BLOCK as i64 * 10_000_000 / SAMPLE_RATE as i64;

/// Interleaved 16 bit stereo.
pub type Block = [i16; BLOCK * 2];

pub struct Encoder {
    mft: IMFTransform,
    input: IMFSample,
    output: IMFSample,
    time: i64,
    pub specific_config: Vec<u8>,
    pub bitrate: u32,
}

fn audio_type(subtype: &GUID, extra: &[(GUID, u32)]) -> Result<IMFMediaType> {
    // SAFETY: attribute setters on an object owned here.
    unsafe {
        let kind = MFCreateMediaType()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        kind.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        kind.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, SAMPLE_RATE)?;
        kind.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        kind.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        for (key, value) in extra {
            kind.SetUINT32(key, *value)?;
        }
        Ok(kind)
    }
}

fn pcm_type() -> Result<IMFMediaType> {
    let bytes = SAMPLE_RATE * 4;
    audio_type(
        &MFAudioFormat_PCM,
        &[(MF_MT_AUDIO_BLOCK_ALIGNMENT, 4), (MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes)],
    )
}

fn sample(size: usize) -> Result<IMFSample> {
    // SAFETY: as above.
    unsafe {
        let sample = MFCreateSample()?;
        sample.AddBuffer(&MFCreateMemoryBuffer(size as u32)?)?;
        Ok(sample)
    }
}

/// Replaces the content of a sample.
fn fill(sample: &IMFSample, data: &[u8]) -> Result<()> {
    // SAFETY: the buffer was created with room for `data`.
    unsafe {
        let buffer = sample.GetBufferByIndex(0)?;
        let mut to = std::ptr::null_mut();
        buffer.Lock(&mut to, None, None)?;
        std::ptr::copy_nonoverlapping(data.as_ptr(), to, data.len());
        buffer.Unlock()?;
        buffer.SetCurrentLength(data.len() as u32)
    }
}

/// Fetches one packet. Returns false if the transform wants more input.
fn pull(mft: &IMFTransform, sample: &IMFSample, out: &mut Vec<u8>) -> Result<bool> {
    out.clear();
    // SAFETY: the sample is lent to the transform for the call only.
    unsafe {
        sample.GetBufferByIndex(0)?.SetCurrentLength(0)?;
        let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
            pSample: ManuallyDrop::new(Some(sample.clone())),
            ..Default::default()
        }];
        let mut status = 0;
        let result = mft.ProcessOutput(0, &mut buffers, &mut status);
        ManuallyDrop::drop(&mut buffers[0].pSample);
        ManuallyDrop::drop(&mut buffers[0].pEvents);
        match result {
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(false),
            other => other?,
        }
        let buffer = sample.GetBufferByIndex(0)?;
        let (mut from, mut len) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut from, None, Some(&mut len))?;
        out.extend_from_slice(std::slice::from_raw_parts(from, len as usize));
        buffer.Unlock()?;
        Ok(true)
    }
}

fn bytes(block: &Block) -> &[u8] {
    // SAFETY: integers without padding.
    unsafe { std::slice::from_raw_parts(block.as_ptr().cast(), size_of_val(block)) }
}

impl Encoder {
    /// COM must be initialised on this thread.
    pub fn new(kbps: u32) -> Result<Self> {
        let kbps = RATES.into_iter().min_by_key(|r| r.abs_diff(kbps)).unwrap();
        // SAFETY: a documented sequence of calls on an object owned here.
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_LITE)?;
            let mft: IMFTransform = CoCreateInstance(&ENCODER, None, CLSCTX_INPROC_SERVER)?;
            let output = audio_type(
                &MFAudioFormat_AAC,
                &[
                    (MF_MT_AUDIO_AVG_BYTES_PER_SECOND, kbps * 125),
                    // Raw packets without ADTS headers.
                    (MF_MT_AAC_PAYLOAD_TYPE, 0),
                ],
            )?;
            mft.SetInputType(0, &pcm_type()?, 0)?;
            mft.SetOutputType(0, &output, 0)?;
            let mut user = vec![0; output_blob_size(&mft)?];
            mft.GetOutputCurrentType(0)?.GetBlob(&MF_MT_USER_DATA, &mut user, None)?;
            // The first 12 bytes are the tail of a HEAACWAVEINFO structure.
            let specific_config = user.get(12..14).unwrap_or(&[0x11, 0x90]).to_vec();
            let info = mft.GetOutputStreamInfo(0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            Ok(Self {
                input: sample(size_of::<Block>())?,
                output: sample(info.cbSize.max(4096) as usize)?,
                mft,
                time: 0,
                specific_config,
                bitrate: kbps * 1000,
            })
        }
    }

    /// Encodes one block. The packet for it comes out one call later or in the
    /// same call; `out` is empty while the encoder is still filling up.
    pub fn encode(&mut self, block: &Block, out: &mut Vec<u8>) -> Result<()> {
        fill(&self.input, bytes(block))?;
        // SAFETY: the transform copies the input before it asks for more.
        unsafe {
            // The encoder insists on a time but does nothing with it.
            self.input.SetSampleTime(self.time)?;
            self.input.SetSampleDuration(BLOCK_TIME)?;
            self.mft.ProcessInput(0, &self.input, 0)?;
        }
        self.time += BLOCK_TIME;
        pull(&self.mft, &self.output, out).map(|_| ())
    }
}

unsafe fn output_blob_size(mft: &IMFTransform) -> Result<usize> {
    Ok(mft.GetOutputCurrentType(0)?.GetBlobSize(&MF_MT_USER_DATA)? as usize)
}

/// The matching decoder, used to measure the encoder.
pub struct Decoder {
    mft: IMFTransform,
    output: IMFSample,
    pcm: Vec<u8>,
}

impl Decoder {
    pub fn new(specific_config: &[u8]) -> Result<Self> {
        // SAFETY: as in `Encoder::new`.
        unsafe {
            let mft: IMFTransform = CoCreateInstance(&DECODER, None, CLSCTX_INPROC_SERVER)?;
            let input = audio_type(&MFAudioFormat_AAC, &[(MF_MT_AAC_PAYLOAD_TYPE, 0)])?;
            let mut user = vec![0u8; 12];
            // wAudioProfileLevelIndication: unknown.
            user[2] = 0xfe;
            user.extend_from_slice(specific_config);
            input.SetBlob(&MF_MT_USER_DATA, &user)?;
            mft.SetInputType(0, &input, 0)?;
            mft.SetOutputType(0, &pcm_type()?, 0)?;
            Ok(Self { mft, output: sample(1 << 16)?, pcm: Vec::new() })
        }
    }

    /// Decodes a packet and appends the left channel to `out`.
    pub fn decode(&mut self, packet: &[u8], out: &mut Vec<i16>) -> Result<()> {
        let input = sample(packet.len())?;
        fill(&input, packet)?;
        // SAFETY: `input` belongs to the decoder from here on.
        unsafe {
            input.SetSampleTime(0)?;
            self.mft.ProcessInput(0, &input, 0)?;
        }
        while pull(&self.mft, &self.output, &mut self.pcm)? {
            let frames = self.pcm.as_chunks::<4>().0;
            out.extend(frames.iter().map(|f| i16::from_le_bytes([f[0], f[1]])));
        }
        Ok(())
    }
}

/// Samples by which decoded audio lags behind what was encoded. Microsoft does
/// not document the value and has changed it before, so it is measured with an
/// impulse. This takes a few milliseconds.
pub fn delay(kbps: u32) -> Result<i64> {
    const AT: usize = 4 * BLOCK + 300;
    let mut encoder = Encoder::new(kbps)?;
    let mut decoder = Decoder::new(&encoder.specific_config)?;
    let (mut packet, mut heard) = (Vec::new(), Vec::new());
    for n in 0..12 {
        let mut block = [0; BLOCK * 2];
        if n == AT / BLOCK {
            block[AT % BLOCK * 2..][..2].fill(30_000);
        }
        encoder.encode(&block, &mut packet)?;
        if packet.is_empty() {
            // Positions count calls, because that is how packets are stamped.
            heard.extend([0; BLOCK]);
        } else {
            decoder.decode(&packet, &mut heard)?;
        }
    }
    let peak = (0..heard.len()).max_by_key(|i| heard[*i].unsigned_abs()).unwrap_or(AT);
    Ok(peak as i64 - AT as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

    #[test]
    fn delay_is_plausible_and_stable() {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).unwrap() };
        let start = std::time::Instant::now();
        let delays: Vec<_> = RATES.iter().map(|r| delay(*r).unwrap()).collect();
        println!("delays {delays:?} in {:?}", start.elapsed());
        assert!(delays.iter().all(|d| (0..=4096).contains(d) && *d == delays[0]), "{delays:?}");
    }

    #[test]
    fn describes_itself_as_stereo_48k() {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).unwrap() };
        assert_eq!(Encoder::new(160).unwrap().specific_config, [0x11, 0x90]);
    }
}
