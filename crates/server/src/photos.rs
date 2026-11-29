//! Photos are stored the way people see them, without what they don't see
//! (like Discord): uploaded JPEG and PNG pictures lose their EXIF and other
//! metadata (above all GPS location, camera serial numbers, editing history
//! and embedded thumbnails), JPEGs are turned upright from their EXIF
//! orientation, and very large JPEGs are re-encoded at high quality only when
//! that makes them at least 30% smaller. Pixel sizes never change (no
//! downscaling) and colour profiles (ICC) are kept.
//!
//! - GIFs, animated WebP/PNG, WebP and anything else: untouched.
//! - Metadata is removed byte by byte (JPEG APPn/COM segments, PNG text and
//!   eXIf chunks): nothing is decoded, so it's quick and loses nothing.
//! - Decoding and re-encoding (only for a sideways photo or a JPEG over
//!   2 MB) runs one at a time in a blocking task with a time limit; on any
//!   failure or timeout the metadata-free copy is kept (a sideways photo
//!   then keeps just its orientation tag, so it still shows upright).
//! - It happens before the file is saved, scanned by the image detector or
//!   hashed, so what is stored (and reported, as evidence) is this copy.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

/// JPEGs bigger than this (after removing metadata) are tried at quality 90.
pub const REENCODE_OVER: usize = 2 * 1024 * 1024;
/// Re-encoded only when the new file is at most this share of the old (30% smaller).
const KEEP_IF_AT_MOST: f64 = 0.70;
/// Quality for very large photos (only kept when 30% smaller).
const QUALITY_LARGE: u8 = 90;
/// Quality when a photo has to be turned upright (one high-quality pass).
const QUALITY_ROTATE: u8 = 92;
/// Bigger pictures are never decoded (memory on a small server).
const MAX_PIXELS: u64 = 40_000_000;
/// How long decoding and re-encoding may take before the quick copy is used.
const HEAVY_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a photo waits for the one re-encoding slot.
const SLOT_WAIT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outcome {
    pub data: Vec<u8>,
    /// Metadata segments or chunks were removed.
    pub stripped: bool,
    /// It carried a GPS location.
    pub had_gps: bool,
    /// Turned upright from its EXIF orientation.
    pub rotated: bool,
    /// Re-encoded because that made it at least 30% smaller.
    pub reencoded: bool,
}

// ---------- numbers for Server status ----------

pub struct Stats {
    pub photos: AtomicU64,
    pub bytes_before: AtomicU64,
    pub bytes_after: AtomicU64,
    pub gps_removed: AtomicU64,
    pub rotated: AtomicU64,
    pub reencoded: AtomicU64,
    pub kept_original: AtomicU64,
}

pub static STATS: Stats = Stats {
    photos: AtomicU64::new(0),
    bytes_before: AtomicU64::new(0),
    bytes_after: AtomicU64::new(0),
    gps_removed: AtomicU64::new(0),
    rotated: AtomicU64::new(0),
    reencoded: AtomicU64::new(0),
    kept_original: AtomicU64::new(0),
};

pub fn stats_json() -> serde_json::Value {
    let n = |a: &AtomicU64| a.load(Ordering::Relaxed);
    serde_json::json!({
        "photos": n(&STATS.photos),
        "bytes_before": n(&STATS.bytes_before),
        "bytes_after": n(&STATS.bytes_after),
        "gps_removed": n(&STATS.gps_removed),
        "rotated": n(&STATS.rotated),
        "reencoded": n(&STATS.reencoded),
        "kept_original": n(&STATS.kept_original),
    })
}

fn heavy_slot() -> &'static tokio::sync::Semaphore {
    static S: OnceLock<tokio::sync::Semaphore> = OnceLock::new();
    S.get_or_init(|| tokio::sync::Semaphore::new(1))
}

