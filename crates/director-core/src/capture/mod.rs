//! Grabbing pictures of what is on screen, and measuring how much they changed.

pub mod obs;
pub mod window;

use base64::Engine;
use image::{imageops::FilterType, DynamicImage, GrayImage};

/// Width the images sent to Claude are scaled to. Small = fast and cheap; big enough to read text.
pub const SEND_WIDTH_SINGLE: u32 = 1280;
/// Feeds are smaller because several go in one request.
pub const SEND_WIDTH_FEED: u32 = 640;
const THUMB_W: u32 = 48;
const THUMB_H: u32 = 27;

/// Width of the small "overview" copies of the other feeds in multi-feed mode.
pub const OVERVIEW_WIDTH: u32 = 320;

#[derive(Clone)]
pub struct Frame {
    /// Tiny grayscale copy used to measure change.
    pub thumb: Vec<u8>,
    pub jpeg_base64: String,
    /// Small copy for overviews (multi-feed mode only).
    pub small_jpeg_base64: Option<String>,
    pub width: u32,
    pub height: u32,
}

fn encode_jpeg(img: &DynamicImage) -> anyhow::Result<String> {
    let rgb = img.to_rgb8();
    let mut jpeg = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 72);
    enc.encode_image(&rgb)?;
    Ok(base64::engine::general_purpose::STANDARD.encode(&jpeg))
}

/// Scales, compresses and fingerprints an image.
pub fn prepare(img: &DynamicImage, max_width: u32) -> anyhow::Result<Frame> {
    prepare_with_overview(img, max_width, false)
}

pub fn prepare_with_overview(
    img: &DynamicImage,
    max_width: u32,
    overview: bool,
) -> anyhow::Result<Frame> {
    let scaled = if img.width() > max_width {
        img.resize(max_width, u32::MAX, FilterType::Triangle)
    } else {
        img.clone()
    };
    let small = if overview {
        Some(encode_jpeg(&scaled.resize(
            OVERVIEW_WIDTH,
            u32::MAX,
            FilterType::Triangle,
        ))?)
    } else {
        None
    };
    Ok(Frame {
        thumb: thumbnail(&scaled),
        jpeg_base64: encode_jpeg(&scaled)?,
        small_jpeg_base64: small,
        width: scaled.width(),
        height: scaled.height(),
    })
}

fn thumbnail(img: &DynamicImage) -> Vec<u8> {
    let small: GrayImage = img
        .resize_exact(THUMB_W, THUMB_H, FilterType::Triangle)
        .to_luma8();
    small.into_raw()
}

/// 0.0 = identical, 1.0 = completely different.
pub fn change_between(a: &[u8], b: &[u8]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 1.0;
    }
    let total: u64 = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y) as u64).sum();
    // Scale so that typical "a lot changed" (~25% average brightness difference) reaches 1.0.
    ((total as f32 / a.len() as f32) / 64.0).min(1.0)
}

/// Decodes an OBS screenshot ("data:image/jpg;base64,...").
pub fn decode_data_uri(uri: &str) -> anyhow::Result<DynamicImage> {
    let b64 = uri.split_once(',').map(|(_, d)| d).unwrap_or(uri);
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64.trim())?;
    Ok(image::load_from_memory(&bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    #[test]
    fn change_detection() {
        let black = DynamicImage::ImageRgb8(RgbImage::from_pixel(1920, 1080, Rgb([0, 0, 0])));
        let mut half = RgbImage::from_pixel(1920, 1080, Rgb([0, 0, 0]));
        for y in 0..1080 {
            for x in 0..960 {
                half.put_pixel(x, y, Rgb([255, 255, 255]));
            }
        }
        let a = prepare(&black, SEND_WIDTH_SINGLE).unwrap();
        let b = prepare(&DynamicImage::ImageRgb8(half), SEND_WIDTH_SINGLE).unwrap();
        assert_eq!(a.width, 1280);
        assert_eq!(change_between(&a.thumb, &a.thumb), 0.0);
        assert!(change_between(&a.thumb, &b.thumb) > 0.9);
        assert!(!a.jpeg_base64.is_empty());
    }

    #[test]
    fn data_uri_roundtrip() {
        let img = DynamicImage::ImageRgb8(RgbImage::from_pixel(10, 10, Rgb([10, 20, 30])));
        let f = prepare(&img, 100).unwrap();
        let back = decode_data_uri(&format!("data:image/jpg;base64,{}", f.jpeg_base64)).unwrap();
        assert_eq!(back.width(), 10);
    }
}
