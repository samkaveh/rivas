use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result, bail};
use image::codecs::gif::GifDecoder;
use image::{AnimationDecoder, ImageEncoder};

const MAX_GIF_FRAMES: usize = 60;

/// Receives the first frame of an animation.
pub type Preview<'a> = &'a mut dyn FnMut(&ImageData);

use crate::assets::asset_cache::AssetCache;
pub use crate::assets::asset_cache::ImageData;

static IMAGE_CACHE: std::sync::LazyLock<AssetCache> = std::sync::LazyLock::new(AssetCache::new);

/// Resolves an image URL to an absolute file path.
///
/// Searches in order: the URL itself (if absolute), `base_dir`, then the current
/// working directory. Returns an error if the file is not found.
pub fn resolve_path(url: &str, base_dir: Option<&Path>) -> Result<PathBuf> {
    let path = PathBuf::from(url);

    if path.is_absolute() {
        if path.exists() {
            return Ok(path);
        }

        anyhow::bail!("Image not found: {}", path.display());
    }

    if let Some(base) = base_dir {
        let resolved = base.join(&path);
        if resolved.exists() {
            return Ok(resolved);
        }
    }

    let cwd = std::env::current_dir()?;
    let resolved = cwd.join(&path);
    if resolved.exists() {
        return Ok(resolved);
    }

    anyhow::bail!("Image not found: {url}")
}

fn is_svg_ext(path: &str) -> bool {
    let lower = path.to_lowercase();
    lower.ends_with(".svg") || lower.ends_with(".svgz")
}

/// Loads an image from a URL (local path or HTTP), returning cached or freshly-decoded data.
///
/// For local files, the cache key includes the file modification time for invalidation.
/// Supports PNG, JPEG, GIF (animated, up to 60 frames), and SVG (rasterized via `resvg`).
/// `max_width` scales the image to fit within the given pixel width. Animations
/// take a while: `preview` gets their first frame before the rest is ready.
pub fn load_image(url: &str, base_dir: Option<&Path>, max_width: u32, preview: Preview) -> Result<ImageData> {
    let mut hasher = DefaultHasher::new();
    url.hash(&mut hasher);
    if let Some(base) = base_dir {
        base.hash(&mut hasher);
    }
    max_width.hash(&mut hasher);

    if !url.starts_with("http://") && !url.starts_with("https://") {
        if let Ok(path) = resolve_path(url, base_dir) {
            if let Ok(meta) = std::fs::metadata(&path) {
                if let Ok(mtime) = meta.modified() {
                    mtime.hash(&mut hasher);
                }
            }
        }
    }
    let cache_key = hasher.finish();

    if let Some(cached) = IMAGE_CACHE.get(cache_key) {
        return Ok(cached);
    }

    let image_data = if url.starts_with("http://") || url.starts_with("https://") {
        load_remote_image(url, max_width, preview)?
    } else {
        let path = resolve_path(url, base_dir)?;
        load_local_image(&path, max_width, preview)?
    };

    IMAGE_CACHE.insert(cache_key, image_data.clone());
    Ok(image_data)
}

fn load_local_image(path: &Path, max_width: u32, preview: Preview) -> Result<ImageData> {
    let path_str = path.to_string_lossy();

    if is_svg_ext(&path_str) {
        let svg = std::fs::read_to_string(path)
            .context(format!("Failed to read SVG: {}", path.display()))?;
        return svg_to_png(&svg, max_width);
    }

    if path_str.to_lowercase().ends_with(".gif") {
        return load_gif(&std::fs::read(path)?, max_width, preview);
    }

    load_static_png(path, max_width)
}

