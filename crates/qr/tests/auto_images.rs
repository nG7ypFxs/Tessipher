#![cfg(feature = "linear")]

use tessipher::{
    auto::{self, Format},
    core::{Segment, SCRATCH_BYTES},
    detect::{Config, Error, GrayImage, Rect},
};

fn square(
    pixels: &mut [u8],
    stride: usize,
    x: usize,
    y: usize,
    scale: usize,
    side: usize,
    bits: &[u8],
) {
    for row in 0..side {
        for column in 0..side {
            let bit = row * side + column;
            if bits[bit / 8] & (128 >> (bit % 8)) != 0 {
                for dy in 0..scale {
                    let start = (y + row * scale + dy) * stride + x + column * scale;
                    pixels[start..start + scale].fill(0);
                }
            }
        }
    }
}

fn qr(pixels: &mut [u8], stride: usize, x: usize, y: usize, scale: usize) {
    square(
        pixels,
        stride,
        x,
        y,
        scale,
        21,
        include_bytes!("../../../fixtures/v1.bin"),
    );
}

// EAN-8 fixture, 96385074. Left and right digit patterns are in print order.
fn ean8(pixels: &mut [u8], stride: usize, x: usize, y: usize) {
    let bits = concat!(
        "101", "0001011", "0101111", "0111101", "0110111", "01010", "1001110", "1110010",
        "1000100", "1011100", "101"
    );
    for (i, b) in bits.bytes().enumerate() {
        if b == b'1' {
            for row in y..y + 40 {
                pixels[row * stride + x + i * 2..row * stride + x + i * 2 + 2].fill(0);
            }
        }
    }
}

fn run(
    image: GrayImage<'_>,
    config: &Config<512, 512>,
) -> Result<(auto::Detection, Vec<u8>), Error> {
    let mut payload = [0; 64];
    let mut scratch =
        vec![0; auto::scratch_bytes(config, image.width(), image.height(), payload.len())?];
    let found = auto::decode(
        image,
        config,
        &mut scratch,
        &mut [0; SCRATCH_BYTES],
        &mut payload,
        &mut [Segment::EMPTY; 16],
    )?;
    Ok((found, payload[..found.payload_len].to_vec()))
}

#[test]
fn aiming_across_formats_uses_roi_center_and_retains_winning_bytes() {
    let (w, h) = (400, 160);
    let mut pixels = vec![255; w * h];
    qr(&mut pixels, w, 64, 46, 3);
    ean8(&mut pixels, w, 193, 54);
    let config = Config::default();
    let image = GrayImage::new(&pixels, w, h, w).unwrap();
    // Both symbols remain in these differently centered ROIs.
    let left = image
        .sub_roi(Rect {
            x: 0,
            y: 0,
            width: 346,
            height: h,
        })
        .unwrap();
    let right = image
        .sub_roi(Rect {
            x: 22,
            y: 0,
            width: 378,
            height: h,
        })
        .unwrap();
    let (found, bytes) = run(left, &config).unwrap();
    assert_eq!(
        (found.format, bytes.as_slice()),
        (Format::Qr, b"TEST".as_slice())
    );
    let (found, bytes) = run(right, &config).unwrap();
    assert_eq!(
        (found.format, bytes.as_slice()),
        (Format::Ean8, b"96385074".as_slice())
    );
}

#[test]
fn smaller_central_qr_wins_over_the_larger_qr() {
    let (w, h) = (300, 220);
    let mut pixels = vec![255; w * h];
    qr(&mut pixels, w, 12, 16, 4);
    qr(&mut pixels, w, 118, 79, 3);
    let config = Config::default();
    let image = GrayImage::new(&pixels, w, h, w).unwrap();
    let (found, bytes) = run(image, &config).unwrap();
    assert_eq!(found.format, Format::Qr);
    assert_eq!(bytes, b"TEST");
    assert!(found.corners.iter().all(|p| p.x > 100.0));
}

