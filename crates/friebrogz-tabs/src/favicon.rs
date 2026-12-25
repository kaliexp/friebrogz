/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Servo `Image` to `egui::ColorImage`, ported from servoshell `desktop/gui.rs`
//! (`embedder_image_to_egui_image`), with a length check so malformed data cannot panic.

use egui::ColorImage;
use servo::PixelFormat;

/// Returns `None` for empty images or when `data` does not match `width * height` pixels.
pub fn color_image(format: PixelFormat, width: u32, height: u32, data: &[u8]) -> Option<ColorImage> {
    let (w, h) = (width as usize, height as usize);
    let pixels = w.checked_mul(h)?;
    if pixels == 0 {
        return None;
    }
    let size = [w, h];
    let image = match format {
        PixelFormat::K8 if data.len() == pixels => ColorImage::from_gray(size, data),
        PixelFormat::KA8 if data.len() == pixels * 2 => {
            let (pairs, _) = data.as_chunks::<2>();
            let rgba: Vec<u8> = pairs.iter().flat_map(|p| [p[0], p[0], p[0], p[1]]).collect();
            ColorImage::from_rgba_unmultiplied(size, &rgba)
        },
        PixelFormat::RGB8 if data.len() == pixels * 3 => ColorImage::from_rgb(size, data),
        PixelFormat::RGBA8 if data.len() == pixels * 4 => ColorImage::from_rgba_unmultiplied(size, data),
        PixelFormat::BGRA8 if data.len() == pixels * 4 => {
            let (quads, _) = data.as_chunks::<4>();
            let rgba: Vec<u8> = quads.iter().flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
            ColorImage::from_rgba_unmultiplied(size, &rgba)
        },
        _ => return None,
    };
    Some(image)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Color32;

    #[test]
    fn converts_each_format() {
        let k = color_image(PixelFormat::K8, 2, 1, &[10, 200]).unwrap();
        assert_eq!(k.pixels, vec![Color32::from_gray(10), Color32::from_gray(200)]);

        let ka = color_image(PixelFormat::KA8, 1, 1, &[255, 255]).unwrap();
        assert_eq!(ka.pixels, vec![Color32::from_rgba_unmultiplied(255, 255, 255, 255)]);

        let rgb = color_image(PixelFormat::RGB8, 1, 1, &[1, 2, 3]).unwrap();
        assert_eq!(rgb.pixels, vec![Color32::from_rgb(1, 2, 3)]);

        let rgba = color_image(PixelFormat::RGBA8, 1, 1, &[1, 2, 3, 255]).unwrap();
        assert_eq!(rgba.pixels, vec![Color32::from_rgb(1, 2, 3)]);

        let bgra = color_image(PixelFormat::BGRA8, 1, 1, &[3, 2, 1, 255]).unwrap();
        assert_eq!(bgra.pixels, vec![Color32::from_rgb(1, 2, 3)], "blue and red swap");
    }

    #[test]
    fn rejects_bad_sizes() {
        assert!(color_image(PixelFormat::RGBA8, 2, 2, &[0; 15]).is_none());
        assert!(color_image(PixelFormat::RGBA8, 0, 4, &[]).is_none());
        assert!(color_image(PixelFormat::K8, 1, 1, &[0, 0]).is_none());
    }
}
