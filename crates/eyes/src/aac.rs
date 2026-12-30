//! PCM to AAC-LC with the encoder that comes with Windows. It runs on the CPU.

use std::mem::ManuallyDrop;

use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;
use windows::core::{GUID, Result};

use crate::mp4::{BITRATE, SoundFormat};

const ENCODER: GUID = GUID::from_u128(0x93af0c51_2275_45d2_a35b_f2ba21caed00);

/// COM and Media Foundation for this thread, until dropped.
struct Runtime;

impl Runtime {
    fn new() -> Result<Runtime> {
        // SAFETY: undone on the same thread: `Aac` can't be sent
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_LITE) {
                CoUninitialize();
                return Err(e);
            }
        }
        Ok(Runtime)
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // SAFETY: pairs with `new`
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

pub struct Aac {
    encoder: IMFTransform,
    packet: IMFSample,
    buffer: IMFMediaBuffer,
    /// Bytes of PCM in a second, and so far.
    rate: u64,
    fed: u64,
    // last: the objects above go first
    _runtime: Runtime,
}

impl Aac {
    /// 16-bit PCM at 44.1 or 48 kHz, mono or stereo.
    pub fn new(f: SoundFormat) -> Result<Aac> {
        let runtime = Runtime::new()?;
        // SAFETY: plain COM calls on objects this function owns
        unsafe {
            let encoder: IMFTransform = CoCreateInstance(&ENCODER, None, CLSCTX_INPROC_SERVER)?;
            let kind = |sub: &GUID| -> Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                t.SetGUID(&MF_MT_SUBTYPE, sub)?;
                t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, f.rate)?;
                t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, f.channels)?;
                Ok(t)
            };
            let pcm = kind(&MFAudioFormat_PCM)?;
            pcm.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, f.channels * 2)?;
            pcm.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, f.rate * f.channels * 2)?;
            let aac = kind(&MFAudioFormat_AAC)?;
            aac.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, BITRATE / 8)?;
            aac.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?; // no ADTS headers
            encoder.SetInputType(0, &pcm, 0)?;
            encoder.SetOutputType(0, &aac, 0)?;
            encoder.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            let room = encoder.GetOutputStreamInfo(0)?.cbSize.max(8192);
            let (packet, buffer) = (MFCreateSample()?, MFCreateMemoryBuffer(room)?);
            packet.AddBuffer(&buffer)?;
            Ok(Aac { encoder, packet, buffer, rate: (f.rate * f.channels * 2) as u64, fed: 0, _runtime: runtime })
        }
    }

    pub fn encode(&mut self, pcm: &[u8], out: &mut dyn FnMut(&[u8])) -> Result<()> {
        if pcm.is_empty() {
            return Ok(());
        }
        // SAFETY: the locked buffer is as long as asked for, and unlocked before it is handed over
        unsafe {
            let b = MFCreateMemoryBuffer(pcm.len() as u32)?;
            let mut p = std::ptr::null_mut();
            b.Lock(&mut p, None, None)?;
            std::ptr::copy_nonoverlapping(pcm.as_ptr(), p, pcm.len());
            b.Unlock()?;
            b.SetCurrentLength(pcm.len() as u32)?;
            let s = MFCreateSample()?;
            s.AddBuffer(&b)?;
            let at = |bytes: u64| (bytes * 10_000_000 / self.rate) as i64;
            s.SetSampleTime(at(self.fed))?;
            s.SetSampleDuration(at(pcm.len() as u64))?;
            self.fed += pcm.len() as u64;
            self.encoder.ProcessInput(0, &s, 0)?;
        }
        self.collect(out)
    }

    /// The packets still inside. Nothing can be encoded after it.
    pub fn finish(&mut self, out: &mut dyn FnMut(&[u8])) -> Result<()> {
        // SAFETY: plain COM call
        unsafe { self.encoder.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)? };
        self.collect(out)
    }

    fn collect(&mut self, out: &mut dyn FnMut(&[u8])) -> Result<()> {
        loop {
            // SAFETY: the sample is lent for the call and dropped once after it, as are the events;
            // the buffer is read only while locked
            unsafe {
                self.buffer.SetCurrentLength(0)?;
                let mut o = [MFT_OUTPUT_DATA_BUFFER {
                    pSample: ManuallyDrop::new(Some(self.packet.clone())),
                    ..Default::default()
                }];
                let mut status = 0;
                let r = self.encoder.ProcessOutput(0, &mut o, &mut status);
                let [o] = o;
                drop((ManuallyDrop::into_inner(o.pSample), ManuallyDrop::into_inner(o.pEvents)));
                match r {
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                    r => r?,
                }
                let (mut p, mut n) = (std::ptr::null_mut(), 0);
                self.buffer.Lock(&mut p, None, Some(&mut n))?;
                if n > 0 {
                    out(std::slice::from_raw_parts(p, n as usize));
                }
                self.buffer.Unlock()?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_of_sound_becomes_a_second_of_packets() {
        let mut a = match Aac::new(SoundFormat { rate: 48_000, channels: 2 }) {
            Ok(a) => a,
            Err(e) => return eprintln!("skipped, no AAC encoder: {e}"), // Windows N
        };
        let pcm: Vec<u8> = (0..48_000u32)
            .flat_map(|i| {
                let v = ((i as f32 * 0.06).sin() * 9000.0) as i16;
                [v, v].map(i16::to_le_bytes).concat()
            })
            .collect();
        let mut n = 0;
        let mut count = |p: &[u8]| {
            assert!(!p.is_empty() && p[0] != 0xff);
            n += 1;
        };
        for c in pcm.chunks(4100) {
            a.encode(&c[..c.len() & !3], &mut count).unwrap();
        }
        a.finish(&mut count).unwrap();
        assert!((46..=50).contains(&n), "{n}");
    }
}