/// The copy of an uploaded file to store: the cleaned photo, or the same
/// bytes for anything that isn't a still JPEG or PNG (or on any failure).
pub async fn prepare(data: axum::body::Bytes) -> axum::body::Bytes {
    if !(is_jpeg(&data) || is_still_png(&data)) {
        return data;
    }
    let before = data.len();
    let input = data.clone();
    let quick = tokio::task::spawn_blocking(move || clean(&input))
        .await
        .ok()
        .flatten();
    let Some(quick) = quick else {
        STATS.kept_original.fetch_add(1, Ordering::Relaxed);
        return data;
    };
    let mut outcome = quick.outcome.clone();
    if quick.wants_heavy() {
        // One at a time; a long queue (a burst of big photos) keeps the
        // quick copy rather than holding the upload up.
        match tokio::time::timeout(SLOT_WAIT, heavy_slot().acquire()).await {
            Ok(Ok(_slot)) => {
                let q = quick.clone();
                let job = tokio::task::spawn_blocking(move || heavy(&q));
                match tokio::time::timeout(HEAVY_TIMEOUT, job).await {
                    Ok(Ok(Some(better))) => outcome = better,
                    Ok(_) => {}
                    Err(_) => tracing::warn!(
                        bytes = before,
                        "photo re-encode took too long; kept the quick copy"
                    ),
                }
            }
            _ => tracing::info!(
                bytes = before,
                "busy re-encoding other photos; kept the quick copy"
            ),
        }
    }
    STATS.photos.fetch_add(1, Ordering::Relaxed);
    STATS
        .bytes_before
        .fetch_add(before as u64, Ordering::Relaxed);
    STATS
        .bytes_after
        .fetch_add(outcome.data.len() as u64, Ordering::Relaxed);
    if outcome.had_gps {
        STATS.gps_removed.fetch_add(1, Ordering::Relaxed);
    }
    if outcome.rotated {
        STATS.rotated.fetch_add(1, Ordering::Relaxed);
    }
    if outcome.reencoded {
        STATS.reencoded.fetch_add(1, Ordering::Relaxed);
    }
    if outcome.stripped || outcome.rotated || outcome.reencoded {
        tracing::info!(
            before,
            after = outcome.data.len(),
            gps = outcome.had_gps,
            rotated = outcome.rotated,
            reencoded = outcome.reencoded,
            "photo cleaned"
        );
    }
    if outcome.data.is_empty() {
        return data;
    }
    axum::body::Bytes::from(outcome.data)
}

/// Everything at once, without the time limit (tests and tools).
#[allow(dead_code)]
pub fn process(data: &[u8]) -> Outcome {
    let Some(quick) = clean(data) else {
        return Outcome {
            data: data.to_vec(),
            ..Default::default()
        };
    };
    if quick.wants_heavy() {
        if let Some(better) = heavy(&quick) {
            return better;
        }
    }
    quick.outcome
}

pub fn is_jpeg(d: &[u8]) -> bool {
    d.len() > 4 && d[0] == 0xFF && d[1] == 0xD8 && d[2] == 0xFF
}

const PNG_SIG: &[u8] = b"\x89PNG\r\n\x1a\n";

pub fn is_still_png(d: &[u8]) -> bool {
    d.starts_with(PNG_SIG) && !crate::media::is_animated(d)
}

// ---------- the quick pass ----------

#[derive(Clone)]
struct Quick {
    /// The metadata-free file (with a one-tag EXIF when it's sideways).
    outcome: Outcome,
    /// JPEG only: the metadata-free file without any EXIF, for decoding.
    bare: Vec<u8>,
    orientation: u16,
    jpeg: Option<JpegInfo>,
}

impl Quick {
    fn wants_heavy(&self) -> bool {
        let Some(info) = &self.jpeg else {
            return false;
        };
        info.can_reencode()
            && ((2..=8).contains(&self.orientation) || self.bare.len() > REENCODE_OVER)
    }
}

