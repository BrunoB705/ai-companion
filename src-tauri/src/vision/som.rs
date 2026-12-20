use image::codecs::jpeg::JpegEncoder;
use image::{ImageFormat, Rgb, RgbImage};

use crate::vision::{screen_rect_to_image, MonitorGeometry, UiElement, VisionError};

const JPEG_QUALITY: u8 = 80;
const GLYPH_W: u32 = 5;
const GLYPH_H: u32 = 7;
const GLYPH_SCALE: u32 = 2;
const GLYPH_GAP: u32 = 2;
const BADGE_PAD_X: u32 = 4;
const BADGE_PAD_Y: u32 = 3;

const PALETTE: [Rgb<u8>; 6] = [
    Rgb([220, 38, 38]),  // crimson
    Rgb([37, 99, 235]),  // royal blue
    Rgb([5, 150, 105]),  // emerald
    Rgb([217, 119, 6]),  // amber
    Rgb([124, 58, 237]), // violet
    Rgb([8, 145, 178]),  // cyan
];

const BORDER_DARK: Rgb<u8> = Rgb([17, 24, 39]);
const TEXT_WHITE: Rgb<u8> = Rgb([255, 255, 255]);

fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
        ],
        '3' => [
            0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
        ],
        '[' => [
            0b01110, 0b01000, 0b01000, 0b01000, 0b01000, 0b01000, 0b01110,
        ],
        ']' => [
            0b01110, 0b00010, 0b00010, 0b00010, 0b00010, 0b00010, 0b01110,
        ],
        _ => [0; 7],
    }
}

fn fill_rect(img: &mut RgbImage, x: i32, y: i32, w: u32, h: u32, color: Rgb<u8>) {
    let (img_w, img_h) = img.dimensions();
    let x0 = x.max(0) as u32;
    let y0 = y.max(0) as u32;
    let x1 = (i64::from(x) + i64::from(w)).clamp(0, i64::from(img_w)) as u32;
    let y1 = (i64::from(y) + i64::from(h)).clamp(0, i64::from(img_h)) as u32;

    for py in y0..y1 {
        for px in x0..x1 {
            img.put_pixel(px, py, color);
        }
    }
}

fn draw_rect_outline(img: &mut RgbImage, x: i32, y: i32, w: u32, h: u32, thickness: u32, color: Rgb<u8>) {
    if w == 0 || h == 0 || thickness == 0 {
        return;
    }
    let t = thickness.min(w).min(h);
    // Top, bottom, left, right edges.
    fill_rect(img, x, y, w, t, color);
    fill_rect(img, x, y + (h - t) as i32, w, t, color);
    fill_rect(img, x, y, t, h, color);
    fill_rect(img, x + (w - t) as i32, y, t, h, color);
}

fn draw_badge(img: &mut RgbImage, anchor_x: i32, anchor_y: i32, label: &str, bg: Rgb<u8>) {
    let chars: Vec<char> = label.chars().collect();
    if chars.is_empty() {
        return;
    }

    let char_w = GLYPH_W * GLYPH_SCALE;
    let char_h = GLYPH_H * GLYPH_SCALE;
    let text_w = (chars.len() as u32) * char_w + ((chars.len() - 1) as u32) * GLYPH_GAP;
    let badge_w = text_w + BADGE_PAD_X * 2;
    let badge_h = char_h + BADGE_PAD_Y * 2;

    let (img_w, img_h) = img.dimensions();
    let max_x = img_w.saturating_sub(badge_w) as i32;
    let max_y = img_h.saturating_sub(badge_h) as i32;
    let bx = anchor_x.clamp(0, max_x);
    let by = anchor_y.clamp(0, max_y);

    fill_rect(img, bx, by, badge_w, badge_h, bg);
    draw_rect_outline(img, bx, by, badge_w, badge_h, 1, BORDER_DARK);

    let mut cursor_x = bx + BADGE_PAD_X as i32;
    let start_y = by + BADGE_PAD_Y as i32;

    for ch in chars {
        let rows = glyph_5x7(ch);
        for (row_idx, bits) in rows.iter().enumerate() {
            for col_idx in 0..GLYPH_W {
                let mask = 1u8 << (GLYPH_W - 1 - col_idx);
                if (bits & mask) != 0 {
                    fill_rect(
                        img,
                        cursor_x + (col_idx * GLYPH_SCALE) as i32,
                        start_y + (row_idx as u32 * GLYPH_SCALE) as i32,
                        GLYPH_SCALE,
                        GLYPH_SCALE,
                        TEXT_WHITE,
                    );
                }
            }
        }
        cursor_x += (char_w + GLYPH_GAP) as i32;
    }
}

