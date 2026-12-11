#![cfg(feature = "linear")]

use tessipher::{auto, core, linear, Config, GrayImage, Segment};

const JAN: &[u8] =
    b"10100010110100111001100100100110100001001110101010100111010100001000100100100011101001011100101";
const EAN8: &[u8] = b"1010001011010111101111010110111010101001110111001010001001011100101";

fn check_readers(pixels: &[u8], width: usize, height: usize, expected: &[u8]) {
    let config = Config::<536, 536>::default();
    let image = GrayImage::new(pixels, width, height, width).unwrap();
    let mut output = [0; 16];
    let mut scratch = vec![0; auto::scratch_bytes(&config, width, height, output.len()).unwrap()];
    let linear = linear::decode(image, &config, &mut scratch, &mut output).unwrap();
    assert_eq!(&output[..linear.payload_len], expected);
    output.fill(0);
    let automatic = auto::decode(
        image,
        &config,
        &mut scratch,
        &mut [0; core::SCRATCH_BYTES],
        &mut output,
        &mut [Segment::EMPTY; 4],
    )
    .unwrap();
    assert_eq!(&output[..automatic.payload_len], expected);
}

#[test]
fn jan_crossing_a_global_threshold_in_the_middle_of_the_symbol() {
    let (width, height) = (320, 160);
    for surround in [0, 255] {
        for reverse in [false, true] {
            let mut pixels = vec![surround; width * height];
            for row in pixels.chunks_exact_mut(width).skip(48).take(64) {
                for (i, pixel) in row[45..275].iter_mut().enumerate() {
                    let position = if reverse { 229 - i } else { i };
                    let shade = 110 + (35 * position / 229) as u8;
                    let (ink, paper) = if surround == 255 {
                        (0, shade)
                    } else {
                        (shade, 255)
                    };
                    let bar = (20..210).contains(&i) && JAN[(i - 20) / 2] == b'1';
                    *pixel = if bar { ink } else { paper };
                }
            }
            check_readers(&pixels, width, height, b"4901234567894");
        }
    }
}

#[test]
fn centered_shaded_jan_wins_over_an_adjacent_high_contrast_ean8() {
    let (width, height) = (536, 128);
    for (background, ink, paper, gradient, stripe) in [
        (255, 150, 200, 0, false),
        (0, 55, 105, 0, false),
        (255, 150, 200, 0, true),
        (0, 48, 113, 54, false),
    ] {
        let mut pixels = vec![background; width * height];
        for row in pixels.chunks_exact_mut(width).skip(40).take(48) {
            row[..153].fill(255);
            for (i, &bit) in EAN8.iter().enumerate() {
                if bit == b'1' {
                    row[15 + 2 * i..17 + 2 * i].fill(0);
                }
            }
            for (i, pixel) in row[153..383].iter_mut().enumerate() {
                let bar = (20..210).contains(&i) && JAN[(i - 20) / 2] == b'1';
                *pixel = if bar { ink } else { paper } + (gradient * i / 229) as u8;
            }
            if stripe {
                row[425..428].fill(200);
            }
        }
        check_readers(&pixels, width, height, b"4901234567894");
        for row in pixels.chunks_exact_mut(width) {
            row.reverse();
        }
        check_readers(&pixels, width, height, b"4901234567894");
    }
}

#[test]
fn a_short_shadow_preserves_the_central_code_when_a_neighbor_appears() {
    check_shaded_pair(0, [76, 141], 16, (38..62, -19), 0, 0..536);
}

#[test]
fn separate_labels_keep_their_own_ink_and_paper_levels() {
    // The bright label at the left can hide the central label entirely.
    check_shaded_pair(0, [42, 128], 17, (5..41, 14), 0, 0..536);
    // The far margin can extend into the bright frame background, or contain
    // part of the paper gradient needed to place the digit edges correctly.
    check_shaded_pair(255, [164, 214], -33, (162..198, 31), 0, 0..536);
    check_shaded_pair(255, [159, 196], 16, (136..148, -32), 0, 0..536);
}

#[test]
fn tightly_cropped_symbols_do_not_need_a_long_global_run() {
    check_shaded_pair(255, [64, 154], 51, (48..66, -28), 4, 1..380);
}

