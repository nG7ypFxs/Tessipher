//! Feature-gated C image readers for linear and mixed-format scanning.

use super::{
    bytes, bytes_mut, config, detect, disjoint, qcore, range, segments_mut, status, QrConfig,
    QrSegment, QrSymbolResult, MAX_HEIGHT, MAX_WIDTH,
};
use tessipher::{auto, linear};

const QR: u32 = 1;
const MICRO_QR: u32 = 2;
const EAN13: u32 = 3;
const EAN8: u32 = 4;
const CODABAR: u32 = 5;

fn symbol(format: u32, payload_len: usize, [a, b, c, d]: [detect::Point; 4]) -> QrSymbolResult {
    QrSymbolResult {
        format,
        payload_len,
        corner0_x: a.x,
        corner0_y: a.y,
        corner1_x: b.x,
        corner1_y: b.y,
        corner2_x: c.x,
        corner2_y: c.y,
        corner3_x: d.x,
        corner3_y: d.y,
    }
}

fn check_dimensions(width: usize, height: usize) -> Result<(), i32> {
    if width == 0 || height == 0 {
        return Err(status(detect::Error::InvalidImage));
    }
    if width > MAX_WIDTH || height > MAX_HEIGHT {
        return Err(status(detect::Error::ImageTooLarge));
    }
    Ok(())
}

/// Queries the byte-aligned workspace needed for linear-only decoding at these dimensions.
/// # Safety
/// `out` must name one aligned, live, exclusively writable `size_t`.
#[no_mangle]
pub unsafe extern "C" fn qr_linear_scratch_bytes(
    width: usize,
    height: usize,
    out: *mut usize,
) -> i32 {
    let run = || {
        range(out, 1)?;
        check_dimensions(width, height)?;
        let count = linear::scratch_bytes(width, height).map_err(status)?;
        unsafe { out.write(count) };
        Ok(())
    };
    run().err().unwrap_or(0)
}

/// Queries the byte-aligned detector workspace for automatic decoding, sized for the
/// supplied dimensions and payload capacity. Core and segment storage are separate.
/// # Safety
/// `c` and `out` must name disjoint, live, aligned objects. The configuration
/// must be initialized and immutable and the output exclusively writable.
#[no_mangle]
pub unsafe extern "C" fn qr_auto_scratch_bytes(
    c: *const QrConfig,
    width: usize,
    height: usize,
    payload_capacity: usize,
    out: *mut usize,
) -> i32 {
    let run = || {
        disjoint(&[range(c, 1)?, range(out, 1)?])?;
        check_dimensions(width, height)?;
        let cfg = config(unsafe { c.read() });
        let count = auto::scratch_bytes(&cfg, width, height, payload_capacity).map_err(status)?;
        unsafe { out.write(count) };
        Ok(())
    };
    run().err().unwrap_or(0)
}

/// Reads the linear barcode nearest the center of a borrowed Gray8 image.
/// Size the byte workspace with [`qr_linear_scratch_bytes`]. The result is written
/// only on success. Budget failure leaves the selected symbol unresolved.
/// # Safety
/// Each span must meet the allocation, initialization, alignment, exclusivity
/// and disjointness requirements of [`crate::qr_decode_gray`]. `out` must name
/// one aligned writable [`QrSymbolResult`]. A zero-length byte span may be null.
#[allow(clippy::too_many_arguments)]
#[no_mangle]
pub unsafe extern "C" fn qr_decode_linear_gray(
    c: *const QrConfig,
    max_pixel_reads: usize,
    pixels: *const u8,
    pixels_len: usize,
    width: usize,
    height: usize,
    stride: usize,
    scratch: *mut u8,
    scratch_len: usize,
    payload: *mut u8,
    payload_capacity: usize,
    out: *mut QrSymbolResult,
) -> i32 {
    let run = || {
        disjoint(&[
            range(c, 1)?,
            range(pixels, pixels_len)?,
            range(scratch, scratch_len)?,
            range(payload, payload_capacity)?,
            range(out, 1)?,
        ])?;
        let image =
            detect::GrayImage::new(unsafe { bytes(pixels, pixels_len) }, width, height, stride)
                .map_err(status)?;
        let mut cfg = config(unsafe { c.read() });
        cfg.max_pixel_reads = max_pixel_reads;
        let d = linear::decode(
            image,
            &cfg,
            unsafe { bytes_mut(scratch, scratch_len) },
            unsafe { bytes_mut(payload, payload_capacity) },
        )
        .map_err(status)?;
        let format = match d.format {
            linear::Format::Ean13 => EAN13,
            linear::Format::Ean8 => EAN8,
            linear::Format::Codabar => CODABAR,
        };
        unsafe { out.write(symbol(format, d.payload_len, d.corners)) };
        Ok(())
    };
    run().err().unwrap_or(0)
}

/// Reads the nearest symbol across the enabled image formats. Size the detector
/// workspace with [`qr_auto_scratch_bytes`], and core and segments with
/// [`crate::qr_memory`]. Segments serve as temporary QR decoding storage.
/// The reported payload is ready to consume only on success.
/// # Safety
/// The pointer, allocation, initialization and exclusivity requirements of
/// [`crate::qr_decode_gray`] apply to all spans. `out` must name one aligned,
/// exclusively writable [`QrSymbolResult`].
#[allow(clippy::too_many_arguments)]
#[no_mangle]
pub unsafe extern "C" fn qr_decode_auto_gray(
    c: *const QrConfig,
    max_pixel_reads: usize,
    pixels: *const u8,
    pixels_len: usize,
    width: usize,
    height: usize,
    stride: usize,
    scratch: *mut u8,
    scratch_len: usize,
    core: *mut u8,
    core_len: usize,
    payload: *mut u8,
    payload_capacity: usize,
    segments: *mut QrSegment,
    segment_capacity: usize,
    out: *mut QrSymbolResult,
) -> i32 {
    let run = || {
        if segment_capacity > qcore::MAX_SEGMENTS {
            return Err(1);
        }
        disjoint(&[
            range(c, 1)?,
            range(pixels, pixels_len)?,
            range(scratch, scratch_len)?,
            range(core, core_len)?,
            range(payload, payload_capacity)?,
            range(segments, segment_capacity)?,
            range(out, 1)?,
        ])?;
        let image =
            detect::GrayImage::new(unsafe { bytes(pixels, pixels_len) }, width, height, stride)
                .map_err(status)?;
        let mut cfg = config(unsafe { c.read() });
        cfg.max_pixel_reads = max_pixel_reads;
        let d = auto::decode_with_sampling(
            image,
            &cfg,
            super::gray::sampling(super::gray::QR_DEFAULT_SAMPLING_STRATEGY)?,
            unsafe { bytes_mut(scratch, scratch_len) },
            unsafe { bytes_mut(core, core_len) },
            unsafe { bytes_mut(payload, payload_capacity) },
            unsafe { segments_mut(segments, segment_capacity) },
        )
        .map_err(status)?;
        let format = match d.format {
            auto::Format::Qr => QR,
            auto::Format::MicroQr => MICRO_QR,
            auto::Format::Ean13 => EAN13,
            auto::Format::Ean8 => EAN8,
            auto::Format::Codabar => CODABAR,
        };
        unsafe { out.write(symbol(format, d.payload_len, d.corners)) };
        Ok(())
    };
    run().err().unwrap_or(0)
}