#[derive(Clone, Debug, Default)]
struct JpegInfo {
    sof: u8,
    components: u8,
    sampling: (u8, u8),
    width: u16,
    height: u16,
    icc: Vec<u8>,
    adobe: bool,
}

impl JpegInfo {
    fn can_reencode(&self) -> bool {
        matches!(self.sof, 0xC0..=0xC2)
            && (self.components == 1 || (self.components == 3 && !self.adobe))
            && (self.width as u64) * (self.height as u64) <= MAX_PIXELS
            && self.width > 0
            && self.height > 0
    }
}

fn clean(data: &[u8]) -> Option<Quick> {
    if is_jpeg(data) {
        clean_jpeg(data)
    } else if is_still_png(data) {
        clean_png(data)
    } else {
        None
    }
}

fn be16(d: &[u8], i: usize) -> Option<usize> {
    Some(((*d.get(i)? as usize) << 8) | *d.get(i + 1)? as usize)
}

/// Removes metadata from a JPEG: every APPn segment except JFIF (APP0),
/// colour profiles (APP2 ICC_PROFILE) and Adobe's colour transform (APP14),
/// and comments; anything after the end of the picture goes too (e.g. a
/// phone's HDR gain map, whose pointers were in the removed metadata).
/// None when it can't be read (then the file is stored as it came).
fn clean_jpeg(d: &[u8]) -> Option<Quick> {
    let mut kept: Vec<&[u8]> = vec![&d[..2]];
    let mut info = JpegInfo::default();
    let mut orientation = 1u16;
    let mut had_gps = false;
    let mut stripped = false;
    let mut jfif_at: Option<usize> = None;
    let mut i = 2;
    let mut ended = false;
    while i + 1 < d.len() {
        if d[i] != 0xFF {
            return None;
        }
        // Fill bytes.
        while i + 1 < d.len() && d[i + 1] == 0xFF {
            i += 1;
        }
        let marker = *d.get(i + 1)?;
        let start = i;
        i += 2;
        match marker {
            0xD9 => {
                kept.push(&d[start..i]);
                ended = true;
                break;
            }
            0x01 | 0xD0..=0xD7 => {
                kept.push(&d[start..i]);
                continue;
            }
            _ => {}
        }
        let len = be16(d, i)?;
        if len < 2 || i + len > d.len() {
            return None;
        }
        let payload = &d[i + 2..i + len];
        let seg = &d[start..i + len];
        i += len;
        let keep = match marker {
            0xE0 => {
                let jfif = payload.starts_with(b"JFIF\0");
                if jfif && jfif_at.is_none() {
                    jfif_at = Some(kept.len());
                }
                jfif
            }
            0xE1 => {
                if let Some(tiff) = payload.strip_prefix(b"Exif\0\0") {
                    let (o, gps) = read_exif(tiff);
                    if orientation == 1 {
                        orientation = o;
                    }
                    had_gps |= gps;
                }
                false
            }
            0xE2 => {
                if let Some(chunk) = payload.strip_prefix(b"ICC_PROFILE\0") {
                    if chunk.len() > 2 {
                        info.icc.extend_from_slice(&chunk[2..]);
                    }
                    true
                } else {
                    false
                }
            }
            0xEE => {
                let adobe = payload.starts_with(b"Adobe");
                info.adobe |= adobe;
                adobe
            }
            0xE3..=0xED | 0xEF | 0xFE => false,
            0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => {
                if info.sof == 0 && payload.len() >= 6 {
                    info.sof = marker;
                    info.height = be16(payload, 1)? as u16;
                    info.width = be16(payload, 3)? as u16;
                    info.components = payload[5];
                    if let Some(&s) = payload.get(7) {
                        info.sampling = (s >> 4, s & 0x0F);
                    }
                }
                true
            }
            _ => true,
        };
        if keep {
            kept.push(seg);
        } else {
            stripped = true;
        }
        if marker == 0xDA {
            // Entropy-coded data up to the next real marker.
            let mut j = i;
            loop {
                if j + 1 >= d.len() {
                    return None;
                }
                if d[j] == 0xFF {
                    let n = d[j + 1];
                    if n == 0x00 || (0xD0..=0xD7).contains(&n) {
                        j += 2;
                        continue;
                    }
                    break;
                }
                j += 1;
            }
            kept.push(&d[i..j]);
            i = j;
        }
    }
    if !ended || info.sof == 0 {
        return None;
    }
    if i < d.len() {
        stripped = true; // trailing data after the picture
    }
    let bare: Vec<u8> = kept.concat();
    let sideways = (2..=8).contains(&orientation);
    let data = if sideways {
        // Keep just the orientation, so it still shows upright if it isn't
        // turned (the heavy pass replaces this).
        let mut app1 = vec![0xFF, 0xE1];
        let exif = orientation_exif(orientation, true);
        app1.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
        app1.extend_from_slice(&exif);
        let at = jfif_at.map(|n| n + 1).unwrap_or(1);
        let mut parts = kept.clone();
        parts.insert(at, &app1);
        parts.concat()
    } else {
        bare.clone()
    };
    Some(Quick {
        outcome: Outcome {
            data,
            stripped,
            had_gps,
            rotated: false,
            reencoded: false,
        },
        bare,
        orientation,
        jpeg: Some(info),
    })
}

