//! Dominant + accent colors from artwork pixels.
//! Deterministic: fixed subsample stride, fixed k-means seeding.

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Rgb(pub u8, pub u8, pub u8);

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Palette {
    pub dominant: Rgb,
    /// Up to 4 accent colors, most vibrant first.
    pub accents: Vec<Rgb>,
}

const K: usize = 6;
const ITERS: usize = 12;

fn srgb_to_lin(v: u8) -> f32 {
    let c = v as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn luminance(c: Rgb) -> f32 {
    0.2126 * srgb_to_lin(c.0) + 0.7152 * srgb_to_lin(c.1) + 0.0722 * srgb_to_lin(c.2)
}

fn saturation(c: Rgb) -> f32 {
    let max = c.0.max(c.1).max(c.2) as f32;
    let min = c.0.min(c.1).min(c.2) as f32;
    if max == 0.0 {
        0.0
    } else {
        (max - min) / max
    }
}

/// "Vibrancy weight": penalize near-black, near-white and gray pixels.
fn vibrancy(c: Rgb) -> f32 {
    let lum = luminance(c);
    let lum_ok = (lum * 4.0).min(1.0) * ((1.0 - lum) * 4.0).min(1.0);
    saturation(c) * lum_ok
}

/// Extract a palette from RGB8 pixels (`pixels.len() == width*height*3`).
/// Deterministic for identical inputs.
pub fn extract_palette(pixels: &[u8], width: u32, height: u32) -> Palette {
    let count = (width as usize) * (height as usize);
    let mut pts: Vec<[f32; 3]> = Vec::with_capacity(count);
    for i in 0..count {
        let b = i * 3;
        if b + 2 < pixels.len() {
            pts.push([pixels[b] as f32, pixels[b + 1] as f32, pixels[b + 2] as f32]);
        }
    }
    if pts.is_empty() {
        return Palette {
            dominant: Rgb(0, 0, 0),
            accents: vec![],
        };
    }

    // Deterministic seeds: evenly spaced points sorted by luminance.
    let mut sorted = pts.clone();
    sorted.sort_by(|a, b| {
        (a[0] * 0.3 + a[1] * 0.6 + a[2] * 0.1)
            .partial_cmp(&(b[0] * 0.3 + b[1] * 0.6 + b[2] * 0.1))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut centers: Vec<[f32; 3]> = (0..K).map(|i| sorted[i * sorted.len() / K]).collect();

    let mut sums = [[0f32; 3]; K];
    let mut n = [0u32; K];
    for _ in 0..ITERS {
        sums.iter_mut().for_each(|s| *s = [0.0; 3]);
        n.iter_mut().for_each(|x| *x = 0);
        for p in &pts {
            let mut best = 0usize;
            let mut best_d = f32::MAX;
            for (k, c) in centers.iter().enumerate() {
                let d = (p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2) + (p[2] - c[2]).powi(2);
                if d < best_d {
                    best_d = d;
                    best = k;
                }
            }
            sums[best][0] += p[0];
            sums[best][1] += p[1];
            sums[best][2] += p[2];
            n[best] += 1;
        }
        for k in 0..K {
            if n[k] > 0 {
                centers[k] = [
                    sums[k][0] / n[k] as f32,
                    sums[k][1] / n[k] as f32,
                    sums[k][2] / n[k] as f32,
                ];
            }
        }
    }

    // Dominant = cluster with most members.
    let dom_idx = n
        .iter()
        .enumerate()
        .max_by_key(|(_, c)| *c)
        .map(|(i, _)| i)
        .unwrap_or(0);
    let to_rgb = |c: [f32; 3]| {
        Rgb(
            c[0].round().clamp(0.0, 255.0) as u8,
            c[1].round().clamp(0.0, 255.0) as u8,
            c[2].round().clamp(0.0, 255.0) as u8,
        )
    };
    let dominant = to_rgb(centers[dom_idx]);

    let mut accents: Vec<(f32, Rgb)> = centers
        .iter()
        .enumerate()
        .map(|(i, c)| (vibrancy(to_rgb(*c)) * (n[i] as f32).sqrt(), to_rgb(*c)))
        .filter(|(v, _)| *v > 0.05)
        .collect();
    accents.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let accents: Vec<Rgb> = accents
        .into_iter()
        .map(|(_, c)| c)
        .filter(|c| *c != dominant)
        .take(4)
        .collect();

    Palette { dominant, accents }
}

const PALETTE_ANALYSIS_MAX_DIMENSION: u32 = 128;

/// Extract a palette from an already decoded image. Callers that need the
/// pixels too (for example the tray icon renderer) use this to avoid decoding
/// the same cover twice.
pub fn extract_palette_image(decoded: &image::DynamicImage) -> Palette {
    // K-means cost scales with pixel count, while accent extraction does not
    // need album-art detail. Analyze at most a 128px thumbnail so multi-megapixel
    // covers do not turn every first-time track change into a CPU spike.
    let img = if decoded.width() > PALETTE_ANALYSIS_MAX_DIMENSION
        || decoded.height() > PALETTE_ANALYSIS_MAX_DIMENSION
    {
        decoded
            .thumbnail(
                PALETTE_ANALYSIS_MAX_DIMENSION,
                PALETTE_ANALYSIS_MAX_DIMENSION,
            )
            .to_rgb8()
    } else {
        decoded.to_rgb8()
    };
    let (w, h) = img.dimensions();
    extract_palette(img.as_raw(), w, h)
}

/// Artwork is only ever displayed as a small cover/tray icon. 3072px keeps
/// the common 3000×3000 hi-res cover format working while bounding worst-case
/// codec scratch: progressive JPEGs can hold several full-size coefficient
/// planes, and lossless WebP uses multiple pixel buffers beyond the final
/// RGB/RGBA output. At this size those transient buffers stay below 96 MiB.
pub const ARTWORK_MAX_DIMENSION: u32 = 3_072;
pub const ARTWORK_MAX_DECODE_BYTES: u64 = 96 * 1024 * 1024;
const _: () = assert!(
    ARTWORK_MAX_DIMENSION >= 3_000,
    "standard 3000px hi-res covers must remain supported"
);

fn is_animated_webp(bytes: &[u8]) -> bool {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return false;
    }
    let mut offset = 12usize;
    while offset + 8 <= bytes.len() {
        let chunk = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]) as usize;
        if chunk == b"VP8X"
            && size > 0
            && bytes.get(offset + 8).is_some_and(|flags| flags & 0x02 != 0)
        {
            return true;
        }
        let payload = size.saturating_add(size % 2);
        let Some(next) = offset.checked_add(8).and_then(|n| n.checked_add(payload)) else {
            return false;
        };
        if next <= offset {
            return false;
        }
        offset = next;
    }
    false
}