fn check_shaded_pair(
    background: u8,
    [ink, paper]: [i32; 2],
    gradient: i32,
    (patch, offset): (std::ops::Range<i32>, i32),
    shear: i32,
    crop: std::ops::Range<usize>,
) {
    let (width, height) = (536, 32);
    let mut pixels = vec![background; width * height];
    let cropped = |pixels: &[u8]| -> Vec<u8> {
        pixels
            .chunks_exact(width)
            .flat_map(|row| row[crop.clone()].iter().copied())
            .collect()
    };
    for (y, row) in pixels.chunks_exact_mut(width).enumerate().skip(1).take(30) {
        let shift = ((y as f32 - 16.0) * shear as f32 / 64.0).round_ties_even() as i32;
        for pos in -20..210 {
            let bar = (0..190).contains(&pos) && JAN[pos as usize / 2] == b'1';
            let ramp = (gradient as f32 * (pos - 95) as f32 / 190.0).round_ties_even() as i32;
            let local = if patch.contains(&pos) { offset } else { 0 };
            row[(173 + pos + shift) as usize] =
                ((if bar { ink } else { paper }) + ramp + local) as u8;
        }
    }
    check_readers(&cropped(&pixels), crop.len(), height, b"4901234567894");
    for row in pixels.chunks_exact_mut(width).skip(1).take(30) {
        row[..153].fill(255);
        for (i, &bit) in EAN8.iter().enumerate() {
            if bit == b'1' {
                row[13 + 2 * i..15 + 2 * i].fill(0);
            }
        }
    }
    let mut mixed = cropped(&pixels);
    check_readers(&mixed, crop.len(), height, b"4901234567894");
    for row in mixed.chunks_exact_mut(crop.len()) {
        row.reverse();
    }
    check_readers(&mixed, crop.len(), height, b"4901234567894");
}

#[test]
fn a_slanted_jan_remains_nearest_across_a_lighting_gradient() {
    let (width, height) = (536, 84);
    let mut pixels = vec![255; width * height];
    for y in 10..height - 10 {
        let shear = ((y as f32 - 41.5) * 10.0 / 64.0).round() as i32;
        let index = |x: i32| y * width + (x + shear) as usize;
        for (i, &bit) in EAN8.iter().enumerate() {
            if bit == b'1' {
                let x = index(12 + 2 * i as i32);
                pixels[x..x + 2].fill(0);
            }
        }
        for x in 157..379 {
            let pos = x - 173;
            let bar = (0..190).contains(&pos) && JAN[pos as usize / 2] == b'1';
            let ramp = (45.0 * (pos - 95) as f32 / 190.0).round_ties_even() as i32;
            let stripe = 5 * ((y / 4) % 2) as i32;
            pixels[index(x)] = ((if bar { 115 } else { 180 }) + ramp + stripe) as u8;
        }
    }
    check_readers(&pixels, width, height, b"4901234567894");
    let rotated: Vec<_> = (0..width)
        .flat_map(|x| pixels[x..].iter().step_by(width).rev().copied())
        .collect();
    check_readers(&rotated, height, width, b"4901234567894");
}

#[test]
fn blurred_codabar_on_a_dim_label_with_a_bright_border() {
    // D012589B, integrated over pixels with 1.05 px narrow elements.
    let mut bars = Vec::new();
    let mut edge: f64 = 12.125;
    for mask in [14, 3, 6, 9, 66, 48, 72, 41] {
        for i in 0..7 {
            let next = edge
                + if mask & (64 >> i) != 0 {
                    2.7 * 1.05
                } else {
                    1.05
                };
            if i % 2 == 0 {
                bars.push((edge, next));
            }
            edge = next;
        }
        edge += 1.05;
    }
    let width = 174;
    let raw: Vec<_> = (0..124)
        .map(|x| {
            let x = x as f64;
            let ink: f64 = bars
                .iter()
                .map(|&(a, b)| ((x + 1.0).min(b) - x.max(a)).max(0.0))
                .sum();
            (232.0 - 210.0 * ink.min(1.0)).round()
        })
        .collect();
    for level in [100.0, 180.0] {
        let mut pixels = vec![255; width * 61];
        let gray = |v: f64| (v * level / 255.0).round() as u8;
        for row in pixels.chunks_exact_mut(width).skip(25).take(11) {
            row[25..149].fill(gray(232.0));
        }
        for row in pixels.chunks_exact_mut(width).skip(27).take(7) {
            for (i, p) in row[25..149].iter_mut().enumerate() {
                let smooth = (0.84 * raw[i]
                    + 0.08 * (raw[i.saturating_sub(1)] + raw[(i + 1).min(123)]))
                .round();
                *p = gray(smooth);
            }
        }
        check_readers(&pixels, width, 61, b"012589");
    }
}
