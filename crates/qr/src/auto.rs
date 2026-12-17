//! Aim at one symbol in a Gray8 image, across enabled QR and linear formats.

use crate::core::{Segment, SCRATCH_BYTES};
use crate::detect::{Config, Error, GrayImage, PixelBudget, Point, SamplingStrategy};
use crate::linear;

/// Decoded symbol format. Micro QR detection requires `micro-qr-detect`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// QR Model 2, versions 1–40.
    Qr,
    /// Micro QR, versions M1–M4.
    MicroQr,
    /// EAN-13, including JAN-13.
    Ean13,
    /// EAN-8, including JAN-8.
    Ean8,
    /// Codabar, also called NW-7.
    Codabar,
}

/// One symbol selected by proximity to the center of the supplied image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Detection {
    /// Recognized encoding.
    pub format: Format,
    /// Valid prefix of the caller's payload buffer, in bytes.
    pub payload_len: usize,
    /// ROI-relative corners, in perimeter order.
    pub corners: [Point; 4],
}

/// Detector workspace for the given image and output buffer length, in bytes.
/// The separate core workspace needs [`SCRATCH_BYTES`] bytes. Segment storage
/// is temporary and is required by the QR decoder.
pub fn scratch_bytes<const W: usize, const H: usize>(
    config: &Config<W, H>,
    width: usize,
    height: usize,
    output_capacity: usize,
) -> Result<usize, Error> {
    let qr = config.scratch_bytes()?;
    if width > W || height > H {
        return Err(Error::ImageTooLarge);
    }
    let linear = linear::scratch_bytes(width, height)?;
    qr.max(linear)
        .checked_add(output_capacity)
        .ok_or(Error::InvalidConfig)
}

pub(crate) struct Selection<'a> {
    center: Point,
    distance: f32,
    best: Result<Detection, Error>,
    saved: &'a mut [u8],
}

impl Selection<'_> {
    fn distance_to(&self, corners: [Point; 4]) -> f32 {
        let x = corners.iter().map(|p| p.x).sum::<f32>() * 0.25 - self.center.x;
        let y = corners.iter().map(|p| p.y).sum::<f32>() * 0.25 - self.center.y;
        x * x + y * y
    }

    pub(crate) fn closer(&self, corners: [Point; 4]) -> bool {
        self.distance_to(corners) < self.distance
    }

    // Some(()) stops alternative projections for this finder set. A valid
    // payload that did not fit establishes the projection just as reliably.
    pub(crate) fn record_qr(
        &mut self,
        format: Format,
        corners: [Point; 4],
        length: Result<Option<usize>, Error>,
        bytes: &[u8],
    ) -> Result<Option<()>, Error> {
        match length {
            Ok(Some(payload_len)) => self.offer(
                Detection {
                    format,
                    payload_len,
                    corners,
                },
                bytes,
            ),
            Ok(None) => return Ok(None),
            Err(
                error @ Error::Decode(
                    crate::core::Error::OutputTooSmall | crate::core::Error::SegmentsTooSmall,
                ),
            ) => {
                self.distance = self.distance_to(corners);
                self.best = Err(error);
            }
            Err(error) => return Err(error),
        }
        Ok(Some(()))
    }

    pub(crate) fn centered(&self) -> bool {
        self.distance == 0.0
    }

    pub(crate) fn offer(&mut self, found: Detection, bytes: &[u8]) {
        let distance = self.distance_to(found.corners);
        if distance < self.distance {
            self.distance = distance;
            self.best = Ok(found);
            if found.payload_len <= self.saved.len() {
                self.saved[..found.payload_len].copy_from_slice(&bytes[..found.payload_len]);
            }
        }
    }
}

// Reuse the camera aiming point to choose which reader gets the first chance
// at a provably centered symbol. Bars typically change intensity along only
// one of these two axes. This hint never removes a format from the search.
fn prefer_qr(image: GrayImage<'_>, budget: &PixelBudget) -> bool {
    let w = image.width();
    let h = image.height();
    let x_range = w / 4..w - w / 4;
    let y_range = h / 4..h - h / 4;
    let cost = x_range.len() + y_range.len();
    let used = budget.used.get();
    if cost > budget.limit - used {
        return false;
    }
    budget.used.set(used + cost);
    fn activity(values: impl Iterator<Item = u8>) -> u32 {
        let mut previous = None;
        let mut sum = 0;
        for value in values {
            if let Some(old) = previous {
                sum += u32::from(value.abs_diff(old));
            }
            previous = Some(value);
        }
        sum
    }
    let x_change = activity(x_range.clone().map(|x| image.pixel(x, h / 2).unwrap())) as u64
        * y_range.len() as u64;
    let y_change =
        activity(y_range.map(|y| image.pixel(w / 2, y).unwrap())) as u64 * x_range.len() as u64;
    x_change.min(y_change) * 3 >= x_change.max(y_change)
}

