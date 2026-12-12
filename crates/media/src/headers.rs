//! Audio stream parameters read from the file headers alone, for builds without symphonia (the
//! web engine, whose host plays the audio): WAV, AIFF, CAF, FLAC, MP3 and ADTS.

use crate::Container;

/// What [`read`] learns: symphonia-style codec short name, sample rate, channels, frame count.
pub(crate) type Params = (String, u32, u16, Option<u64>);

/// Most bytes skipped while looking for the next MP3 or ADTS frame before the scan stops.
const MAX_RESYNC: usize = 64 * 1024;

pub(crate) fn read(b: &[u8], c: Container) -> Option<Params> {
    match c {
        Container::Wav => wav(b),
        Container::Aiff => aiff(b),
        Container::Caf => caf(b),
        Container::Flac => flac(b),
        Container::Mp3 => mp3(skip_id3(b)),
        Container::Adts => adts(skip_id3(b)),
        _ => None,
    }
}

fn u16le(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}
fn u32le(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
fn u64le(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?))
}
fn u16be(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}
fn u32be(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
fn u64be(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

fn skip_id3(mut b: &[u8]) -> &[u8] {
    while b.starts_with(b"ID3") {
        let size = b.get(6..10).map(|s| s.iter().fold(0usize, |a, &x| (a << 7) | (x & 0x7f) as usize)).unwrap_or(0);
        b = b.get(10 + size..).unwrap_or(&[]);
    }
    b
}

fn wav(b: &[u8]) -> Option<Params> {
    let mut fmt: Option<&[u8]> = None;
    let (mut data, mut ds64) = (None, None);
    let mut at = 12usize;
    while let (Some(id), Some(size)) = (b.get(at..at + 4), u32le(b, at + 4)) {
        let body = at + 8;
        let end = body.saturating_add(size as usize).min(b.len());
        match id {
            b"fmt " => fmt = b.get(body..end),
            b"ds64" => ds64 = u64le(b, body + 8),
            b"data" => {
                data = Some(if size == u32::MAX { ds64.unwrap_or((b.len() - body) as u64) } else { u64::from(size) });
                break;
            }
            _ => {}
        }
        at = body.saturating_add(size as usize).saturating_add(size as usize & 1);
    }
    let f = fmt?;
    let mut tag = u16le(f, 0)?;
    let (channels, rate, align, bits) = (u16le(f, 2)?, u32le(f, 4)?, u16le(f, 12)?, u16le(f, 14)?);
    if tag == 0xFFFE {
        tag = u16le(f, 24)?;
    }
    let (name, frames_per_block) = match tag {
        1 => (format!("pcm_{}{bits}le", if bits == 8 { "u" } else { "s" }), 1),
        3 => (format!("pcm_f{bits}le"), 1),
        6 => ("pcm_alaw".into(), 1),
        7 => ("pcm_mulaw".into(), 1),
        2 => ("adpcm_ms".into(), u64::from(u16le(f, 18)?)),
        0x11 => ("adpcm_ima_wav".into(), u64::from(u16le(f, 18)?)),
        _ => return None,
    };
    let frames = data.filter(|_| align > 0).map(|d| d / u64::from(align) * frames_per_block);
    Some((name, rate, channels, frames))
}

/// An 80-bit IEEE 754 extended float (AIFF's sample rate), rounded to an integer.
fn extended(b: &[u8]) -> Option<u32> {
    let exp = i32::from(u16::from_be_bytes(b.get(0..2)?.try_into().ok()?) & 0x7FFF);
    let mant = u64::from_be_bytes(b.get(2..10)?.try_into().ok()?);
    if exp == 0 || mant == 0 {
        return Some(0);
    }
    let shift = exp - 16383 - 63;
    let v = if shift >= 0 { (mant as f64) * 2f64.powi(shift) } else { (mant as f64) / 2f64.powi(-shift) };
    (v.is_finite() && v < f64::from(u32::MAX)).then(|| v.round() as u32)
}

fn aiff(b: &[u8]) -> Option<Params> {
    let aifc = b.get(8..12)? == b"AIFC";
    let mut at = 12usize;
    while let (Some(id), Some(size)) = (b.get(at..at + 4), u32be(b, at + 4)) {
        let body = at + 8;
        if id == b"COMM" {
            let (channels, frames, bits) = (u16be(b, body)?, u32be(b, body + 2)?, u16be(b, body + 6)?);
            let rate = extended(b.get(body + 8..body + 18)?)?;
            let name = match if aifc { b.get(body + 18..body + 22)? } else { b"NONE" } {
                b"NONE" | b"twos" => format!("pcm_s{bits}be"),
                b"sowt" => format!("pcm_s{bits}le"),
                b"fl32" | b"FL32" => "pcm_f32be".into(),
                b"fl64" | b"FL64" => "pcm_f64be".into(),
                b"alaw" | b"ALAW" => "pcm_alaw".into(),
                b"ulaw" | b"ULAW" => "pcm_mulaw".into(),
                _ => return None,
            };
            return Some((name, rate, channels, Some(u64::from(frames))));
        }
        at = body.saturating_add(size as usize).saturating_add(size as usize & 1);
    }
    None
}

fn caf(b: &[u8]) -> Option<Params> {
    let mut desc: Option<(String, u32, u16, u32, u32)> = None;
    let (mut valid, mut data) = (None, None);
    let mut at = 8usize;
    while let (Some(id), Some(size)) = (b.get(at..at + 4), u64be(b, at + 4)) {
        let body = at + 12;
        match id {
            b"desc" => {
                let rate = f64::from_bits(u64be(b, body)?);
                let format = b.get(body + 8..body + 12)?;
                let (bpp, fpp, ch) = (u32be(b, body + 16)?, u32be(b, body + 20)?, u32be(b, body + 24)?);
                let bits = u32be(b, body + 28)?;
                let le = u32be(b, body + 12)? & 2 != 0;
                let name = match format {
                    b"lpcm" => format!("pcm_{}{bits}{}", if u32be(b, body + 12)? & 1 != 0 { "f" } else { "s" }, if le { "le" } else { "be" }),
                    b"alac" => "alac".into(),
                    b"aac " => "aac".into(),
                    b"alaw" => "pcm_alaw".into(),
                    b"ulaw" => "pcm_mulaw".into(),
                    _ => return None,
                };
                let rate = if rate.is_finite() && rate > 0.0 && rate < f64::from(u32::MAX) { rate.round() as u32 } else { 0 };
                desc = Some((name, rate, u16::try_from(ch).ok()?, bpp, fpp));
            }
            b"pakt" => valid = u64be(b, body + 8),
            b"data" => data = Some(if size == u64::MAX { (b.len() - body) as u64 } else { size }.saturating_sub(4)),
            _ => {}
        }
        if size == u64::MAX {
            break;
        }
        at = body.checked_add(usize::try_from(size).ok()?)?;
    }
    let (name, rate, channels, bpp, fpp) = desc?;
    let frames = valid.or_else(|| data.filter(|_| bpp > 0).map(|d| d / u64::from(bpp) * u64::from(fpp)));
    Some((name, rate, channels, frames))
}

fn flac(b: &[u8]) -> Option<Params> {
    // STREAMINFO is the first metadata block: 4 bytes of header, then 10 bytes before the packed fields.
    if b.get(4)? & 0x7F != 0 {
        return None;
    }
    let p = u64be(b, 18)?;
    let rate = (p >> 44) as u32;
    let channels = ((p >> 41) & 7) as u16 + 1;
    let total = p & 0xF_FFFF_FFFF;
    Some(("flac".into(), rate, channels, (total > 0).then_some(total)))
}

/// An MPEG audio frame header: (layer 1..=3, MPEG-1, rate, channels, samples, frame length).
fn mpeg_frame(h: &[u8]) -> Option<(u8, bool, u32, u16, u32, usize)> {
    if h.len() < 4 || h[0] != 0xFF || h[1] & 0xE0 != 0xE0 {
        return None;
    }
    let version = (h[1] >> 3) & 3;
    let layer = match (h[1] >> 1) & 3 {
        1 => 3u8,
        2 => 2,
        3 => 1,
        _ => return None,
    };
    let rate = [44_100u32, 48_000, 32_000].get(usize::from((h[2] >> 2) & 3)).copied()?;
    let rate = match version {
        3 => rate,
        2 => rate / 2,
        0 => rate / 4,
        _ => return None,
    };
    let v1 = version == 3;
    const KBPS: [[u16; 15]; 5] = [
        [0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448],
        [0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384],
        [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320],
        [0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256],
        [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
    ];
    let row = match (v1, layer) {
        (true, l) => usize::from(l - 1),
        (false, 1) => 3,
        (false, _) => 4,
    };
    let kbps = u32::from(*KBPS[row].get(usize::from(h[2] >> 4))?);
    if kbps == 0 {
        return None;
    }
    let pad = u32::from((h[2] >> 1) & 1);
    let channels = if h[3] >> 6 == 3 { 1 } else { 2 };
    let (samples, len) = match layer {
        1 => (384, (12 * kbps * 1000 / rate + pad) * 4),
        2 => (1152, 144 * kbps * 1000 / rate + pad),
        _ if v1 => (1152, 144 * kbps * 1000 / rate + pad),
        _ => (576, 72 * kbps * 1000 / rate + pad),
    };
    Some((layer, v1, rate, channels, samples, len as usize))
}

fn mp3(b: &[u8]) -> Option<Params> {
    // The first frame header followed by another one (or by the end), so stray sync bits are skipped.
    let starts_run = |i: usize| match mpeg_frame(&b[i..]) {
        Some(f) => b.get(i + f.5..).is_none_or(|rest| rest.is_empty() || mpeg_frame(rest).is_some()),
        None => false,
    };
    let start = (0..b.len().min(MAX_RESYNC)).find(|&i| starts_run(i))?;
    let (layer, v1, rate, channels, samples, len) = mpeg_frame(&b[start..])?;
    let name = format!("mp{layer}");
    // A Xing / Info header in the first frame states the frame count.
    let side = match (v1, channels) {
        (true, 1) | (false, 2) => 17,
        (true, _) => 32,
        (false, _) => 9,
    };
    let x = start + 4 + side;
    if matches!(b.get(x..x + 4), Some(b"Xing" | b"Info")) && u32be(b, x + 4)? & 1 != 0 {
        return Some((name, rate, channels, Some(u64::from(u32be(b, x + 8)?) * u64::from(samples))));
    }
    let (mut at, mut frames, mut skipped) = (start + len, 1u64, 0usize);
    while at + 4 <= b.len() && skipped < MAX_RESYNC {
        match mpeg_frame(&b[at..]) {
            Some(f) if f.0 == layer && f.2 == rate => {
                frames += 1;
                at += f.5;
            }
            _ => {
                at += 1;
                skipped += 1;
            }
        }
    }
    Some((name, rate, channels, Some(frames * u64::from(samples))))
}

fn adts(b: &[u8]) -> Option<Params> {
    const RATES: [u32; 13] = [96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000, 7_350];
    let frame = |h: &[u8]| -> Option<(u32, u16, u64, usize)> {
        if h.len() < 7 || h[0] != 0xFF || h[1] & 0xF6 != 0xF0 {
            return None;
        }
        let rate = *RATES.get(usize::from((h[2] >> 2) & 0xF))?;
        let channels = u16::from(((h[2] & 1) << 2) | (h[3] >> 6));
        let len = (usize::from(h[3] & 3) << 11) | (usize::from(h[4]) << 3) | usize::from(h[5] >> 5);
        (len >= 7).then_some((rate, channels, 1024 * (u64::from(h[6] & 3) + 1), len))
    };
    let (rate, channels, _, _) = frame(b)?;
    let (mut at, mut samples, mut skipped) = (0usize, 0u64, 0usize);
    while at + 7 <= b.len() && skipped < MAX_RESYNC {
        match frame(&b[at..]) {
            Some(f) if f.0 == rate => {
                samples += f.2;
                at += f.3;
            }
            _ => {
                at += 1;
                skipped += 1;
            }
        }
    }
    Some(("aac".into(), rate, channels, Some(samples)))
}

#[cfg(all(test, feature = "symphonia"))]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn wav_bytes(tag: u16, bits: u16, channels: u16, frames: u32, extensible: bool) -> Vec<u8> {
        let align = channels * bits / 8;
        let fmt_len: u32 = if extensible { 40 } else { 16 };
        let data = frames * u32::from(align);
        let mut v = b"RIFF".to_vec();
        v.extend((4 + 8 + fmt_len + 8 + data).to_le_bytes());
        v.extend(b"WAVEfmt ");
        v.extend(fmt_len.to_le_bytes());
        v.extend((if extensible { 0xFFFEu16 } else { tag }).to_le_bytes());
        v.extend(channels.to_le_bytes());
        v.extend(22_050u32.to_le_bytes());
        v.extend((22_050 * u32::from(align)).to_le_bytes());
        v.extend(align.to_le_bytes());
        v.extend(bits.to_le_bytes());
        if extensible {
            v.extend(22u16.to_le_bytes());
            v.extend(bits.to_le_bytes());
            v.extend(3u32.to_le_bytes());
            v.extend(tag.to_le_bytes());
            v.extend([0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71]);
        }
        v.extend(b"data");
        v.extend(data.to_le_bytes());
        v.resize(v.len() + data as usize, 0);
        v
    }

    fn aiff_bytes(compression: Option<&[u8; 4]>) -> Vec<u8> {
        let frames = 4410u32;
        let data = frames * 4;
        let comm_len: u32 = if compression.is_some() { 24 } else { 18 };
        let mut comm = 2u16.to_be_bytes().to_vec();
        comm.extend(frames.to_be_bytes());
        comm.extend(16u16.to_be_bytes());
        comm.extend([0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]);
        if let Some(c) = compression {
            comm.extend(c);
            comm.extend([0, 0]);
        }
        let mut v = b"FORM".to_vec();
        v.extend((4 + 8 + comm_len + 8 + 8 + data).to_be_bytes());
        v.extend(if compression.is_some() { b"AIFC" } else { b"AIFF" });
        v.extend(b"COMM");
        v.extend(comm_len.to_be_bytes());
        v.extend(comm);
        v.extend(b"SSND");
        v.extend((8 + data).to_be_bytes());
        v.resize(v.len() + 8 + data as usize, 0);
        v
    }

    fn caf_bytes() -> Vec<u8> {
        let frames = 2205u64;
        let mut v = b"caff".to_vec();
        v.extend([0, 1, 0, 0]);
        v.extend(b"desc");
        v.extend(32u64.to_be_bytes());
        v.extend(44_100f64.to_bits().to_be_bytes());
        v.extend(b"lpcm");
        v.extend(2u32.to_be_bytes());
        v.extend(4u32.to_be_bytes());
        v.extend(1u32.to_be_bytes());
        v.extend(2u32.to_be_bytes());
        v.extend(16u32.to_be_bytes());
        v.extend(b"data");
        v.extend((4 + frames * 4).to_be_bytes());
        v.resize(v.len() + 4 + frames as usize * 4, 0);
        v
    }

    fn label(name: &str) -> &str {
        if name.starts_with("pcm") {
            "pcm"
        } else if name.starts_with("adpcm") {
            "adpcm"
        } else {
            name
        }
    }

    /// The header reader agrees with symphonia on codec, rate, channels and length (within 60 ms).
    #[test]
    fn agrees_with_symphonia() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let mut files: Vec<(String, Vec<u8>)> =
            ["tone.mp3", "tone.flac", "tone.aac"].iter().map(|n| (n.to_string(), std::fs::read(dir.join(n)).expect(n))).collect();
        files.push(("wav s16".into(), wav_bytes(1, 16, 2, 22_050, false)));
        files.push(("wav u8 mono".into(), wav_bytes(1, 8, 1, 11_025, false)));
        files.push(("wav f32".into(), wav_bytes(3, 32, 2, 5_000, false)));
        files.push(("wav extensible".into(), wav_bytes(1, 24, 2, 7_000, true)));
        files.push(("aiff".into(), aiff_bytes(None)));
        files.push(("aifc sowt".into(), aiff_bytes(Some(b"sowt"))));
        files.push(("caf".into(), caf_bytes()));
        for (name, b) in files {
            let c = Container::sniff(&b);
            let b = Arc::new(b);
            let (sn, sr, sc, sf) = crate::audio::probe_symphonia(&b, c.name()).unwrap_or_else(|| panic!("{name}: symphonia"));
            let ms_of = |f: u64| f * 1000 / u64::from(sr);
            let sms = sf.map(ms_of).or_else(|| crate::audio::demux_duration_ms(&b, c.name())).unwrap_or(0);
            let (hn, hr, hc, hf) = read(&b, c).unwrap_or_else(|| panic!("{name}: header reader"));
            assert_eq!((label(&hn), hr, hc), (label(&sn), sr, sc), "{name}");
            let hms = hf.map(ms_of).unwrap_or(0);
            assert!(hms.abs_diff(sms) <= 60, "{name}: {hms} ms here, {sms} ms from symphonia");
        }
    }
}