/// (orientation, has a GPS block) from EXIF's TIFF data.
fn read_exif(t: &[u8]) -> (u16, bool) {
    let le = match t.get(..2) {
        Some(b"II") => true,
        Some(b"MM") => false,
        _ => return (1, false),
    };
    let u16_at = |i: usize| -> Option<u16> {
        let b = t.get(i..i + 2)?;
        Some(if le {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        })
    };
    let u32_at = |i: usize| -> Option<u32> {
        let b = t.get(i..i + 4)?;
        Some(if le {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        })
    };
    let Some(ifd) = u32_at(4) else {
        return (1, false);
    };
    let ifd = ifd as usize;
    let Some(count) = u16_at(ifd) else {
        return (1, false);
    };
    let mut orientation = 1;
    let mut gps = false;
    for n in 0..count.min(500) as usize {
        let e = ifd + 2 + n * 12;
        match u16_at(e) {
            Some(0x0112) => {
                if let Some(v) = u16_at(e + 8) {
                    if (1..=8).contains(&v) {
                        orientation = v;
                    }
                }
            }
            Some(0x8825) => gps = true,
            None => break,
            _ => {}
        }
    }
    (orientation, gps)
}

/// EXIF with only an orientation tag (`with_header`: the JPEG APP1 form,
/// starting "Exif\0\0"; PNG's eXIf chunk has no header).
fn orientation_exif(orientation: u16, with_header: bool) -> Vec<u8> {
    let mut v = Vec::new();
    if with_header {
        v.extend_from_slice(b"Exif\0\0");
    }
    v.extend_from_slice(b"MM\0\x2A\0\0\0\x08");
    v.extend_from_slice(&1u16.to_be_bytes());
    v.extend_from_slice(&0x0112u16.to_be_bytes());
    v.extend_from_slice(&3u16.to_be_bytes());
    v.extend_from_slice(&1u32.to_be_bytes());
    v.extend_from_slice(&orientation.to_be_bytes());
    v.extend_from_slice(&[0, 0]);
    v.extend_from_slice(&0u32.to_be_bytes());
    v
}

