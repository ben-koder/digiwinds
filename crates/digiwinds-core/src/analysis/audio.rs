//! Minimal WAV / AIFF / AIFF-C reader for offline analysis. Mixes all channels down to mono.
//!
//! Supports 8/16/24/32-bit integer PCM and 32-bit float, which covers the University of Iowa
//! MIS files (16-bit AIFF), DAW exports, and our own renders.

#[derive(Debug, Clone, PartialEq)]
pub struct Audio {
    pub sample_rate: f32,
    pub samples: Vec<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Encoding {
    Int { bits: u16, big_endian: bool, unsigned_8: bool },
    Float32 { big_endian: bool },
}

pub fn read_audio(bytes: &[u8]) -> Result<Audio, String> {
    match bytes.get(..4) {
        Some(b"RIFF") => read_wav(bytes),
        Some(b"FORM") => read_aiff(bytes),
        _ => Err("not a WAV or AIFF file".into()),
    }
}

/// Iterates (id, body) over RIFF/IFF chunks; chunk bodies are padded to even length.
fn chunks(bytes: &[u8], big_endian: bool) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut pos = 12;
    std::iter::from_fn(move || {
        let header = bytes.get(pos..pos + 8)?;
        let size =
            header[4..8]
                .try_into()
                .ok()
                .map(|b| if big_endian { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) })? as usize;
        let start = pos + 8;
        let body = bytes.get(start..(start + size).min(bytes.len()))?;
        pos = start + size + (size & 1);
        Some((&header[..4], body))
    })
}

fn read_wav(bytes: &[u8]) -> Result<Audio, String> {
    if bytes.get(8..12) != Some(b"WAVE") {
        return Err("RIFF file is not WAVE".into());
    }
    let (mut format, mut data) = (None, None);
    for (id, body) in chunks(bytes, false) {
        match id {
            b"fmt " if body.len() >= 16 => {
                let u16_at = |i: usize| u16::from_le_bytes([body[i], body[i + 1]]);
                let mut tag = u16_at(0);
                if tag == 0xfffe && body.len() >= 26 {
                    tag = u16_at(24);
                }
                let channels = u16_at(2);
                let rate = u32::from_le_bytes(body[4..8].try_into().unwrap());
                let bits = u16_at(14);
                let encoding = match (tag, bits) {
                    (1, 8 | 16 | 24 | 32) => Encoding::Int { bits, big_endian: false, unsigned_8: true },
                    (3, 32) => Encoding::Float32 { big_endian: false },
                    _ => return Err(format!("unsupported WAV format {tag} with {bits} bits")),
                };
                format = Some((channels, rate as f32, encoding));
            }
            b"data" => data = Some(body),
            _ => {}
        }
    }
    let (channels, rate, encoding) = format.ok_or("WAV has no fmt chunk")?;
    decode(data.ok_or("WAV has no data chunk")?, channels, rate, encoding)
}

fn read_aiff(bytes: &[u8]) -> Result<Audio, String> {
    let compressed = match bytes.get(8..12) {
        Some(b"AIFF") => false,
        Some(b"AIFC") => true,
        _ => return Err("FORM file is not AIFF".into()),
    };
    let (mut format, mut data) = (None, None);
    for (id, body) in chunks(bytes, true) {
        match id {
            b"COMM" if body.len() >= 18 => {
                let channels = u16::from_be_bytes([body[0], body[1]]);
                let bits = u16::from_be_bytes([body[6], body[7]]);
                let rate = extended_to_f64(body[8..18].try_into().unwrap()) as f32;
                let kind = if compressed { body.get(18..22).unwrap_or(b"NONE") } else { b"NONE" };
                let encoding = match (kind, bits) {
                    (b"NONE", 8 | 16 | 24 | 32) => Encoding::Int { bits, big_endian: true, unsigned_8: false },
                    (b"sowt", 16 | 24 | 32) => Encoding::Int { bits, big_endian: false, unsigned_8: false },
                    (b"fl32" | b"FL32", _) => Encoding::Float32 { big_endian: true },
                    _ => return Err(format!("unsupported AIFF compression {}", String::from_utf8_lossy(kind))),
                };
                format = Some((channels, rate, encoding));
            }
            b"SSND" if body.len() >= 8 => {
                let offset = u32::from_be_bytes(body[0..4].try_into().unwrap()) as usize;
                data = body.get(8 + offset..);
            }
            _ => {}
        }
    }
    let (channels, rate, encoding) = format.ok_or("AIFF has no COMM chunk")?;
    decode(data.ok_or("AIFF has no SSND chunk")?, channels, rate, encoding)
}

/// IEEE 754 80-bit extended (AIFF sample rate).
fn extended_to_f64(b: [u8; 10]) -> f64 {
    let exponent = (((b[0] & 0x7f) as i32) << 8 | b[1] as i32) - 16383;
    let mantissa = u64::from_be_bytes(b[2..10].try_into().unwrap()) as f64;
    let value = mantissa * 2f64.powi(exponent - 63);
    if b[0] & 0x80 != 0 {
        -value
    } else {
        value
    }
}