pub fn render_set_of_mark(
    jpeg_bytes: &[u8],
    elements: &[UiElement],
    monitor: &MonitorGeometry,
) -> Result<Vec<u8>, VisionError> {
    let mut img = image::load_from_memory_with_format(jpeg_bytes, ImageFormat::Jpeg)
        .map_err(|e| VisionError::Image(format!("JPEG decode failed: {e}")))?
        .to_rgb8();

    let (img_w, img_h) = img.dimensions();
    if img_w == 0 || img_h == 0 {
        return Err(VisionError::Image("decoded image is empty".to_string()));
    }

    for element in elements {
        let Some(rect) = screen_rect_to_image(&element.bbox, monitor, img_w, img_h) else {
            continue;
        };
        let color = PALETTE[element.id % PALETTE.len()];
        draw_rect_outline(
            &mut img,
            rect.x,
            rect.y,
            rect.width as u32,
            rect.height as u32,
            2,
            color,
        );
        let label = format!("[{}]", element.id);
        draw_badge(&mut img, rect.x, rect.y, &label, color);
    }

    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY);
    encoder
        .encode_image(&img)
        .map_err(|e| VisionError::Image(format!("JPEG re-encode failed: {e}")))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use image::codecs::jpeg::JpegEncoder;
    use image::{ImageFormat, Rgb, RgbImage};

    use super::*;
    use crate::vision::Rect;

    fn make_synthetic_jpeg(width: u32, height: u32) -> Vec<u8> {
        let img = RgbImage::from_pixel(width, height, Rgb([235, 240, 245]));
        let mut buf = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut buf, 90);
        encoder
            .encode_image(&img)
            .expect("synthetic jpeg encode should succeed");
        buf
    }

    #[test]
    fn render_set_of_mark_produces_valid_jpeg_differing_from_input() {
        let input = make_synthetic_jpeg(640, 360);
        let monitor = MonitorGeometry {
            origin_x: 0,
            origin_y: 0,
            physical_width: 1280,
            physical_height: 720,
            dpi_scale: 1.0,
        };
        let elements = vec![
            UiElement {
                id: 1,
                name: "Submit".to_string(),
                control_type: "Button".to_string(),
                bbox: Rect {
                    x: 100,
                    y: 80,
                    width: 240,
                    height: 80,
                },
                is_password: false,
                is_enabled: true,
            },
            UiElement {
                id: 12,
                name: "Search".to_string(),
                control_type: "Edit".to_string(),
                bbox: Rect {
                    x: 600,
                    y: 300,
                    width: 300,
                    height: 60,
                },
                is_password: false,
                is_enabled: true,
            },
        ];

        let output =
            render_set_of_mark(&input, &elements, &monitor).expect("SoM render should succeed");

        assert_ne!(output, input, "annotated JPEG must differ from input JPEG");
        assert_eq!(
            image::guess_format(&output).expect("output must have recognizable image format"),
            ImageFormat::Jpeg
        );

        let before = image::load_from_memory_with_format(&input, ImageFormat::Jpeg)
            .expect("input jpeg decodes")
            .to_rgb8();
        let after = image::load_from_memory_with_format(&output, ImageFormat::Jpeg)
            .expect("output jpeg decodes")
            .to_rgb8();
        assert_eq!(after.dimensions(), (640, 360));
        assert_ne!(before.into_raw(), after.into_raw());

        // Ensure it reads cleanly via Cursor as well.
        let reader = image::ImageReader::new(Cursor::new(&output))
            .with_guessed_format()
            .expect("guess format");
        assert_eq!(reader.format(), Some(ImageFormat::Jpeg));
    }
}