#[test]
fn incomplete_qr_search_cannot_return_a_distant_linear_candidate() {
    let (w, h) = (300, 140);
    let mut pixels = vec![255; w * h];
    qr(&mut pixels, w, 180, 22, 3);
    ean8(&mut pixels, w, 20, 62);
    let image = GrayImage::new(&pixels, w, h, w).unwrap();
    let mut config = Config::default();
    let mut reads = 0;
    let mut scratch = vec![0; tessipher::linear::scratch_bytes(w, h).unwrap()];
    tessipher::linear::decode_with_stats(image, &config, &mut scratch, &mut [0; 64], &mut reads)
        .unwrap();
    config.max_pixel_reads = reads;
    assert_eq!(run(image, &config), Err(Error::PixelBudget));
}

#[cfg(feature = "micro-qr-detect")]
#[test]
fn micro_is_included_when_its_image_detector_is_enabled() {
    let corpus = include_bytes!("../../../fixtures/micro-segno.bin");
    let side = 11;
    let output_len = u16::from_le_bytes([corpus[8], corpus[9]]) as usize;
    let bits = &corpus[12 + output_len..];
    let (w, h) = (91, 87);
    let mut pixels = vec![255; w * h];
    square(&mut pixels, w, 24, 19, 4, side, bits);
    let image = GrayImage::new(&pixels, w, h, w).unwrap();
    let cfg = Config::<512, 512>::default();
    let (found, bytes) = run(image, &cfg).unwrap();
    assert_eq!(found.format, Format::MicroQr);
    assert_eq!(bytes, corpus[12..12 + output_len]);

    let mut scratch = vec![0; auto::scratch_bytes(&cfg, w, h, output_len).unwrap()];
    for (capacity, slots, error) in [
        (output_len - 1, 1, tessipher::core::Error::OutputTooSmall),
        (output_len, 0, tessipher::core::Error::SegmentsTooSmall),
    ] {
        assert_eq!(
            auto::decode(
                image,
                &cfg,
                &mut scratch,
                &mut [0; SCRATCH_BYTES],
                &mut vec![0; capacity],
                &mut [Segment::EMPTY; 1][..slots],
            ),
            Err(Error::Decode(error))
        );
    }
}

#[test]
fn completed_blank_search_and_exhausted_search_are_distinct() {
    let blank = [126; 128 * 64];
    let image = GrayImage::new(&blank, 128, 64, 128).unwrap();
    let mut config = Config::default();
    assert_eq!(run(image, &config), Err(Error::NotFound));
    config.max_pixel_reads = 1;
    assert_eq!(run(image, &config), Err(Error::PixelBudget));
}

#[test]
fn output_can_be_smaller_than_a_farther_linear_barcode() {
    let (w, h) = (310, 140);
    let mut pixels = vec![255; w * h];
    qr(&mut pixels, w, 120, 13, 2);
    ean8(&mut pixels, w, 164, 48);
    let image = GrayImage::new(&pixels, w, h, w).unwrap();
    let config = Config::<512, 512>::default();
    let mut scratch = vec![0; auto::scratch_bytes(&config, w, h, 4).unwrap()];
    let mut bytes = [0; 4];
    let found = auto::decode(
        image,
        &config,
        &mut scratch,
        &mut [0; SCRATCH_BYTES],
        &mut bytes,
        &mut [Segment::EMPTY; 8],
    )
    .unwrap();
    assert_eq!(found.format, Format::Qr);
    assert_eq!(&bytes, b"TEST");
}

#[test]
fn only_the_nearest_qr_determines_the_required_capacity() {
    let (w, h) = (320, 220);
    let long = include_bytes!("../../../fixtures/eci-fnc1-sa.bin");
    let cfg = Config::<512, 512>::default();
    for long_near in [false, true] {
        let mut pixels = vec![255; w * h];
        let (long_at, short_at) = if long_near {
            ((130, 80), (12, 12))
        } else {
            ((12, 12), (130, 80))
        };
        square(&mut pixels, w, long_at.0, long_at.1, 3, 21, long);
        qr(&mut pixels, w, short_at.0, short_at.1, 3);
        let image = GrayImage::new(&pixels, w, h, w).unwrap();
        for (mut out, mut seg, expected_error) in [
            (
                vec![0; 4],
                vec![Segment::EMPTY; 8],
                tessipher::core::Error::OutputTooSmall,
            ),
            (
                vec![0; 8],
                vec![Segment::EMPTY; 1],
                tessipher::core::Error::SegmentsTooSmall,
            ),
        ] {
            let mut work = vec![0; auto::scratch_bytes(&cfg, w, h, out.len()).unwrap()];
            let result = auto::decode(
                image,
                &cfg,
                &mut work,
                &mut [0; SCRATCH_BYTES],
                &mut out,
                &mut seg,
            );
            if long_near {
                assert_eq!(result, Err(Error::Decode(expected_error)));
            } else {
                let found = result.unwrap();
                assert_eq!(found.format, Format::Qr);
                assert_eq!(&out[..found.payload_len], b"TEST");
            }
        }
    }
}