/// Decode artwork with tight resource limits. `image` otherwise permits up
/// to 512 MiB of decoder allocations, so one malformed or absurd cover could
/// create a large RAM spike while changing tracks. Animated covers are
/// rejected rather than decoded as a deceptively cheap first frame: WebP
/// animation compositing can hold multiple full-size canvases at once.
pub fn decode_artwork(bytes: &[u8]) -> Result<image::DynamicImage, image::ImageError> {
    if is_animated_webp(bytes) {
        return Err(image::ImageError::Unsupported(
            image::error::UnsupportedError::from_format_and_kind(
                image::error::ImageFormatHint::Exact(image::ImageFormat::WebP),
                image::error::UnsupportedErrorKind::GenericFeature(
                    "animated artwork is not supported".into(),
                ),
            ),
        ));
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(ARTWORK_MAX_DIMENSION);
    limits.max_image_height = Some(ARTWORK_MAX_DIMENSION);
    limits.max_alloc = Some(ARTWORK_MAX_DECODE_BYTES);
    reader.limits(limits);
    reader.decode()
}

/// Decode image bytes (png/jpeg) and extract a palette.
pub fn extract_palette_bytes(bytes: &[u8]) -> Result<Palette, image::ImageError> {
    let decoded = decode_artwork(bytes)?;
    Ok(extract_palette_image(&decoded))
}

const PALETTE_CACHE_ENTRIES: usize = 64;

/// Small LRU cache for decoded artwork palettes. Keys are artwork URLs/paths;
/// provider artwork URLs are effectively immutable, and local embedded artwork
/// paths are content-derived, so a changed image normally means a changed key.
pub struct PaletteCache {
    entries: lru::LruCache<String, Palette>,
}

impl Default for PaletteCache {
    fn default() -> Self {
        Self {
            entries: lru::LruCache::new(
                std::num::NonZeroUsize::new(PALETTE_CACHE_ENTRIES).unwrap(),
            ),
        }
    }
}

impl PaletteCache {
    pub fn get(&mut self, key: &str) -> Option<Palette> {
        self.entries.get(key).cloned()
    }

    pub fn insert(&mut self, key: String, palette: Palette) {
        self.entries.put(key, palette);
    }
}

pub fn to_hex(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(c: Rgb, w: u32, h: u32) -> Vec<u8> {
        let mut v = Vec::with_capacity((w * h * 3) as usize);
        for _ in 0..w * h {
            v.extend_from_slice(&[c.0, c.1, c.2]);
        }
        v
    }

    #[test]
    fn solid_color_dominates() {
        let px = solid(Rgb(200, 30, 60), 32, 32);
        let p = extract_palette(&px, 32, 32);
        assert_eq!(p.dominant, Rgb(200, 30, 60));
    }

    #[test]
    fn two_regions_both_present() {
        let (w, h) = (32u32, 32u32);
        let mut px = vec![0u8; (w * h * 3) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 3) as usize;
                if x < w / 2 {
                    px[i..i + 3].copy_from_slice(&[220, 40, 40]);
                } else {
                    px[i..i + 3].copy_from_slice(&[40, 40, 220]);
                }
            }
        }
        let p = extract_palette(&px, w, h);
        let hexes: Vec<String> = std::iter::once(p.dominant)
            .chain(p.accents.iter().copied())
            .map(to_hex)
            .collect();
        let has = |r: u8, g: u8, b: u8| {
            hexes.iter().any(|h| {
                let c = (
                    u8::from_str_radix(&h[1..3], 16).unwrap(),
                    u8::from_str_radix(&h[3..5], 16).unwrap(),
                    u8::from_str_radix(&h[5..7], 16).unwrap(),
                );
                (c.0 as i32 - r as i32).abs() < 40
                    && (c.1 as i32 - g as i32).abs() < 40
                    && (c.2 as i32 - b as i32).abs() < 40
            })
        };
        assert!(has(220, 40, 40), "red region missing: {hexes:?}");
        assert!(has(40, 40, 220), "blue region missing: {hexes:?}");
    }

    #[test]
    fn narrow_stripes_are_all_sampled() {
        let (w, h) = (32u32, 8u32);
        let mut px = vec![0u8; (w * h * 3) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 3) as usize;
                let color = if x % 4 < 2 {
                    [230, 30, 30]
                } else {
                    [30, 30, 230]
                };
                px[i..i + 3].copy_from_slice(&color);
            }
        }

        let p = extract_palette(&px, w, h);
        let colors: Vec<Rgb> = std::iter::once(p.dominant).chain(p.accents).collect();
        assert!(
            colors.iter().any(|c| c.0 > 180 && c.2 < 100),
            "red stripe missing: {colors:?}"
        );
        assert!(
            colors.iter().any(|c| c.0 < 100 && c.2 > 180),
            "blue stripe missing: {colors:?}"
        );
    }

    #[test]
    fn degenerate_inputs_dont_panic() {
        extract_palette(&[], 0, 0);
        extract_palette(&[255], 1, 1);
    }

    #[test]
    fn hex_format() {
        assert_eq!(to_hex(Rgb(255, 0, 128)), "#ff0080");
    }

    #[test]
    fn deterministic() {
        let px = solid(Rgb(10, 200, 90), 16, 16);
        assert_eq!(
            extract_palette(&px, 16, 16).dominant,
            extract_palette(&px, 16, 16).dominant
        );
    }

    #[test]
    fn large_encoded_artwork_still_extracts_expected_color() {
        let img = image::RgbImage::from_pixel(512, 384, image::Rgb([180, 20, 90]));
        let mut encoded = std::io::Cursor::new(Vec::new());
        img.write_to(&mut encoded, image::ImageFormat::Png).unwrap();

        let palette = extract_palette_bytes(encoded.get_ref()).unwrap();
        assert_eq!(palette.dominant, Rgb(180, 20, 90));

        let decoded = decode_artwork(encoded.get_ref()).unwrap();
        assert_eq!(extract_palette_image(&decoded), palette);
    }

    #[test]
    fn normal_jpeg_artwork_still_decodes_with_limits() {
        let img = image::RgbImage::from_pixel(17, 13, image::Rgb([180, 20, 90]));
        let mut encoded = std::io::Cursor::new(Vec::new());
        img.write_to(&mut encoded, image::ImageFormat::Jpeg)
            .unwrap();
        let decoded = decode_artwork(encoded.get_ref()).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (17, 13));
    }

    #[test]
    fn animated_webp_artwork_is_rejected_before_decode() {
        let mut bytes = b"RIFF\x20\x00\x00\x00WEBP".to_vec();
        bytes.extend_from_slice(b"VP8X\x0a\x00\x00\x00");
        bytes.extend_from_slice(&[0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        bytes.extend_from_slice(b"ANIM\x06\x00\x00\x00\x00\x00\x00\x00\x00\x00");
        assert!(is_animated_webp(&bytes));
        assert!(decode_artwork(&bytes).is_err());
    }

    #[test]
    fn inert_anim_chunks_without_the_animation_flag_are_not_rejected() {
        let mut bytes = b"RIFF\x20\x00\x00\x00WEBP".to_vec();
        bytes.extend_from_slice(b"VP8X\x0a\x00\x00\x00");
        bytes.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        bytes.extend_from_slice(b"ANIM\x06\x00\x00\x00\x00\x00\x00\x00\x00\x00");
        assert!(!is_animated_webp(&bytes));
    }

    #[test]
    fn oversized_encoded_artwork_is_rejected_before_decoding() {
        let img = image::RgbImage::from_pixel(ARTWORK_MAX_DIMENSION + 1, 1, image::Rgb([1, 2, 3]));
        let mut encoded = std::io::Cursor::new(Vec::new());
        img.write_to(&mut encoded, image::ImageFormat::Png).unwrap();
        assert!(decode_artwork(encoded.get_ref()).is_err());
        assert!(extract_palette_bytes(encoded.get_ref()).is_err());
    }

    #[test]
    fn palette_cache_reuses_entries_and_stays_bounded() {
        let mut cache = PaletteCache::default();
        let palette = Palette {
            dominant: Rgb(1, 2, 3),
            accents: vec![Rgb(4, 5, 6)],
        };
        cache.insert("art".into(), palette.clone());
        assert_eq!(cache.get("art"), Some(palette.clone()));

        for i in 0..(PALETTE_CACHE_ENTRIES + 2) {
            cache.insert(format!("art-{i}"), palette.clone());
        }
        assert!(cache.entries.len() <= PALETTE_CACHE_ENTRIES);
        assert_eq!(cache.get("art"), None);
    }
}
