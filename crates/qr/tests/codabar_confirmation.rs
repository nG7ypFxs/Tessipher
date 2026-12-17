#![cfg(feature = "linear")]

use tessipher::{auto, core, detect::Config, linear, GrayImage};

fn tracking_row(digits: &[u8]) -> Vec<u8> {
    // A start/stop and the ten digit masks in printed order, narrow:wide = 2:6.
    let digit_masks = [3, 6, 9, 96, 18, 66, 33, 36, 48, 72];
    let mut row = Vec::new();
    for mask in [26]
        .into_iter()
        .chain(digits.iter().map(|b| digit_masks[(b - b'0') as usize]))
        .chain([26])
    {
        if !row.is_empty() {
            row.extend([255; 2]);
        }
        for i in 0..7 {
            let width = if mask & (64 >> i) == 0 { 2 } else { 6 };
            let color = if i % 2 == 0 { 0 } else { 255 };
            row.resize(row.len() + width, color);
        }
    }
    row
}

#[test]
fn a_single_damaged_row_cannot_change_a_digit_or_end_the_number_early() {
    const TRACKING: &[u8] = b"486290651711";
    let normal = tracking_row(TRACKING);
    for replacement in [b"586290651711".as_slice(), b"48629065"] {
        let corrupt = tracking_row(replacement);
        // The false observation sits at the image center and would otherwise
        // take precedence over the complete tracking number on the intact rows.
        let left = 40 + normal.len() - corrupt.len();
        let width = 2 * left + corrupt.len();
        let mut pixels = vec![255; width * 96];
        for y in 16..80 {
            let row = if y == 48 { &corrupt } else { &normal };
            let x = y * width + left;
            pixels[x..x + row.len()].copy_from_slice(row);
        }
        let image = GrayImage::new(&pixels, width, 96, width).unwrap();
        let config = Config::<640, 96>::default();
        let mut payload = [0; 16];
        let mut scratch = vec![0; linear::scratch_bytes(width, 96).unwrap()];
        let d = linear::decode(image, &config, &mut scratch, &mut payload).unwrap();
        assert_eq!(d.format, linear::Format::Codabar);
        assert_eq!(&payload[..d.payload_len], TRACKING);
        let mut scratch = vec![0; auto::scratch_bytes(&config, width, 96, payload.len()).unwrap()];
        let d = auto::decode(
            image,
            &config,
            &mut scratch,
            &mut [0; core::SCRATCH_BYTES],
            &mut payload,
            &mut [core::Segment::EMPTY; 16],
        )
        .unwrap();
        assert_eq!(d.format, auto::Format::Codabar);
        assert_eq!(&payload[..d.payload_len], TRACKING);
    }
}

fn check_both(pixels: &[u8], width: usize, height: usize, expected: Option<&[u8]>) {
    let image = GrayImage::new(pixels, width, height, width).unwrap();
    let config = Config::<2048, 1024>::default();
    let mut payload = [0; 16];
    let mut scratch = vec![0; auto::scratch_bytes(&config, width, height, payload.len()).unwrap()];
    for automatic in [false, true] {
        let result = if automatic {
            auto::decode(
                image,
                &config,
                &mut scratch,
                &mut [0; core::SCRATCH_BYTES],
                &mut payload,
                &mut [core::Segment::EMPTY; 8],
            )
            .map(|found| found.payload_len)
        } else {
            linear::decode(image, &config, &mut scratch, &mut payload)
                .map(|found| found.payload_len)
        };
        assert_eq!(
            result.map(|len| &payload[..len]),
            expected.ok_or(tessipher::detect::Error::NotFound)
        );
    }
}

#[test]
fn upsampling_a_single_damaged_codabar_row_does_not_confirm_it() {
    for zoom in [1, 2, 4, 8] {
        let expanded = |data| {
            tracking_row(data)
                .into_iter()
                .step_by(2)
                .flat_map(|v| std::iter::repeat_n(v, zoom))
                .collect::<Vec<_>>()
        };
        let intact = expanded(b"486290651711");
        let corrupt = expanded(b"586290651711");
        let (margin, height) = (20 * zoom, 64 * zoom);
        let width = 2 * margin + intact.len();
        let mut pixels = vec![255; width * height];
        for y in 8 * zoom..56 * zoom {
            let row = if y / zoom == 32 { &corrupt } else { &intact };
            let start = y * width + margin;
            pixels[start..start + row.len()].copy_from_slice(row);
        }
        check_both(&pixels, width, height, Some(b"486290651711"));
    }
}

