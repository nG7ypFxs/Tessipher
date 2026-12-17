#![cfg(feature = "linear")]

use tessipher::{
    core,
    detect::{Config, Error, GrayImage},
    linear::{self, Format},
};

const SIDE: usize = 288;
const EAN8: &str = concat!(
    "101", "0001011", "0101111", "0111101", "0110111", "01010", "1001110", "1110010", "1000100",
    "1011100", "101"
);
// 4006381333931. Leading 4 selects L G L L G G for the left digits.
const EAN13: &str = concat!(
    "101", "0001101", "0100111", "0101111", "0111101", "0001001", "0110011", "01010", "1000010",
    "1000010", "1000010", "1110100", "1000010", "1100110", "101"
);

fn codabar() -> String {
    // A 0 1 2 3 B in narrow/wide elements; retain a leading zero.
    let mut bits = String::new();
    for widths in [
        "1122121", "1111122", "1111221", "1112112", "2211111", "1212112",
    ] {
        if !bits.is_empty() {
            bits.push('0');
        }
        for (i, width) in widths.bytes().enumerate() {
            for _ in 0..width - b'0' {
                bits.push(if i % 2 == 0 { '1' } else { '0' });
            }
        }
    }
    bits
}

fn paint(pixels: &mut [u8], stride: usize, bits: &str, cx: f32, cy: f32, angle: i32) {
    let width = 2.0 * bits.len() as f32;
    let rad = (angle as f32).to_radians();
    let (sin, cos) = rad.sin_cos();
    for (y, row) in pixels.chunks_mut(stride).enumerate() {
        for (x, p) in row.iter_mut().enumerate() {
            let dx = x as f32 - cx;
            let dy = y as f32 - cy;
            let u = dx * cos + dy * sin + width * 0.5;
            let v = dy * cos - dx * sin;
            if v.abs() < 15.0
                && u >= 0.0
                && u < width
                && bits.as_bytes()[(u * 0.5) as usize] == b'1'
            {
                *p = 12;
            }
        }
    }
}

#[test]
fn formats_read_at_twelve_angles() {
    for (format, data, bits) in [
        (Format::Ean8, "96385074", EAN8.to_owned()),
        (Format::Ean13, "4006381333931", EAN13.to_owned()),
        (Format::Codabar, "0123", codabar()),
    ] {
        for base in [0, 90, 180, 270] {
            for offset in [-15, 0, 15] {
                let angle = base + offset;
                let mut pixels = vec![235; SIDE * SIDE];
                paint(&mut pixels, SIDE, &bits, 143.5, 143.5, angle);
                let image = GrayImage::new(&pixels, SIDE, SIDE, SIDE).unwrap();
                let mut scratch = vec![0; linear::scratch_bytes(SIDE, SIDE).unwrap()];
                let mut payload = [0; 16];
                let actual = linear::decode(
                    image,
                    &Config::<SIDE, SIDE>::default(),
                    &mut scratch,
                    &mut payload,
                );
                let d = actual.unwrap_or_else(|e| panic!("{format:?} {angle}: {e:?}"));
                assert_eq!(
                    (d.format, &payload[..d.payload_len]),
                    (format, data.as_bytes()),
                    "{angle}"
                );
                for (axis, target) in [(true, 143.5), (false, 143.5)] {
                    let c = d
                        .corners
                        .iter()
                        .map(|p| if axis { p.x } else { p.y })
                        .sum::<f32>()
                        * 0.25;
                    assert!((c - target).abs() < 4.0, "{format:?} {angle}: {c}");
                }
            }
        }
    }
}

#[test]
fn nearest_symbol_wins_and_validates_its_output_capacity() {
    let mut pixels = vec![255; SIDE * SIDE];
    paint(&mut pixels, SIDE, EAN13, 143.5, 65.0, 0);
    paint(&mut pixels, SIDE, EAN8, 143.5, 151.0, 0);
    let image = GrayImage::new(&pixels, SIDE, SIDE, SIDE).unwrap();
    let mut scratch = vec![0; linear::scratch_bytes(SIDE, SIDE).unwrap()];
    let mut payload = [0; 8];
    let config = Config::<SIDE, SIDE>::default();
    let d = linear::decode(image, &config, &mut scratch, &mut payload).unwrap();
    assert_eq!((d.format, payload), (Format::Ean8, *b"96385074"));
    assert_eq!(
        linear::decode(image, &config, &mut scratch, &mut payload[..7]),
        Err(Error::Decode(core::Error::OutputTooSmall))
    );
    let mut reads = 0;
    let config = Config {
        max_pixel_reads: SIDE + 10,
        ..config
    };
    assert_eq!(
        linear::decode_with_stats(image, &config, &mut scratch, &mut payload, &mut reads),
        Err(Error::PixelBudget)
    );
    assert!(reads <= config.max_pixel_reads);
}