fn load_remote_image(url: &str, max_width: u32, preview: Preview) -> Result<ImageData> {
    let response = ureq::get(url)
        .call()
        .context(format!("Failed to download {url}"))?;

    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();

    let bytes = response
        .into_body()
        .read_to_vec()
        .context(format!("Failed to read response from {url}"))?;

    if content_type.contains("image/svg+xml") || is_svg_ext(url) {
        let svg = String::from_utf8(bytes).context("SVG from remote is not valid UTF-8")?;
        return svg_to_png(&svg, max_width);
    }

    if content_type.contains("image/gif") || url.to_lowercase().ends_with(".gif") {
        return load_gif(&bytes, max_width, preview);
    }

    load_static_from_bytes(&bytes, max_width)
}

fn svg_to_png(svg: &str, max_width: u32) -> Result<ImageData> {
    let (png_data, w, h) = crate::assets::svg::rasterize_svg_to_png(svg, max_width)?;
    Ok(ImageData::Png(png_data, w, h))
}

fn encode_static(img: image::RgbaImage, max_width: u32) -> Result<ImageData> {
    let img = if img.width() > max_width {
        let ratio = max_width as f32 / img.width() as f32;
        let new_h = (img.height() as f32 * ratio) as u32;
        image::imageops::resize(
            &img,
            max_width,
            new_h,
            image::imageops::FilterType::Lanczos3,
        )
    } else {
        img
    };
    let (w, h) = (img.width(), img.height());

    let mut png_buf = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut png_buf);
    encoder.write_image(img.as_raw(), w, h, image::ExtendedColorType::Rgba8)?;

    Ok(ImageData::Png(png_buf, w, h))
}

fn load_static_png(path: &Path, max_width: u32) -> Result<ImageData> {
    let bytes = std::fs::read(path)?;
    if let Some(png) = ready_png(&bytes, max_width) {
        return Ok(png);
    }
    // Like the terminal's own check, by extension first.
    let img = match image::ImageFormat::from_path(path) {
        Ok(format) => image::load_from_memory_with_format(&bytes, format)?,
        Err(_) => image::load_from_memory(&bytes)?,
    };
    encode_static(img.to_rgba8(), max_width)
}

/// A complete, ordinary PNG that needs no scaling: the terminal can take the
/// file as it is, without decoding and encoding it here.
fn ready_png(bytes: &[u8], max_width: u32) -> Option<ImageData> {
    let header = bytes.get(..29)?;
    if !header.starts_with(b"\x89PNG\r\n\x1a\n") || !bytes.ends_with(b"IEND\xae\x42\x60\x82") {
        return None;
    }
    let number = |at: usize| u32::from_be_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]]);
    let (width, height, bit_depth, interlaced) = (number(16), number(20), header[24], header[28] != 0);
    (bit_depth == 8 && !interlaced && width > 0 && height > 0 && width <= max_width)
        .then(|| ImageData::Png(bytes.to_vec(), width, height))
}

fn load_static_from_bytes(bytes: &[u8], max_width: u32) -> Result<ImageData> {
    if let Some(png) = ready_png(bytes, max_width) {
        return Ok(png);
    }
    let img = image::load_from_memory(bytes)?.to_rgba8();
    encode_static(img, max_width)
}

/// Number of frames in a GIF, from its structure alone (nothing is decoded).
fn count_gif_frames(bytes: &[u8]) -> usize {
    let mut options = gif::DecodeOptions::new();
    options.skip_frame_decoding(true);
    let Ok(mut decoder) = options.read_info(bytes) else {
        return 0;
    };
    let mut count = 0;
    while let Ok(Some(_)) = decoder.next_frame_info() {
        count += 1;
    }
    count
}