#[test]
fn a_stop_like_pattern_inside_codabar_requires_a_full_quiet_zone() {
    let mut row = tracking_row(b"564845");
    // Eight narrow white elements followed by more bars, as can occur when
    // resampling a longer symbol washes out an interior bar.
    row.extend([255; 16]);
    row.extend([0; 6]);
    let (width, height) = (row.len() + 80, 64);
    let mut pixels = vec![255; width * height];
    for y in 12..52 {
        let start = y * width + 40;
        pixels[start..start + row.len()].copy_from_slice(&row);
    }
    check_both(&pixels, width, height, None);
}

#[test]
fn ean_observations_must_agree_even_if_both_checksums_are_valid() {
    let bits = b"10100010110100111001100100100110100001001110101010100111010100001000100100100011101001011100101";
    let (width, height) = (256, 128);
    let mut pixels = vec![255; width * height];
    for y in 32..96 {
        for (i, &bit) in bits.iter().enumerate() {
            // On the central row the four damaged modules spell 4211234567894.
            let black = (bit == b'1') ^ (y == 64 && [5, 6, 12, 14].contains(&i));
            let x = y * width + 33 + 2 * i;
            pixels[x..x + 2].fill(if black { 0 } else { 255 });
        }
    }
    check_both(&pixels, width, height, Some(b"4901234567894"));
}

fn check_ean_rows(normal: &[u8], changed: &[u8], expected: Option<&[u8]>) {
    let width = 80 + normal.len();
    let height = 128;
    let mut pixels = vec![255; width * height];
    for y in 32..96 {
        let start = y * width + 40;
        pixels[start..start + normal.len()].copy_from_slice(if y == 64 { changed } else { normal });
    }
    check_both(&pixels, width, height, expected);
    for row in pixels.chunks_exact_mut(width) {
        row.reverse();
    }
    check_both(&pixels, width, height, expected);
}

fn render_runs(runs: &[u8]) -> Vec<u8> {
    runs.iter()
        .enumerate()
        .flat_map(|(i, &width)| std::iter::repeat_n(if i % 2 == 0 { 0 } else { 255 }, width.into()))
        .collect()
}

#[test]
fn half_module_edge_errors_do_not_confirm_another_ean8() {
    // EAN-8 96385074. Half-module shifts in digits 9 and 5 also satisfy the
    // checksum when their ambiguous widths are read as 0 and 4.
    let modules = concat!(
        "111", "3112", "1114", "1411", "1213", "11111", "1231", "3211", "1312", "1132", "111"
    )
    .as_bytes();
    let normal: Vec<_> = modules.iter().map(|b| (b - b'0') * 4).collect();
    let mut changed = normal.clone();
    changed[4] += 2;
    changed[6] -= 2;
    changed[25] -= 2;
    changed[27] += 2;
    check_ean_rows(
        &render_runs(&normal),
        &render_runs(&changed),
        Some(b"96385074"),
    );
}

#[test]
fn ean13_confirmation_requires_the_same_left_digit_parity() {
    // In 4222222123459 the second printed 2 uses G parity (2212).
    // A half-module shift makes that digit read as an L-parity 2 (2122).
    let modules = concat!(
        "111", "2122", "2212", "2122", "2122", "2212", "2212", "11111", "2221", "2122", "1411",
        "1132", "1231", "3112", "111"
    )
    .as_bytes();
    let normal: Vec<_> = modules.iter().map(|b| (b - b'0') * 4).collect();
    let mut ambiguous = normal.clone();
    ambiguous[8] -= 2;
    ambiguous[9] += 2;
    let normal = render_runs(&normal);
    check_ean_rows(&normal, &normal, Some(b"4222222123459"));
    check_ean_rows(&render_runs(&ambiguous), &normal, None);
}
