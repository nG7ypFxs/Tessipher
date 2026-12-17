//! QR candidate enumeration for automatic symbol selection.

use super::sampling::{projection_corners, SearchContext};
use super::scan::{read_finder, scan_finders};
use super::threshold::{Binary, PixelBudget};
use super::{Config, Error, GrayImage, SamplingStrategy, Segment, Stats, FINDER_BYTES};
use crate::auto::{Format, Selection};
use crate::core::MAX_MATRIX_BYTES;

/// For an image with at most two intensities, local and global thresholds
/// classify its extrema identically, including flat windows using the fallback.
fn intensity_range(image: GrayImage<'_>, budget: &PixelBudget) -> Result<([u8; 2], bool), Error> {
    let count = image.width * image.height;
    let used = budget.used.get();
    if count > budget.limit - used {
        return Err(Error::PixelBudget);
    }
    budget.used.set(used + count);
    let first = image.data[0];
    // Reduce independent lanes so the host can vectorize the full blocks.
    // Only pixels different from the first contribute to these extrema.
    let mut minima = [u8::MAX; 16];
    let mut maxima = [u8::MIN; 16];
    let mut other_min = u8::MAX;
    let mut other_max = u8::MIN;
    for y in 0..image.height {
        let mut blocks = image.row(y)[usize::from(y == 0)..].chunks_exact(16);
        for block in &mut blocks {
            for i in 0..16 {
                let v = block[i];
                minima[i] = minima[i].min(if v == first { u8::MAX } else { v });
                maxima[i] = maxima[i].max(if v == first { u8::MIN } else { v });
            }
        }
        for &v in blocks.remainder() {
            if v != first {
                other_min = other_min.min(v);
                other_max = other_max.max(v);
            }
        }
    }
    for i in 0..16 {
        other_min = other_min.min(minima[i]);
        other_max = other_max.max(maxima[i]);
    }
    Ok((
        [first.min(other_min), first.max(other_max)],
        other_min >= other_max,
    ))
}

#[cfg(test)]
#[test]
fn intensity_range_counts_only_visible_pixels_and_detects_a_third_level() {
    let (width, stride) = (35, 41);
    let mut pixels = [128; 76];
    pixels[width..stride].fill(250);
    for (changed, value, expected_range, binary) in [
        (0, 128, [128, 128], true),
        (1, 240, [128, 240], true),
        (75, 9, [9, 240], false),
    ] {
        pixels[changed] = value;
        let image = GrayImage::new(&pixels, width, 2, stride).unwrap();
        let budget = PixelBudget::new(width * 2);
        assert_eq!(
            intensity_range(image, &budget),
            Ok((expected_range, binary))
        );
        assert_eq!(budget.used.get(), width * 2);
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn search<const W: usize, const H: usize>(
    image: GrayImage<'_>,
    config: &Config<W, H>,
    strategy: SamplingStrategy,
    scratch: &mut [u8],
    core_scratch: &mut [u8],
    output: &mut [u8],
    segments: &mut [Segment],
    budget: &PixelBudget,
    selection: &mut Selection<'_>,
) -> Result<bool, Error> {
    let ([min, max], binary) = intensity_range(image, budget)?;
    if max - min < 8 {
        return Ok(false);
    }
    let (matrix, remaining) = scratch.split_at_mut(MAX_MATRIX_BYTES);
    let finders = &mut remaining[..config.max_finders * FINDER_BYTES];
    let mut stats = Stats::default();
    let mut overflow = false;
    for pass in 0..if binary || max - min < 12 { 2 } else { 4 } {
        let bin = Binary::<true> {
            image,
            budget,
            cache: None,
            memo: None,
            fill_cache: false,
            threshold: ((u16::from(min) + u16::from(max)) / 2) as u8,
            inverted: pass % 2 != 0,
            local: pass >= 2,
            range: [min, max],
            radius: config.local_radius,
        };
        let columns = (bin.local && image.width <= MAX_MATRIX_BYTES / 4).then_some(&mut *matrix);
        let (count, full) = scan_finders::<true, true>(
            bin,
            finders,
            config.max_finders,
            config.row_step,
            &mut stats,
            columns,
        )?;
        overflow |= full;
        let mut search = SearchContext::<true> {
            matrix,
            core_scratch,
            output,
            segments,
            stats: &mut stats,
            max_candidates: config.max_candidates,
            max_retries: config.max_retries,
            last_error: None,
            strategy,
            candidate_hint: None,
        };
        for a in 0..count {
            let first = read_finder(finders, a);
            for b in a + 1..count {
                for c in b + 1..count {
                    let set = [first, read_finder(finders, b), read_finder(finders, c)];
                    // Compare the actual projection, not a bounding box inferred
                    // from three finders: perspective can move its center.
                    search.candidate_with::<true, _>(bin, set, |search, h, side| {
                        let corners = projection_corners(h, side);
                        if !selection.closer(corners) {
                            return Ok(None);
                        }
                        let length = search
                            .attempt::<true>(bin, h, side)
                            .map(|found| found.map(|d| d.decoded.payload_len));
                        selection.record_qr(Format::Qr, corners, length, search.output)
                    })?;
                    if selection.centered() {
                        return Ok(true);
                    }
                }
            }
        }
        #[cfg(feature = "micro-qr-detect")]
        for a in 0..count {
            super::micro::consider_nearest(bin, read_finder(finders, a), &mut search, selection)?;
            if selection.centered() {
                return Ok(true);
            }
        }
    }
    if overflow {
        Err(Error::FinderCapacity)
    } else {
        Ok(true)
    }
}