#[cfg(feature = "micro-qr-detect")]
#[test]
fn linear_result_does_not_require_segment_storage_for_a_farther_micro_qr() {
    let (w, h) = (300, 160);
    let mut pixels = vec![255; w * h];
    let corpus = include_bytes!("../../../fixtures/micro-segno.bin");
    let output_len = u16::from_le_bytes([corpus[8], corpus[9]]) as usize;
    square(&mut pixels, w, 12, 14, 4, 11, &corpus[12 + output_len..]);
    ean8(&mut pixels, w, 98, 58);
    let image = GrayImage::new(&pixels, w, h, w).unwrap();
    let cfg = Config::<512, 512>::default();
    let mut out = [0; 8];
    let mut scratch = vec![0; auto::scratch_bytes(&cfg, w, h, out.len()).unwrap()];
    let found = auto::decode(
        image,
        &cfg,
        &mut scratch,
        &mut [0; SCRATCH_BYTES],
        &mut out,
        &mut [],
    )
    .unwrap();
    assert_eq!(found.format, Format::Ean8);
    assert_eq!(&out, b"96385074");
}

#[test]
fn rotated_two_tone_qr_fits_the_same_budget_at_different_intensities() {
    let data = include_bytes!("../../../fixtures/rotated-v2.pgm");
    let pixels = data.strip_prefix(b"P5\n360 360\n255\n").unwrap();
    let config = Config {
        max_pixel_reads: 2_000_000,
        ..Config::default()
    };
    for (dark, light) in [(25, 230), (0, 255), (45, 91)] {
        let mapped = pixels
            .iter()
            .map(|&p| match p {
                25 => dark,
                230 => light,
                _ => panic!("fixture gained a third intensity"),
            })
            .collect::<Vec<_>>();
        let (found, bytes) = run(GrayImage::new(&mapped, 360, 360, 360).unwrap(), &config).unwrap();
        assert_eq!(
            (found.format, bytes.as_slice()),
            (Format::Qr, b"TEST".as_slice())
        );
    }
}

fn assert_invalid_center_yields_to_qr(side: usize, packed: &[u8]) {
    let (w, h) = (320, 220);
    let mut pixels = vec![255; w * h];
    square(
        &mut pixels,
        w,
        (w - 3 * side) / 2,
        (h - 3 * side) / 2,
        3,
        side,
        packed,
    );
    qr(&mut pixels, w, 12, 12, 3);
    let image = GrayImage::new(&pixels, w, h, w).unwrap();
    let cfg = Config::<512, 512>::default();
    let mut scratch = vec![0; auto::scratch_bytes(&cfg, w, h, 16).unwrap()];
    // A short output, one segment slot, or ample space must select the same QR.
    for (bytes, slots) in [(4, 8), (16, 1), (16, 8)] {
        let mut output = [0; 16];
        let found = auto::decode(
            image,
            &cfg,
            &mut scratch,
            &mut [0; SCRATCH_BYTES],
            &mut output[..bytes],
            &mut [Segment::EMPTY; 8][..slots],
        )
        .unwrap();
        assert_eq!(found.format, Format::Qr);
        assert_eq!(&output[..found.payload_len], b"TEST");
    }
}

