//! Host-only example. The library itself neither allocates nor reads files.
use tessipher::{core, detect};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .ok_or("usage: read_pgm FILE.pgm [qr|linear|auto] (P5, maxval255, no comments)")?;
    let mode = args.next().unwrap_or_else(|| "qr".into());
    if args.next().is_some() {
        return Err("expected at most one reader name".into());
    }
    let data = std::fs::read(path)?;
    let mut split = data.splitn(4, |b| *b == b'\n');
    if split.next() != Some(b"P5".as_slice()) {
        return Err("P5 required".into());
    }
    let dims = std::str::from_utf8(split.next().ok_or("dimensions")?)?;
    let mut dims = dims.split_whitespace();
    let w = dims.next().ok_or("width")?.parse()?;
    let h = dims.next().ok_or("height")?.parse()?;
    if split.next() != Some(b"255".as_slice()) {
        return Err("maxval255 required".into());
    }
    let pixels = split.next().ok_or("pixels")?;
    let cfg = detect::DefaultConfig::default();
    let mut out = vec![0; core::MAX_PAYLOAD_BYTES];
    let img = detect::GrayImage::new(pixels, w, h, w).map_err(|e| format!("{e:?}"))?;
    #[cfg(feature = "linear")]
    if mode == "linear" {
        let size = tessipher::linear::scratch_bytes(w, h).map_err(|e| format!("{e:?}"))?;
        let result = tessipher::linear::decode(img, &cfg, &mut vec![0; size], &mut out)
            .map_err(|e| format!("{e:?}"))?;
        print_symbol(result, &out[..result.payload_len]);
        return Ok(());
    }
    let mut cs = vec![0; core::SCRATCH_BYTES];
    let mut seg = vec![core::Segment::EMPTY; core::MAX_SEGMENTS];
    #[cfg(feature = "linear")]
    if mode == "auto" {
        let size =
            tessipher::auto::scratch_bytes(&cfg, w, h, out.len()).map_err(|e| format!("{e:?}"))?;
        let result =
            tessipher::auto::decode(img, &cfg, &mut vec![0; size], &mut cs, &mut out, &mut seg)
                .map_err(|e| format!("{e:?}"))?;
        print_symbol(result, &out[..result.payload_len]);
        return Ok(());
    }
    if mode != "qr" {
        return Err("use qr, or enable the linear feature for linear and auto".into());
    }
    let mut ds = vec![0; cfg.scratch_bytes().map_err(|e| format!("{e:?}"))?];
    let result = detect::decode(img, &cfg, &mut ds, &mut cs, &mut out, &mut seg)
        .map_err(|e| format!("{e:?}"))?;
    println!(
        "{result:?}\npayload bytes: {:?}",
        &out[..result.decoded.payload_len]
    );
    Ok(())
}

#[cfg(feature = "linear")]
fn print_symbol(result: impl std::fmt::Debug, bytes: &[u8]) {
    println!("{result:?}");
    if bytes.iter().all(u8::is_ascii_graphic) {
        println!("payload: {}", std::str::from_utf8(bytes).unwrap());
    } else {
        println!("payload bytes: {bytes:?}");
    }
}