fn decode(data: &[u8], channels: u16, sample_rate: f32, encoding: Encoding) -> Result<Audio, String> {
    let channels = channels.max(1) as usize;
    if !(sample_rate.is_finite() && sample_rate > 0.0) {
        return Err("invalid sample rate".into());
    }
    let width = match encoding {
        Encoding::Int { bits, .. } => bits as usize / 8,
        Encoding::Float32 { .. } => 4,
    };
    let sample = |s: &[u8]| -> f32 {
        match encoding {
            Encoding::Float32 { big_endian } => {
                let b = s.try_into().unwrap();
                if big_endian {
                    f32::from_be_bytes(b)
                } else {
                    f32::from_le_bytes(b)
                }
            }
            Encoding::Int { bits: 8, unsigned_8, .. } => {
                if unsigned_8 {
                    (s[0] as f32 - 128.0) / 128.0
                } else {
                    s[0] as i8 as f32 / 128.0
                }
            }
            Encoding::Int { bits, big_endian, .. } => {
                let mut v: i32 = 0;
                for i in 0..width {
                    let byte = if big_endian { s[i] } else { s[width - 1 - i] };
                    v = v << 8 | byte as i32;
                }
                let shift = 32 - bits as i32;
                ((v << shift) >> shift) as f32 / (1u64 << (bits - 1)) as f32
            }
        }
    };
    let frame = width * channels;
    let samples =
        data.chunks_exact(frame).map(|f| f.chunks_exact(width).map(sample).sum::<f32>() / channels as f32).collect();
    Ok(Audio { sample_rate, samples })
}

/// WAV/AIFF directly; anything else (Philharmonia MP3s) through ffmpeg as mono float at 44.1 kHz.
pub fn load_file(file: &str) -> Result<Audio, String> {
    let lower = file.to_lowercase();
    if [".wav", ".aif", ".aiff", ".aifc"].iter().any(|ext| lower.ends_with(ext)) {
        let bytes = std::fs::read(file).map_err(|e| format!("{file}: {e}"))?;
        return read_audio(&bytes).map_err(|e| format!("{file}: {e}"));
    }
    let out = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-i", file, "-f", "f32le", "-ac", "1", "-ar", "44100", "-"])
        .output()
        .map_err(|e| format!("{file}: ffmpeg is needed for compressed audio ({e})"))?;
    if !out.status.success() {
        return Err(format!("{file}: ffmpeg: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let samples = out.stdout.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
    Ok(Audio { sample_rate: 44_100.0, samples })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extended(rate: f64) -> [u8; 10] {
        let exponent = rate.log2().floor() as i32;
        let mantissa = (rate / 2f64.powi(exponent - 63)) as u64;
        let mut b = [0u8; 10];
        b[..2].copy_from_slice(&((exponent + 16383) as u16).to_be_bytes());
        b[2..].copy_from_slice(&mantissa.to_be_bytes());
        b
    }

    fn aiff_16_stereo(frames: &[(i16, i16)], rate: f64) -> Vec<u8> {
        let mut comm = Vec::new();
        comm.extend_from_slice(&2u16.to_be_bytes());
        comm.extend_from_slice(&(frames.len() as u32).to_be_bytes());
        comm.extend_from_slice(&16u16.to_be_bytes());
        comm.extend_from_slice(&extended(rate));
        let mut ssnd = vec![0u8; 8];
        for (l, r) in frames {
            ssnd.extend_from_slice(&l.to_be_bytes());
            ssnd.extend_from_slice(&r.to_be_bytes());
        }
        let mut body = b"AIFF".to_vec();
        for (id, chunk) in [(b"COMM", comm), (b"SSND", ssnd)] {
            body.extend_from_slice(id);
            body.extend_from_slice(&(chunk.len() as u32).to_be_bytes());
            body.extend_from_slice(&chunk);
        }
        let mut out = b"FORM".to_vec();
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(&body);
        out
    }

    fn wav(format: u16, bits: u16, data: &[u8]) -> Vec<u8> {
        let mut out = b"RIFF".to_vec();
        out.extend_from_slice(&((36 + data.len()) as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&format.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&48_000u32.to_le_bytes());
        out.extend_from_slice(&(48_000 * bits as u32 / 8).to_le_bytes());
        out.extend_from_slice(&(bits / 8).to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    #[test]
    fn aiff_16_bit_stereo_mixes_down_and_reads_rate() {
        let audio = read_audio(&aiff_16_stereo(&[(16384, 0), (-32768, -32768)], 44_100.0)).unwrap();
        assert_eq!(audio.sample_rate, 44_100.0);
        assert_eq!(audio.samples, vec![0.25, -1.0]);
    }

    #[test]
    fn wav_pcm_24_and_float() {
        let pcm = wav(1, 24, &[0x00, 0x00, 0x40, 0x00, 0x00, 0xc0]);
        assert_eq!(read_audio(&pcm).unwrap().samples, vec![0.5, -0.5]);
        let float = wav(3, 32, &[0.25f32.to_le_bytes(), (-1.0f32).to_le_bytes()].concat());
        let audio = read_audio(&float).unwrap();
        assert_eq!((audio.sample_rate, audio.samples), (48_000.0, vec![0.25, -1.0]));
    }

    #[test]
    fn rejects_other_files() {
        assert!(read_audio(b"OggS....").is_err());
        assert!(read_audio(&wav(2, 16, &[0, 0])).is_err());
    }
}
