//! Time one reader on a P5 Gray8 image and check the expected format and payload.
use std::{hint::black_box, time::Instant};
use tessipher::{core, detect, DetectionMode, GrayImage, SamplingStrategy, Segment};

fn main() -> Result<(), String> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [mode, path, expected_format, expected_hex] = args.as_slice() else {
        return Err("usage: symbol_bench direct|fast|linear|auto FILE.pgm Qr|MicroQr|Ean13|Ean8|Codabar|None HEX".into());
    };
    let expected = if expected_hex.is_ascii() && expected_hex.len() % 2 == 0 {
        expected_hex
            .as_bytes()
            .chunks_exact(2)
            .map(|pair| {
                u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16)
                    .map_err(|_| "invalid hex payload")
            })
            .collect::<Result<Vec<_>, _>>()?
    } else {
        return Err("invalid hex payload".into());
    };
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut header = data.splitn(4, |b| *b == b'\n');
    if header.next() != Some(b"P5") {
        return Err("expected binary P5 PGM".into());
    }
    let dimensions = std::str::from_utf8(header.next().ok_or("missing dimensions")?)
        .map_err(|e| e.to_string())?
        .split_whitespace()
        .map(str::parse::<usize>)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    let &[width, height] = dimensions.as_slice() else {
        return Err("expected width and height".into());
    };
    if header.next() != Some(b"255") {
        return Err("expected Gray8".into());
    }
    let image = GrayImage::new(header.next().ok_or("missing pixels")?, width, height, width)
        .map_err(|e| format!("{e:?}"))?;
    let config = detect::DefaultConfig::default();
    let mut payload = [0; 256];
    let policy = if mode == "fast" {
        DetectionMode::Fast
    } else {
        DetectionMode::Direct
    };
    let (scratch_bytes, qr_work) = match mode.as_str() {
        "direct" | "fast" => (config.scratch_bytes_for_mode(policy, width, height), true),
        #[cfg(feature = "linear")]
        "linear" => (tessipher::linear::scratch_bytes(width, height), false),
        #[cfg(feature = "linear")]
        "auto" => (
            tessipher::auto::scratch_bytes(&config, width, height, payload.len()),
            true,
        ),
        _ => return Err(format!("reader is unavailable: {mode}")),
    };
    let mut scratch = vec![0; scratch_bytes.map_err(|e| format!("{e:?}"))?];
    let mut core = vec![0; if qr_work { core::SCRATCH_BYTES } else { 0 }];
    let mut segments = vec![Segment::EMPTY; if qr_work { 64 } else { 0 }];
    let storage =
        scratch.len() + core.len() + std::mem::size_of_val(segments.as_slice()) + payload.len();
    let mut samples = Vec::with_capacity(100);
    let (mut correct, mut incomplete, mut wrong, mut failed) = (0, 0, 0, 0);
    let mut last = String::new();
    for iteration in 0..110 {
        let start = Instant::now();
        let result = match mode.as_str() {
            #[cfg(feature = "linear")]
            "linear" => {
                tessipher::linear::decode(image, &config, &mut scratch, &mut payload).map(|d| {
                    (
                        match d.format {
                            tessipher::linear::Format::Codabar => "Codabar",
                            tessipher::linear::Format::Ean8 => "Ean8",
                            tessipher::linear::Format::Ean13 => "Ean13",
                        },
                        d.payload_len,
                    )
                })
            }
            #[cfg(feature = "linear")]
            "auto" => tessipher::auto::decode(
                image,
                &config,
                &mut scratch,
                &mut core,
                &mut payload,
                &mut segments,
            )
            .map(|d| {
                (
                    match d.format {
                        tessipher::auto::Format::Qr => "Qr",
                        tessipher::auto::Format::MicroQr => "MicroQr",
                        tessipher::auto::Format::Codabar => "Codabar",
                        tessipher::auto::Format::Ean8 => "Ean8",
                        tessipher::auto::Format::Ean13 => "Ean13",
                    },
                    d.payload_len,
                )
            }),
            _ => detect::decode_with_mode(
                image,
                &config,
                policy,
                SamplingStrategy::Center,
                &mut scratch,
                &mut core,
                &mut payload,
                &mut segments,
                &mut detect::Stats::default(),
            )
            .map(|d| ("Qr", d.decoded.payload_len)),
        };
        let elapsed = start.elapsed();
        if iteration < 10 {
            continue;
        }
        samples.push(elapsed.as_secs_f64() * 1e6);
        match black_box(result) {
            Ok((format, len)) => {
                if format == expected_format && expected == payload[..len] {
                    correct += 1;
                } else {
                    wrong += 1;
                }
                if iteration == 109 {
                    last = format!("{format} {:?}", &payload[..len]);
                }
            }
            Err(error) => {
                match error {
                    detect::Error::NotFound if expected_format == "None" => correct += 1,
                    detect::Error::PixelBudget
                    | detect::Error::CandidateBudget
                    | detect::Error::RetryBudget
                    | detect::Error::FinderCapacity => incomplete += 1,
                    _ => failed += 1,
                }
                if iteration == 109 {
                    last = format!("{error:?}");
                }
            }
        }
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "{mode}\t{path}\t{:.2}\t{:.2}\t{storage}\t{correct}\t{incomplete}\t{wrong}\t{failed}\t{last}",
        samples[49], samples[94]
    );
    Ok(())
}
