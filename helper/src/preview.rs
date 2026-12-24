//! A wallpaper's preview picture as a small PNG. Previews are often animated
//! GIFs of several MB: only one frame, scaled down, reaches the UI.

use std::path::Path;

use base64::Engine;
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapDecoder, BitmapFrame, BitmapPixelFormat, BitmapTransform,
    ColorManagementMode, ExifOrientationMode,
};
use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};

/// RGBA pixels, top-down rows.
struct Picture {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

/// The shorter side, in pixels: sharp in the panel on a 200% display.
const SIDE: u32 = 192;
const MAX_BYTES: u64 = 40_000_000;
/// Many animated previews fade in from black: how many frames to look through
/// for one with a picture on it.
const FRAMES: u32 = 12;

pub fn data_url(path: &Path) -> Option<String> {
    if std::fs::metadata(path).ok()?.len() > MAX_BYTES {
        return None;
    }
    let picture = decode(&std::fs::read(path).ok()?).ok()?;
    let png = encode_png(&picture).ok()?;
    let data = base64::engine::general_purpose::STANDARD.encode(png);
    Some(format!("data:image/png;base64,{data}"))
}

fn encode_png(p: &Picture) -> Result<Vec<u8>, png::EncodingError> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, p.width, p.height);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_color(png::ColorType::Rgb);
    let mut writer = encoder.write_header()?;
    let pixels = p.rgba.as_chunks::<4>().0.iter();
    let rgb: Vec<u8> = pixels.flat_map(|px| [px[0], px[1], px[2]]).collect();
    writer.write_image_data(&rgb)?;
    writer.finish()?;
    Ok(out)
}

fn decode(bytes: &[u8]) -> windows::core::Result<Picture> {
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream)?;
    writer.WriteBytes(bytes)?;
    writer.StoreAsync()?.join()?;
    writer.DetachStream()?;
    stream.Seek(0)?;
    let decoder = BitmapDecoder::CreateAsync(&stream)?.join()?;
    let first = pixels(&decoder.GetFrameAsync(0)?.join()?)?;
    if !is_flat(&first) {
        return Ok(first);
    }
    for i in 1..decoder.FrameCount()?.min(FRAMES) {
        let frame = pixels(&decoder.GetFrameAsync(i)?.join()?)?;
        // A smaller frame only redraws a part of the picture.
        if (frame.width, frame.height) == (first.width, first.height) && !is_flat(&frame) {
            return Ok(over(&first, frame));
        }
    }
    Ok(first)
}

fn pixels(frame: &BitmapFrame) -> windows::core::Result<Picture> {
    let (width, height) = scaled(frame.PixelWidth()?, frame.PixelHeight()?);
    let transform = BitmapTransform::new()?;
    transform.SetScaledWidth(width)?;
    transform.SetScaledHeight(height)?;
    let pixels = frame
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Rgba8,
            BitmapAlphaMode::Straight,
            &transform,
            ExifOrientationMode::IgnoreExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )?
        .join()?
        .DetachPixelData()?;
    Ok(Picture {
        width,
        height,
        rgba: pixels.to_vec(),
    })
}

/// One color all over, give or take.
fn is_flat(picture: &Picture) -> bool {
    let light = picture
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .step_by(7)
        .map(|p| (p[0] as u32 + p[1] as u32 + p[2] as u32) * p[3] as u32 / 765);
    let (min, max) = light.fold((255, 0), |(min, max), l| (l.min(min), l.max(max)));
    max.saturating_sub(min) < 24
}

/// Frames leave out the pixels that didn't change since the one below.
fn over(below: &Picture, mut frame: Picture) -> Picture {
    let pixels = frame.rgba.as_chunks_mut::<4>().0;
    for (pixel, under) in pixels.iter_mut().zip(below.rgba.as_chunks::<4>().0) {
        if pixel[3] == 0 {
            *pixel = *under;
        }
    }
    frame
}

/// The size with the shorter side at [`SIDE`]; never bigger than it was, nor
/// absurdly long.
fn scaled(width: u32, height: u32) -> (u32, u32) {
    let short = width.min(height).max(1);
    if short <= SIDE {
        return (width.min(SIDE * 4), height.min(SIDE * 4));
    }
    let scale = |side: u32| (side as u64 * SIDE as u64 / short as u64).min(SIDE as u64 * 4) as u32;
    (scale(width), scale(height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_a_picture_down_to_what_the_panel_needs() {
        let png = encode_png(&Picture {
            width: 600,
            height: 400,
            rgba: [10, 200, 30, 255].repeat(600 * 400),
        })
        .unwrap();
        let small = decode(&png).unwrap();
        assert_eq!((small.width, small.height), (288, 192));
        assert_eq!(&small.rgba[..4], [10, 200, 30, 255]);
        assert!(decode(b"not a picture").is_err());
        assert_eq!(scaled(100, 100), (100, 100));
    }

    fn picture(pixels: [[u8; 4]; 2]) -> Picture {
        Picture {
            width: 14,
            height: 1,
            rgba: pixels.map(|p| p.repeat(7)).concat(),
        }
    }

    #[test]
    fn a_blank_frame_is_told_from_a_picture() {
        let (black, white, clear) = ([0, 0, 0, 255], [255; 4], [0; 4]);
        assert!(is_flat(&picture([black, black])));
        assert!(!is_flat(&picture([black, white])));
        let merged = over(&picture([black, black]), picture([white, clear]));
        assert_eq!(merged.rgba, picture([white, black]).rgba);
    }
}