/// Removes a PNG's metadata that can say where and with what it was taken:
/// its eXIf chunk (kept as just the orientation when that isn't "upright"),
/// XMP and embedded EXIF/IPTC text chunks, and any text chunk mentioning GPS.
/// Other short text (e.g. "Software") stays; pixels and colour chunks are
/// untouched and nothing is recompressed.
fn clean_png(d: &[u8]) -> Option<Quick> {
    let mut out = Vec::with_capacity(d.len());
    out.extend_from_slice(PNG_SIG);
    let mut i = PNG_SIG.len();
    let mut stripped = false;
    let mut had_gps = false;
    let mut ended = false;
    while i + 8 <= d.len() {
        let len = u32::from_be_bytes(d[i..i + 4].try_into().ok()?) as usize;
        let end = i.checked_add(12)?.checked_add(len)?;
        if end > d.len() {
            return None;
        }
        let kind = &d[i + 4..i + 8];
        let body = &d[i + 8..i + 8 + len];
        match kind {
            b"tEXt" | b"zTXt" | b"iTXt" if text_has_metadata(body) => {
                if body.windows(3).any(|w| w == b"GPS")
                    || body.starts_with(b"Raw profile type exif")
                {
                    had_gps = true;
                }
                stripped = true;
            }
            b"eXIf" => {
                let (o, gps) = read_exif(body);
                had_gps |= gps;
                stripped = true;
                if o != 1 {
                    let exif = orientation_exif(o, false);
                    out.extend_from_slice(&(exif.len() as u32).to_be_bytes());
                    let mut crc = crc32fast::Hasher::new();
                    crc.update(b"eXIf");
                    crc.update(&exif);
                    out.extend_from_slice(b"eXIf");
                    out.extend_from_slice(&exif);
                    out.extend_from_slice(&crc.finalize().to_be_bytes());
                }
            }
            _ => out.extend_from_slice(&d[i..end]),
        }
        i = end;
        if kind == b"IEND" {
            ended = true;
            break;
        }
    }
    if !ended {
        return None;
    }
    if i < d.len() {
        stripped = true;
    }
    Some(Quick {
        outcome: Outcome {
            data: out,
            stripped,
            had_gps,
            ..Default::default()
        },
        bare: Vec::new(),
        orientation: 1,
        jpeg: None,
    })
}

/// A PNG text chunk that carries camera metadata (by its keyword, or GPS in
/// its text).
fn text_has_metadata(body: &[u8]) -> bool {
    let keyword_end = body
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(body.len())
        .min(79);
    let keyword = String::from_utf8_lossy(&body[..keyword_end]).to_ascii_lowercase();
    keyword == "xml:com.adobe.xmp"
        || keyword.starts_with("raw profile type")
        || keyword.contains("gps")
        || keyword.contains("location")
        || body.windows(3).any(|w| w == b"GPS")
}

// ---------- the heavy pass (JPEG only) ----------

fn heavy(q: &Quick) -> Option<Outcome> {
    let info = q.jpeg.as_ref()?;
    let sideways = (2..=8).contains(&q.orientation);
    let (pixels, w, h, channels) = decode(&q.bare, info)?;
    let (pixels, w, h) = orient(pixels, w, h, channels, q.orientation);
    let mut best = q.outcome.clone();
    if sideways {
        let upright = encode(&pixels, w, h, channels, info, QUALITY_ROTATE)?;
        best.data = upright;
        best.rotated = true;
    }
    if q.bare.len() > REENCODE_OVER {
        if let Some(small) = encode(&pixels, w, h, channels, info, QUALITY_LARGE) {
            if (small.len() as f64) <= q.bare.len() as f64 * KEEP_IF_AT_MOST
                && small.len() < best.data.len()
            {
                best.data = small;
                best.rotated = sideways;
                best.reencoded = true;
            }
        }
    }
    Some(best)
}

fn decode(data: &[u8], info: &JpegInfo) -> Option<(Vec<u8>, usize, usize, usize)> {
    use zune_core::colorspace::ColorSpace;
    use zune_core::options::DecoderOptions;
    let channels = if info.components == 1 { 1 } else { 3 };
    let opts = DecoderOptions::default()
        .set_max_width(1 << 16)
        .set_max_height(1 << 16)
        .jpeg_set_out_colorspace(if channels == 1 {
            ColorSpace::Luma
        } else {
            ColorSpace::RGB
        });
    let mut dec =
        zune_jpeg::JpegDecoder::new_with_options(zune_core::bytestream::ZCursor::new(data), opts);
    dec.decode_headers().ok()?;
    let (w, h) = {
        let i = dec.info()?;
        (i.width as usize, i.height as usize)
    };
    if (w as u64) * (h as u64) > MAX_PIXELS {
        return None;
    }
    let pixels = dec.decode().ok()?;
    if pixels.len() != w * h * channels {
        return None;
    }
    Some((pixels, w, h, channels))
}