#[test]
fn corrupt_check_digit_and_empty_frames_are_rejected() {
    let mut wrong = EAN8.to_owned();
    wrong.replace_range(57..64, "1000010"); // replace final digit with 3
    for bits in ["", wrong.as_str()] {
        let mut pixels = vec![255; SIDE * SIDE];
        paint(&mut pixels, SIDE, bits, 143.5, 143.5, 0);
        let image = GrayImage::new(&pixels, SIDE, SIDE, SIDE).unwrap();
        let mut scratch = vec![0; linear::scratch_bytes(SIDE, SIDE).unwrap()];
        assert_eq!(
            linear::decode(
                image,
                &Config::<SIDE, SIDE>::default(),
                &mut scratch,
                &mut [0; 13]
            ),
            Err(Error::NotFound)
        );
    }
}

#[test]
fn noise_and_single_dark_scanline_do_not_produce_a_symbol() {
    let width = 192;
    let image_height = 95;
    let mut pixels = vec![255; width * image_height];
    let mut scratch = vec![0; linear::scratch_bytes(width, image_height).unwrap()];
    for (x, bit) in codabar().bytes().enumerate() {
        if bit == b'1' {
            pixels[47 * width + 25 + x] = 0;
        }
    }
    for seed in 0..9 {
        if seed > 0 {
            let mut state = seed;
            for p in &mut pixels {
                state = u32::wrapping_add(u32::wrapping_mul(state, 1664525), 1013904223);
                *p = (state >> 24) as u8;
            }
        }
        let image = GrayImage::new(&pixels, width, image_height, width).unwrap();
        assert_eq!(
            linear::decode(
                image,
                &Config::<256, 256>::default(),
                &mut scratch,
                &mut [0; 16]
            ),
            Err(Error::NotFound),
            "noise seed {seed}"
        );
    }
}

#[test]
fn stride_payload_and_scratch_boundaries_are_respected() {
    let (width, height, stride) = (220, 63, 241);
    let mut pixels = vec![255; stride * height];
    paint(&mut pixels, stride, &codabar(), 110.5, 32.0, 0);
    for row in pixels.chunks_mut(stride) {
        row[width..].fill(0);
    }
    pixels.truncate((height - 1) * stride + width);
    let image = GrayImage::new(&pixels, width, height, stride).unwrap();
    let len = linear::scratch_bytes(width, height).unwrap();
    let mut scratch = vec![123; len + 2];
    let mut payload = [87; 6];
    let config = Config::<256, 128>::default();
    let d = linear::decode(image, &config, &mut scratch[1..=len], &mut payload[1..5]).unwrap();
    assert_eq!(d.format, Format::Codabar);
    assert_eq!(payload, [87, b'0', b'1', b'2', b'3', 87]);
    assert_eq!((scratch[0], scratch[len + 1]), (123, 123));
    assert_eq!(
        linear::decode(image, &config, &mut scratch[..len - 1], &mut payload),
        Err(Error::ScratchTooSmall)
    );
}

#[test]
fn product_label_with_local_contrast_on_a_different_background() {
    use tessipher::{auto, Segment};
    let (w, h) = (320, 160);
    let config = Config::<320, 160>::default();
    // Both light and dark surroundings can hide all the bars on a scanline
    // at its global threshold. Preserve the quiet zones inside the label.
    for (surround, paper, ink) in [(255, 110, 0), (0, 255, 150)] {
        let mut pixels = vec![surround; w * h];
        for row in pixels.chunks_exact_mut(w).skip(52).take(56) {
            row[43..277].fill(paper);
            for (i, bit) in EAN13.bytes().enumerate() {
                if bit == b'1' {
                    row[65 + 2 * i..67 + 2 * i].fill(ink);
                }
            }
        }
        let image = GrayImage::new(&pixels, w, h, w).unwrap();
        let mut payload = [0; 13];
        let mut scratch = vec![0; auto::scratch_bytes(&config, w, h, payload.len()).unwrap()];
        let found = linear::decode(image, &config, &mut scratch, &mut payload).unwrap();
        assert_eq!((found.format, payload), (Format::Ean13, *b"4006381333931"));
        payload.fill(0);
        let found = auto::decode(
            image,
            &config,
            &mut scratch,
            &mut [0; core::SCRATCH_BYTES],
            &mut payload,
            &mut [Segment::EMPTY; 8],
        )
        .unwrap();
        assert_eq!(
            (found.format, payload),
            (auto::Format::Ean13, *b"4006381333931")
        );
    }
}