#[test]
fn malformed_central_qr_is_ignored_even_with_limited_storage() {
    // V1-L, mask 0: byte segments "ABCDE" and "F", reserved mode 6, valid ECC.
    assert_invalid_center_yields_to_qr(
        21,
        &[
            0xfe, 0x2b, 0xfc, 0x12, 0x90, 0x6e, 0xaa, 0xbb, 0x74, 0xa5, 0xdb, 0xa2, 0xae, 0xc1,
            0x29, 0x07, 0xfa, 0xaf, 0xe0, 0x1a, 0x00, 0xef, 0xae, 0x24, 0xcd, 0x8e, 0x80, 0x9a,
            0x67, 0x9a, 0xea, 0x02, 0xea, 0xba, 0x80, 0x4a, 0x2b, 0xfb, 0xab, 0x70, 0x56, 0xa0,
            0xba, 0xca, 0xbd, 0xd3, 0xa8, 0xae, 0xaa, 0xeb, 0x05, 0x68, 0x2f, 0xee, 0xbb, 0x80,
        ],
    );
}

#[cfg(feature = "micro-qr-detect")]
#[test]
fn malformed_central_micro_qr_is_ignored_even_with_limited_storage() {
    // M4-L, mask 0: byte segments "ABCDE" and "F", reserved mode 6, valid ECC.
    assert_invalid_center_yields_to_qr(
        17,
        &[
            0xfe, 0xaa, 0xc1, 0x42, 0xee, 0x9f, 0xf7, 0x50, 0x8b, 0xa7, 0xec, 0x14, 0x27, 0xfb,
            0xfe, 0x00, 0x08, 0x97, 0x7a, 0x85, 0x82, 0xa7, 0xdf, 0xe0, 0x70, 0x08, 0xc7, 0xa8,
            0x34, 0x2a, 0x0d, 0xfa, 0xd4, 0x08, 0x8e, 0xe4, 0x80,
        ],
    );
}

#[test]
fn qr_work_limits_still_allow_a_provably_centered_barcode() {
    let (w, h) = (480, 320);
    let mut pixels = vec![255; w * h];
    for (x, y) in [(218, 83), (215, 195), (80, 65)] {
        qr(&mut pixels, w, x, y, 2);
    }
    let mut off_center = pixels.clone();
    ean8(&mut pixels, w, 173, 140);
    ean8(&mut off_center, w, 176, 140);
    for (config, expected) in [
        (Config::default(), Error::RetryBudget),
        (
            Config {
                max_finders: 3,
                ..Config::default()
            },
            Error::FinderCapacity,
        ),
        (
            Config {
                max_candidates: 1,
                ..Config::default()
            },
            Error::CandidateBudget,
        ),
        // The QR range scan needs the whole frame. The unused part of this
        // budget still suffices for the central barcode's scan and geometry.
        (
            Config {
                max_pixel_reads: 3_000,
                ..Config::default()
            },
            Error::PixelBudget,
        ),
    ] {
        let (hit, bytes) = run(GrayImage::new(&pixels, w, h, w).unwrap(), &config).unwrap();
        assert_eq!(hit.format, Format::Ean8);
        assert_eq!(bytes, b"96385074");
        let other = run(GrayImage::new(&off_center, w, h, w).unwrap(), &config);
        assert_eq!(other, Err(expected));
    }
}

#[test]
fn a_valid_far_qr_uses_one_attempt_even_when_its_storage_is_too_small() {
    let (w, h) = (320, 280);
    let mut pixels = vec![255; w * h];
    square(
        &mut pixels,
        w,
        20,
        8,
        4,
        21,
        include_bytes!("../../../fixtures/eci-fnc1-sa.bin"),
    );
    qr(&mut pixels, w, 130, 123, 3);
    let image = GrayImage::new(&pixels, w, h, w).unwrap();
    let config = Config::<512, 512> {
        max_retries: 2,
        ..Config::default()
    };
    for (capacity, slots) in [(64, 8), (4, 8), (64, 1)] {
        let mut scratch = vec![0; auto::scratch_bytes(&config, w, h, capacity).unwrap()];
        let mut bytes = vec![0; capacity];
        let hit = auto::decode(
            image,
            &config,
            &mut scratch,
            &mut [0; SCRATCH_BYTES],
            &mut bytes,
            &mut [Segment::EMPTY; 8][..slots],
        )
        .unwrap();
        assert_eq!(
            (hit.format, &bytes[..hit.payload_len]),
            (Format::Qr, b"TEST".as_slice())
        );
    }
}
