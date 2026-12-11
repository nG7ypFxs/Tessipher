#![cfg(feature = "linear")]

use tessipher::{auto, core::SCRATCH_BYTES, detect::Point, linear, Config, GrayImage, Segment};

const SIDE: usize = 240;
// The first symbol is EAN-8 96385074. The second is EAN-13 4901234567894.
const EAN8: &[u8] = b"1010001011010111101111010110111010101001110111001010001001011100101";
const EAN13: &[u8] =
    b"10100010110100111001100100100110100001001110101010100111010100001000100100100011101001011100101";

#[test]
fn adjacent_symbols_keep_their_own_extents_when_aiming() {
    let config = Config::<SIDE, SIDE>::default();
    let mut output = [0; 13];
    let mut scratch = vec![0; auto::scratch_bytes(&config, SIDE, SIDE, output.len()).unwrap()];
    let mut core = [0; SCRATCH_BYTES];
    let mut segments = [Segment::EMPTY; 4];
    // Both gaps are smaller than the height crossed by a ±15° scanline.
    for (transpose, y8, y13) in [
        (false, 44, 114),
        (true, 44, 114),
        (false, 51, 113),
        (true, 51, 113),
    ] {
        let mut pixels = vec![255; SIDE * SIDE];
        for (bits, rows) in [(EAN8, y8..y8 + 60), (EAN13, y13..y13 + 46)] {
            let left = SIDE / 2 - bits.len();
            for y in rows {
                for x in left..left + bits.len() * 2 {
                    if bits[(x - left) / 2] == b'1' {
                        let index = if transpose {
                            x * SIDE + y
                        } else {
                            y * SIDE + x
                        };
                        pixels[index] = 0;
                    }
                }
            }
        }
        let image = GrayImage::new(&pixels, SIDE, SIDE, SIDE).unwrap();
        let linear = linear::decode(image, &config, &mut scratch, &mut output).unwrap();
        assert_eq!(linear.format, linear::Format::Ean13);
        assert_eq!(&output[..linear.payload_len], b"4901234567894");
        let automatic = auto::decode(
            image,
            &config,
            &mut scratch,
            &mut core,
            &mut output,
            &mut segments,
        )
        .unwrap();
        assert_eq!(automatic.format, auto::Format::Ean13);
        assert_eq!(&output[..automatic.payload_len], b"4901234567894");
        for corners in [linear.corners, automatic.corners] {
            let heights = corners.map(|p: Point| if transpose { p.x } else { p.y });
            let top = y13 as f32 + 0.5;
            let bottom = top + 45.0;
            assert!(
                heights
                    .iter()
                    .all(|&v| (v - top).abs() <= 1.0 || (v - bottom).abs() <= 1.0),
                "{corners:?}"
            );
            assert!((heights.iter().sum::<f32>() / 4.0 - (top + bottom) / 2.0).abs() <= 1.0);
        }
    }
}