/// Loads a GIF, hands its first frame to `preview` as soon as it is ready, and
/// returns all frames (at most [`MAX_GIF_FRAMES`], spread over the animation).
fn load_gif(bytes: &[u8], max_width: u32, preview: Preview) -> Result<ImageData> {
    let total = count_gif_frames(bytes);
    let wanted = total.min(MAX_GIF_FRAMES);
    // Frames build on each other, so they are decoded in order. Scaling and
    // encoding take most of the time and run on the other cores.
    let mut frames = GifDecoder::new(Cursor::new(bytes))?.into_frames();
    let first = frames.next().context("No frames in GIF")??;
    let first_delay = delay_ms(&first);
    let still = encode_static(first.into_buffer(), max_width)?;
    if wanted < 2 {
        return Ok(still);
    }
    preview(&still);
    let ImageData::Png(first_png, width, height) = still else {
        bail!("GIF frame was not encoded as PNG");
    };

    let workers = std::thread::available_parallelism().map_or(2, |n| n.get().saturating_sub(2)).clamp(1, 8);
    let (tx, rx) = std::sync::mpsc::sync_channel::<(usize, u32, image::RgbaImage)>(workers);
    let rx = Mutex::new(rx);
    let encoded = Mutex::new(vec![(0, first_png, first_delay)]);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let next = rx.lock().unwrap().recv();
                    let Ok((slot, delay, frame)) = next else { break };
                    if let Ok(ImageData::Png(png, ..)) = encode_static(frame, max_width) {
                        encoded.lock().unwrap().push((slot, png, delay));
                    }
                }
            });
        }
        let mut slot = 1;
        for (i, frame) in (1..).zip(frames) {
            // A damaged file still shows the frames before the damage.
            let Ok(frame) = frame else { break };
            if i == slot * total / wanted {
                let _ = tx.send((slot, delay_ms(&frame), frame.into_buffer()));
                slot += 1;
                if slot == wanted {
                    break;
                }
            }
        }
        drop(tx);
    });
    let mut encoded = encoded.into_inner().unwrap();
    encoded.sort_by_key(|(slot, ..)| *slot);
    Ok(ImageData::Gif {
        frames: encoded.into_iter().map(|(_, png, delay)| (png, delay)).collect(),
        width,
        height,
    })
}

fn delay_ms(frame: &image::Frame) -> u32 {
    let (numer, denom) = frame.delay().numer_denom_ms();
    if denom > 0 { numer / denom } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gif(frames: u16) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        for i in 0..frames {
            let pixel = image::Rgba([(i * 2) as u8, 0, 0, 255]);
            encoder.encode_frame(image::Frame::new(image::RgbaImage::from_pixel(8, 4, pixel))).unwrap();
        }
        drop(encoder);
        bytes
    }

    #[test]
    fn long_gifs_are_sampled_in_order_after_a_preview() {
        let mut previews = Vec::new();
        let data = load_gif(&gif(120), 100, &mut |p| previews.push(p.clone())).unwrap();
        let ImageData::Gif { frames, width: 8, height: 4 } = data else { panic!("not animated") };
        let reds: Vec<u8> = frames
            .iter()
            .map(|(png, _)| image::load_from_memory(png).unwrap().to_rgba8().get_pixel(0, 0)[0])
            .collect();
        // Every second of 120 frames, whose red value is twice their number.
        assert_eq!(reds.len(), MAX_GIF_FRAMES);
        assert!(reds.iter().enumerate().all(|(i, &r)| r.abs_diff(4 * i as u8) <= 2), "{reds:?}");
        assert!(matches!(&previews[..], [ImageData::Png(png, 8, 4)] if *png == frames[0].0));
    }

    #[test]
    fn single_frame_gif_is_a_still() {
        let data = load_gif(&gif(1), 100, &mut |_| panic!("no preview")).unwrap();
        assert!(matches!(data, ImageData::Png(_, 8, 4)));
    }

    #[test]
    fn png_files_that_fit_are_sent_unchanged() {
        let ImageData::Png(png, ..) = encode_static(image::RgbaImage::new(20, 10), 100).unwrap() else { panic!() };
        assert!(matches!(load_static_from_bytes(&png, 20).unwrap(), ImageData::Png(p, 20, 10) if p == png));
        assert!(matches!(load_static_from_bytes(&png, 10).unwrap(), ImageData::Png(_, 10, 5)));
        assert!(load_static_from_bytes(&png[..png.len() - 20], 20).is_err());
    }
}