fn encode(
    pixels: &[u8],
    w: usize,
    h: usize,
    channels: usize,
    info: &JpegInfo,
    quality: u8,
) -> Option<Vec<u8>> {
    use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
    let mut out = Vec::new();
    let mut enc = Encoder::new(&mut out, quality);
    // The same chroma subsampling as the original (none stays none).
    enc.set_sampling_factor(match info.sampling {
        (1, 1) => SamplingFactor::R_4_4_4,
        (2, 1) => SamplingFactor::R_4_2_2,
        (1, 2) => SamplingFactor::R_4_4_0,
        _ => SamplingFactor::R_4_2_0,
    });
    enc.set_optimized_huffman_tables(true);
    if !info.icc.is_empty() {
        enc.add_icc_profile(&info.icc).ok()?;
    }
    let colour = if channels == 1 {
        ColorType::Luma
    } else {
        ColorType::Rgb
    };
    enc.encode(
        pixels,
        u16::try_from(w).ok()?,
        u16::try_from(h).ok()?,
        colour,
    )
    .ok()?;
    Some(out)
}

/// Turns pixels upright for an EXIF orientation (2-8); (pixels, width, height).
fn orient(p: Vec<u8>, w: usize, h: usize, c: usize, o: u16) -> (Vec<u8>, usize, usize) {
    if !(2..=8).contains(&o) {
        return (p, w, h);
    }
    let swap = o >= 5;
    let (nw, nh) = if swap { (h, w) } else { (w, h) };
    let mut out = vec![0u8; p.len()];
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = match o {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (h - 1 - y, x),
                7 => (h - 1 - y, w - 1 - x),
                _ => (y, w - 1 - x), // 8
            };
            let s = (y * w + x) * c;
            let d = (dy * nw + dx) * c;
            out[d..d + c].copy_from_slice(&p[s..s + c]);
        }
    }
    (out, nw, nh)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real JPEG (w x h, a gradient) from the encoder, at `quality`.
    fn jpeg(w: u16, h: u16, quality: u8, noise: bool) -> Vec<u8> {
        let mut px = Vec::with_capacity(w as usize * h as usize * 3);
        let mut seed = 12345u32;
        for y in 0..h as u32 {
            for x in 0..w as u32 {
                let n = if noise {
                    seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
                    (seed >> 24) as u8
                } else {
                    0
                };
                px.extend_from_slice(&[
                    (x * 255 / w as u32) as u8 ^ n,
                    (y * 255 / h as u32) as u8,
                    128 ^ n,
                ]);
            }
        }
        let mut out = Vec::new();
        let mut enc = jpeg_encoder::Encoder::new(&mut out, quality);
        enc.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_2_0);
        enc.encode(&px, w, h, jpeg_encoder::ColorType::Rgb).unwrap();
        out
    }

    /// EXIF with an orientation and a GPS block (little-endian, like phones).
    fn exif_with_gps(orientation: u16) -> Vec<u8> {
        let mut t = b"II\x2A\0\x08\0\0\0".to_vec();
        t.extend_from_slice(&2u16.to_le_bytes());
        t.extend_from_slice(&0x0112u16.to_le_bytes());
        t.extend_from_slice(&3u16.to_le_bytes());
        t.extend_from_slice(&1u32.to_le_bytes());
        t.extend_from_slice(&orientation.to_le_bytes());
        t.extend_from_slice(&[0, 0]);
        t.extend_from_slice(&0x8825u16.to_le_bytes());
        t.extend_from_slice(&4u16.to_le_bytes());
        t.extend_from_slice(&1u32.to_le_bytes());
        t.extend_from_slice(&38u32.to_le_bytes());
        t.extend_from_slice(&0u32.to_le_bytes());
        // GPS IFD: latitude ref "S".
        t.extend_from_slice(&1u16.to_le_bytes());
        t.extend_from_slice(&1u16.to_le_bytes());
        t.extend_from_slice(&2u16.to_le_bytes());
        t.extend_from_slice(&2u32.to_le_bytes());
        t.extend_from_slice(b"S\0\0\0");
        t.extend_from_slice(&0u32.to_le_bytes());
        let mut seg = b"Exif\0\0".to_vec();
        seg.extend_from_slice(&t);
        seg.extend_from_slice(b"SECRET-SERIAL-1234");
        seg
    }

    fn with_segment(jpeg: &[u8], marker: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = jpeg[..2].to_vec();
        out.extend_from_slice(&[0xFF, marker]);
        out.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
        out.extend_from_slice(payload);
        out.extend_from_slice(&jpeg[2..]);
        out
    }

    fn dims(d: &[u8]) -> (usize, usize) {
        let mut dec = zune_jpeg::JpegDecoder::new(zune_core::bytestream::ZCursor::new(d));
        dec.decode_headers().unwrap();
        let i = dec.info().unwrap();
        (i.width as usize, i.height as usize)
    }

    fn contains(h: &[u8], n: &[u8]) -> bool {
        h.windows(n.len()).any(|w| w == n)
    }

    #[test]
    fn gps_and_serials_go_pixels_stay() {
        let base = jpeg(64, 48, 85, false);
        let tagged = with_segment(
            &with_segment(&base, 0xE1, &exif_with_gps(1)),
            0xFE,
            b"a comment",
        );
        let out = process(&tagged);
        assert!(out.stripped && out.had_gps && !out.rotated && !out.reencoded);
        assert!(
            !contains(&out.data, b"Exif")
                && !contains(&out.data, b"SECRET")
                && !contains(&out.data, b"a comment")
        );
        assert_eq!(dims(&out.data), (64, 48));
        // The picture data itself is byte-for-byte the same.
        assert_eq!(out.data.len(), base.len());
    }

    #[test]
    fn sideways_photos_are_turned_upright() {
        let base = jpeg(64, 32, 85, false);
        for o in [6u16, 8, 5, 7] {
            let out = process(&with_segment(&base, 0xE1, &exif_with_gps(o)));
            assert!(out.rotated && out.had_gps, "orientation {o}");
            assert_eq!(dims(&out.data), (32, 64), "orientation {o}");
            assert!(!contains(&out.data, b"Exif"));
        }
        let out = process(&with_segment(&base, 0xE1, &exif_with_gps(3)));
        assert!(out.rotated);
        assert_eq!(dims(&out.data), (64, 32));
    }

    #[test]
    fn orientation_maps_pixels() {
        // 2x1: A B
        let p = vec![1u8, 2];
        assert_eq!(orient(p.clone(), 2, 1, 1, 6), (vec![1, 2], 1, 2)); // A over B
        assert_eq!(orient(p.clone(), 2, 1, 1, 8), (vec![2, 1], 1, 2)); // B over A
        assert_eq!(orient(p.clone(), 2, 1, 1, 2), (vec![2, 1], 2, 1));
        assert_eq!(orient(p.clone(), 2, 1, 1, 3), (vec![2, 1], 2, 1));
        assert_eq!(orient(p, 2, 1, 1, 1), (vec![1, 2], 2, 1));
    }

    #[test]
    fn a_failed_turn_keeps_the_orientation_tag() {
        let base = jpeg(16, 16, 85, false);
        let q = clean(&with_segment(&base, 0xE1, &exif_with_gps(6))).unwrap();
        assert_eq!(q.orientation, 6);
        assert!(contains(&q.outcome.data, b"Exif") && !contains(&q.outcome.data, b"SECRET"));
        let (o, gps) = read_exif(
            &q.outcome.data[q
                .outcome
                .data
                .windows(6)
                .position(|w| w == b"Exif\0\0")
                .unwrap()
                + 6..],
        );
        assert_eq!((o, gps), (6, false));
    }

    #[test]
    fn big_jpegs_are_reencoded_only_when_much_smaller() {
        // Noisy at quality 100: far smaller at 90.
        let big = jpeg(1400, 1000, 100, true);
        assert!(big.len() > REENCODE_OVER, "{}", big.len());
        let out = process(&big);
        assert!(out.reencoded, "{} -> {}", big.len(), out.data.len());
        assert!((out.data.len() as f64) <= big.len() as f64 * KEEP_IF_AT_MOST);
        assert_eq!(dims(&out.data), (1400, 1000));
        // Already at quality 85: re-encoding at 90 wouldn't save 30%, so it stays.
        let modest = jpeg(1900, 1400, 88, true);
        if modest.len() > REENCODE_OVER {
            let out = process(&modest);
            assert!(!out.reencoded);
            assert_eq!(out.data, modest);
        }
    }

    #[test]
    fn colour_profiles_and_trailing_data() {
        let base = jpeg(16, 16, 85, false);
        let mut icc = b"ICC_PROFILE\0\x01\x01".to_vec();
        icc.extend_from_slice(b"fake-profile-bytes");
        let mut tagged = with_segment(&base, 0xE2, &icc);
        tagged.extend_from_slice(b"\xFF\xD8gain-map-or-junk");
        let out = process(&tagged);
        assert!(contains(&out.data, b"fake-profile-bytes"));
        assert!(!contains(&out.data, b"gain-map"));
        assert!(out.stripped);
    }

    #[test]
    fn png_text_and_exif_go() {
        let png = |chunks: &[(&[u8; 4], &[u8])]| {
            let mut v = PNG_SIG.to_vec();
            for (k, b) in chunks {
                v.extend_from_slice(&(b.len() as u32).to_be_bytes());
                v.extend_from_slice(*k);
                v.extend_from_slice(b);
                let mut c = crc32fast::Hasher::new();
                c.update(*k);
                c.update(b);
                v.extend_from_slice(&c.finalize().to_be_bytes());
            }
            v
        };
        let ihdr: &[u8] = &[0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0];
        let exif = &exif_with_gps(1)[6..];
        let xmp: &[u8] = b"XML:com.adobe.xmp\0\0\0\0\0<x:xmpmeta><exif:GPSLatitude>33,52S</exif:GPSLatitude></x:xmpmeta>";
        let input = png(&[
            (b"IHDR", ihdr),
            (b"tEXt", b"Comment\0hello"),
            (b"iTXt", xmp),
            (b"eXIf", exif),
            (b"IDAT", b"x"),
            (b"IEND", b""),
        ]);
        let out = process(&input);
        assert!(out.stripped && out.had_gps);
        // Plain text like a comment (or the image detector's test marker) stays.
        assert_eq!(
            out.data,
            png(&[
                (b"IHDR", ihdr),
                (b"tEXt", b"Comment\0hello"),
                (b"IDAT", b"x"),
                (b"IEND", b"")
            ])
        );
        // Nothing to remove: the same bytes.
        let plain = png(&[(b"IHDR", ihdr), (b"IDAT", b"x"), (b"IEND", b"")]);
        let out = process(&plain);
        assert!(!out.stripped);
        assert_eq!(out.data, plain);
    }

    #[test]
    fn other_files_and_broken_ones_are_left_alone() {
        for d in [
            b"GIF89a....".to_vec(),
            b"hello".to_vec(),
            vec![0xFF, 0xD8, 0xFF, 0xE1, 0x00],
        ] {
            let out = process(&d);
            assert_eq!(out.data, d);
            assert!(!out.stripped);
        }
    }
}