/// Decodes one QR or linear barcode, returning its format, payload length and corners.
///
/// Selection compares the arithmetic mean of the four reported corners with
/// the image center. Equal distances retain the first successful observation.
/// The enabled searches share a pixel budget. An exhausted budget or finder
/// capacity returns an error even after an off-center symbol has decoded.
/// `segments` provides temporary storage for QR parsing. On success read
/// `output[..detection.payload_len]`; on failure buffer contents are unspecified.
pub fn decode<const W: usize, const H: usize>(
    image: GrayImage<'_>,
    config: &Config<W, H>,
    scratch: &mut [u8],
    core_scratch: &mut [u8],
    output: &mut [u8],
    segments: &mut [Segment],
) -> Result<Detection, Error> {
    decode_with_sampling(
        image,
        config,
        SamplingStrategy::Center,
        scratch,
        core_scratch,
        output,
        segments,
    )
}

/// Like [`decode`], with an explicit sampling strategy for QR and Micro QR.
/// A majority retry uses the same candidate and shares the search budgets.
pub fn decode_with_sampling<const W: usize, const H: usize>(
    image: GrayImage<'_>,
    config: &Config<W, H>,
    strategy: SamplingStrategy,
    scratch: &mut [u8],
    core_scratch: &mut [u8],
    output: &mut [u8],
    segments: &mut [Segment],
) -> Result<Detection, Error> {
    let needed = scratch_bytes(config, image.width(), image.height(), output.len())?;
    if scratch.len() < needed {
        return Err(Error::ScratchTooSmall);
    }
    if core_scratch.len() < SCRATCH_BYTES {
        return Err(Error::Decode(crate::core::Error::ScratchTooSmall));
    }
    let (saved, work) = scratch.split_at_mut(output.len());
    let mut selection = Selection {
        center: Point {
            x: image.width() as f32 * 0.5,
            y: image.height() as f32 * 0.5,
        },
        distance: f32::INFINITY,
        best: Err(Error::NotFound),
        saved,
    };
    let budget = PixelBudget::new(config.max_pixel_reads);
    let qr_first = prefer_qr(image, &budget);
    let mut incomplete = None;
    for qr in [qr_first, !qr_first] {
        if qr {
            match crate::detect::nearest::search(
                image,
                config,
                strategy,
                work,
                core_scratch,
                output,
                segments,
                &budget,
                &mut selection,
            ) {
                Ok(true) => {}
                // The entire image is below both readers' minimum contrast.
                Ok(false) => return Err(Error::NotFound),
                // A QR limit does not rule out a perfectly centered barcode.
                // A batch of QR reads can also be refused with pixels left.
                // Give linear only the unused budget to prove a zero distance.
                Err(
                    error @ (Error::FinderCapacity
                    | Error::CandidateBudget
                    | Error::RetryBudget
                    | Error::PixelBudget),
                ) => incomplete = Some(error),
                Err(error) => return Err(error),
            }
        } else {
            let remaining = budget.limit - budget.used.get();
            if remaining == 0 {
                return Err(Error::PixelBudget);
            }
            let linear_config = Config {
                max_pixel_reads: remaining,
                ..*config
            };
            let mut linear_reads = 0;
            match linear::find_with_stats(image, &linear_config, work, output, &mut linear_reads) {
                Ok(linear) => {
                    let format = match linear.format {
                        linear::Format::Ean13 => Format::Ean13,
                        linear::Format::Ean8 => Format::Ean8,
                        linear::Format::Codabar => Format::Codabar,
                    };
                    selection.offer(
                        Detection {
                            format,
                            payload_len: linear.payload_len,
                            corners: linear.corners,
                        },
                        output,
                    );
                }
                Err(Error::NotFound) => {}
                Err(error) => return Err(error),
            }
            budget.used.set(budget.used.get() + linear_reads);
        }
        if selection.centered() {
            break;
        }
    }
    if !selection.centered() {
        if let Some(error) = incomplete {
            return Err(error);
        }
    }
    let found = selection.best?;
    if found.payload_len > output.len() {
        return Err(Error::Decode(crate::core::Error::OutputTooSmall));
    }
    output[..found.payload_len].copy_from_slice(&selection.saved[..found.payload_len]);
    Ok(found)
}
