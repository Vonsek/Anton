//! Local PNG review for a voluntarily selected screenshot.

use anyhow::{ensure, Result};
use image::codecs::png::{PngDecoder, PngEncoder};
use image::{DynamicImage, ExtendedColorType, ImageDecoder, ImageEncoder, Limits, Rgb, RgbImage};
use jarvis_core::uploads::MAX_UPLOAD_BYTES;
use std::fs::File;
use std::io::{Cursor, Read};
use std::ops::Range;
use std::path::Path;

const MAX_EDGE: u32 = 8192;
const MAX_PIXELS: u64 = 16 * 1024 * 1024;
const MAX_DECODED_BYTES: u64 = 64 * 1024 * 1024;

/// A single frozen, opaque frame. Neither the source filename nor the original
/// encoded bytes are part of what the owner reviews or what we can export.
pub(crate) struct Preview(RgbImage);

pub(crate) struct Selection(Vec<u8>);

impl Selection {
    pub(crate) const NAME: &'static str = "selection.png";

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.0
    }
}

impl Preview {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let file = File::open(path)?;
        let metadata = file.metadata()?;
        ensure!(metadata.is_file(), "Choose a local PNG file.");
        ensure!(metadata.len() <= MAX_UPLOAD_BYTES, "The PNG exceeds 50 MB.");
        let mut bytes = Vec::new();
        // The file may grow after the metadata check.
        file.take(MAX_UPLOAD_BYTES + 1).read_to_end(&mut bytes)?;
        Self::decode(&bytes)
    }

    fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(u64::try_from(bytes.len())? <= MAX_UPLOAD_BYTES, "The PNG exceeds 50 MB.");
        let mut limits = Limits::default();
        limits.max_image_width = Some(MAX_EDGE);
        limits.max_image_height = Some(MAX_EDGE);
        limits.max_alloc = Some(MAX_DECODED_BYTES);
        let decoder = PngDecoder::with_limits(Cursor::new(bytes), limits)?;
        let (width, height) = decoder.dimensions();
        ensure!(!decoder.is_apng()?, "Choose a still PNG.");
        ensure!(
            u64::from(width) * u64::from(height) <= MAX_PIXELS
                && decoder.total_bytes() <= MAX_DECODED_BYTES,
            "The image is too large to review."
        );

        // Composite onto white before previewing. Dropping alpha alone would
        // reveal hidden colors. Export uses these same composited bytes.
        let rgba = DynamicImage::from_decoder(decoder)?.into_rgba8();
        let pixels = RgbImage::from_fn(width, height, |x, y| {
            let [r, g, b, a] = rgba.get_pixel(x, y).0;
            let alpha = u16::from(a);
            Rgb([r, g, b].map(|channel| {
                let mixed = u16::from(channel) * alpha + 255 * (255 - alpha);
                u8::try_from((mixed + 127) / 255).expect("a weighted average of bytes fits in a byte")
            }))
        });
        Ok(Self(pixels))
    }

    /// Pixels that the owner marked on the screen. More than can be sent is made smaller.
    pub(crate) fn from_pixels(pixels: RgbImage) -> Self {
        let (w, h) = pixels.dimensions();
        let count = f64::from(w) * f64::from(h);
        let scale = (f64::from(MAX_EDGE) / f64::from(w.max(h).max(1))).min((MAX_PIXELS as f64 / count.max(1.0)).sqrt());
        if scale >= 1.0 { return Self(pixels); }
        let edge = |n: u32| ((f64::from(n) * scale) as u32).max(1);
        Self(image::imageops::thumbnail(&pixels, edge(w), edge(h)))
    }

    pub(crate) fn pixels(&self) -> &RgbImage {
        &self.0
    }

    /// The right and bottom edges are exclusive. Refuse stale or empty
    /// selections rather than silently falling back to the full image.
    pub(crate) fn export(&self, x: Range<u32>, y: Range<u32>) -> Result<Selection> {
        ensure!(
            !x.is_empty() && !y.is_empty() && x.end <= self.0.width() && y.end <= self.0.height(),
            "Choose an area inside the image."
        );
        let width = x.end - x.start;
        let height = y.end - y.start;
        let selected = image::imageops::crop_imm(&self.0, x.start, y.start, width, height).to_image();
        let mut bytes = Vec::new();
        PngEncoder::new(&mut bytes).write_image(selected.as_raw(), width, height, ExtendedColorType::Rgb8)?;
        ensure!(u64::try_from(bytes.len())? <= MAX_UPLOAD_BYTES, "The selection exceeds 50 MB.");
        Ok(Selection(bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jarvis_core::uploads;
    use std::fs;

    // Synthetic 4 × 3 PNG. A red border surrounds the selected 2 × 2 pixels
    // on the top and sides. Includes a private tEXt chunk and hidden RGB.
    const SOURCE: &[u8] = &[
        137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 4,
        0, 0, 0, 3, 8, 6, 0, 0, 0, 180, 244, 174, 198, 0, 0, 0, 24, 116, 69, 88,
        116, 67, 111, 109, 109, 101, 110, 116, 0, 117, 110, 115, 104, 97, 114, 101, 100, 45, 102, 105,
        120, 116, 117, 114, 101, 164, 97, 160, 228, 0, 0, 0, 62, 73, 68, 65, 84, 120, 1, 1,
        51, 0, 204, 255, 0, 251, 17, 9, 255, 251, 17, 9, 255, 251, 17, 9, 255, 251, 17, 9,
        255, 0, 251, 17, 9, 255, 1, 200, 2, 255, 211, 111, 12, 0, 251, 17, 9, 255, 0, 251,
        17, 9, 255, 255, 0, 0, 128, 5, 6, 221, 255, 251, 17, 9, 255, 89, 248, 23, 31, 50,
        167, 178, 63, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
    ];

    #[test]
    fn a_picture_of_many_screens_is_made_small_enough() {
        let small = Preview::from_pixels(RgbImage::new(300, 200));
        assert_eq!(small.pixels().dimensions(), (300, 200));
        let large = Preview::from_pixels(RgbImage::new(9000, 2400));
        let (w, h) = large.pixels().dimensions();
        assert!(w <= MAX_EDGE && u64::from(w) * u64::from(h) <= MAX_PIXELS && w > 7000, "{w} × {h}");
        assert!(large.export(0..w, 0..h).is_ok());
    }

    #[test]
    fn only_the_reviewed_rectangle_leaves_the_draft() {
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("unshared-name.png");
        fs::write(&original, SOURCE).unwrap();
        let preview = Preview::open(&original).unwrap();
        let selection = preview.export(1..3, 1..3).unwrap();
        let copy = uploads::save_bytes(temp.path(), "sample", Selection::NAME, selection.bytes()).unwrap();
        let bytes = fs::read(&copy).unwrap();
        let result = image::load_from_memory(&bytes).unwrap();
        assert_eq!((result.width(), result.height()), (2, 2), "pixels outside the selected area");
        assert_eq!(result.color(), image::ColorType::Rgb8);
        assert_eq!(result.into_bytes(), [1, 200, 2, 255, 255, 255, 255, 127, 127, 5, 6, 221]);
        assert!(!bytes.windows(4).any(|s| s == b"tEXt"), "source metadata escaped");
        assert!(copy.file_name().unwrap().to_string_lossy().ends_with("-selection.png"));
        assert_eq!(fs::read(original).unwrap(), SOURCE);
    }

    #[test]
    fn replacement_of_source_cannot_change_reviewed_pixels() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("input.png");
        fs::write(&path, SOURCE).unwrap();
        let preview = Preview::open(&path).unwrap();
        assert_eq!(preview.pixels().dimensions(), (4, 3));
        assert_eq!(preview.pixels().get_pixel(2, 1).0, [255, 255, 255]);
        fs::write(path, b"changed after preview").unwrap();
        let selected = preview.export(2..3, 1..2).unwrap();
        let decoded = image::load_from_memory(selected.bytes()).unwrap().into_rgb8();
        assert_eq!(decoded.dimensions(), (1, 1));
        assert_eq!(decoded.get_pixel(0, 0), preview.pixels().get_pixel(2, 1));
        assert!(!uploads::uploads_dir(temp.path(), "sample").exists());
    }

    #[test]
    fn different_hidden_colors_and_borders_produce_the_same_selected_bytes() {
        let preview = Preview::decode(SOURCE).unwrap();
        let mut other = Vec::new();
        PngEncoder::new(&mut other).write_image(
            &[1, 200, 2, 255, 42, 17, 26, 0, 255, 0, 0, 128, 5, 6, 221, 255],
            2, 2, ExtendedColorType::Rgba8,
        ).unwrap();
        let comparison = Preview::decode(&other).unwrap();
        assert_eq!(
            preview.export(1..3, 1..3).unwrap().bytes(),
            comparison.export(0..2, 0..2).unwrap().bytes()
        );
    }

    #[test]
    fn invalid_bounds_never_expand_a_selection() {
        let preview = Preview::decode(SOURCE).unwrap();
        for (x, y) in [(0..0, 0..1), (0..1, 2..2), (0..5, 0..3), (0..4, 0..u32::MAX)] {
            assert!(preview.export(x, y).is_err());
        }
    }

    #[test]
    fn unsupported_or_oversized_input_is_rejected() {
        assert!(Preview::decode(b"not a PNG").is_err());
        assert!(Preview::decode(&SOURCE[..96]).is_err());
        let mut wide = Vec::new();
        let width = MAX_EDGE + 1;
        let row = vec![0; usize::try_from(width).unwrap()];
        PngEncoder::new(&mut wide).write_image(&row, width, 1, ExtendedColorType::L8).unwrap();
        assert!(Preview::decode(&wide).is_err());

        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("oversized.png");
        fs::write(&path, SOURCE).unwrap();
        File::options().write(true).open(&path).unwrap().set_len(MAX_UPLOAD_BYTES + 1).unwrap();
        assert!(Preview::open(&path).is_err());
    }
}
