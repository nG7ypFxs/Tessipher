//! Allocation-free Gray8 detection of EAN-13, EAN-8 and Codabar (NW-7).
//!
//! Supply dark bars on a lighter background with their quiet zones. The scan
//! runs horizontally and vertically, in both reading directions, with additional
//! scanlines near ±15°. The scanline spacing is `max(3, config.row_step)` pixels;
//! a symbol needs multiple rows of consistent bar structure for localization.
//! The pixel budget covers every direction, including off-line geometry checks.
use crate::detect::{Config, Error, GrayImage, Point};
mod confirmation;
mod lowres;
mod patterns;
use patterns::{Runs, View};

/// Linear symbology used to encode the payload.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Format {
    /// Thirteen ASCII digits, including the validated check digit.
    Ean13,
    /// Eight ASCII digits, including the validated check digit.
    Ean8,
    /// NW-7 data characters, excluding its start and stop characters.
    Codabar,
}

/// One decoded linear symbol; positions are relative to the input view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Detection {
    /// Recognized linear symbology.
    pub format: Format,
    /// Number of valid bytes in the caller's payload buffer.
    pub payload_len: usize,
    /// Estimated corners of the bars, excluding the quiet zones. Pixel (0, 0)
    /// has its center at (0.5, 0.5). Corner order follows the scan geometry.
    pub corners: [Point; 4],
}

/// Bytes of byte-aligned scanline storage needed for these image dimensions.
pub fn scratch_bytes(width: usize, height: usize) -> Result<usize, Error> {
    if width == 0 || height == 0 || width.max(height) > 32768 {
        return Err(Error::InvalidImage);
    }
    // One grayscale scanline and one unaligned u32 per possible run end.
    width.max(height).checked_mul(5).ok_or(Error::InvalidImage)
}

#[derive(Clone, Copy)]
struct Line {
    vertical: bool,
    slope: i32, // increments of 1/64 in the cross axis
    intercept: i32,
    mid: i32,
}

impl Line {
    fn cross(self, u: i32) -> i32 {
        self.intercept + (((u - self.mid) * self.slope + 32) >> 6)
    }

    // Clip the digital scanline once. Its cross coordinate is monotone, and
    // (intercept + ((u-mid)*slope + 32)/64) must lie in [0,height).
    fn span(self, length: usize, height: usize) -> core::ops::Range<usize> {
        if self.slope == 0 {
            return 0..length;
        }
        let low = -64 * self.intercept - 32;
        let high = 64 * (height as i32 - self.intercept) - 32;
        let (first, last) = if self.slope > 0 {
            (
                -(-low).div_euclid(self.slope),
                -(-high).div_euclid(self.slope),
            )
        } else {
            let magnitude = -self.slope;
            (
                (-high).div_euclid(magnitude) + 1,
                (-low).div_euclid(magnitude) + 1,
            )
        };
        let clamp = |u: i32| (u + self.mid).clamp(0, length as i32) as usize;
        clamp(first)..clamp(last)
    }

    fn point(self, u: i32, offset: i32) -> Point {
        let v = self.cross(u) + offset;
        if self.vertical {
            Point {
                x: v as f32 + 0.5,
                y: u as f32 + 0.5,
            }
        } else {
            Point {
                x: u as f32 + 0.5,
                y: v as f32 + 0.5,
            }
        }
    }

    fn pixel(self, image: GrayImage<'_>, u: i32, offset: i32) -> Option<u8> {
        let v = self.cross(u) + offset;
        if self.vertical {
            image.pixel(v as usize, u as usize)
        } else {
            image.pixel(u as usize, v as usize)
        }
    }
}

struct Reads {
    used: usize,
    limit: usize,
}

impl Reads {
    fn consume(&mut self, n: usize) -> Result<(), Error> {
        if n > self.limit - self.used {
            return Err(Error::PixelBudget);
        }
        self.used += n;
        Ok(())
    }

    fn sample(
        &mut self,
        image: GrayImage<'_>,
        line: Line,
        u: i32,
        offset: i32,
    ) -> Result<Option<u8>, Error> {
        let v = line.cross(u) + offset;
        let (x, y) = if line.vertical { (v, u) } else { (u, v) };
        if x as usize >= image.width() || y as usize >= image.height() {
            return Ok(None);
        }
        self.consume(1)?;
        Ok(image.pixel(x as usize, y as usize))
    }
}

// A uniform frame is common between scans. Prove it once, avoiding six
// directional passes. A small budget is reserved for the normal center-first
// search when it cannot cover a full uniformity check.
fn uniform_frame(image: GrayImage<'_>, reads: &mut Reads) -> Result<bool, Error> {
    let (w, h) = (image.width(), image.height());
    if w > reads.limit / 2 / h {
        return Ok(false);
    }
    reads.consume(1)?;
    let value = image.row(h / 2)[w / 2];
    let block = [value; 32];
    // Begin in the middle to abandon the check early on ordinary target frames.
    for y in (h / 2..h).chain(0..h / 2) {
        let row = image.row(y);
        for pixels in row.chunks(block.len()) {
            reads.consume(pixels.len())?;
            if pixels != &block[..pixels.len()] {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn intensity_range(samples: &[u8]) -> (u8, u8) {
    samples
        .iter()
        .fold((u8::MAX, u8::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)))
}

// A uniform border can be much brighter or darker than both the paper and
// the ink. Exclude it when estimating contrast, but keep all pixels when
// measuring bars and quiet zones.
fn scanline_range(samples: &[u8]) -> (u8, u8) {
    let border = [samples[0]; 8];
    let Some(inner) = samples
        .strip_prefix(&border[..])
        .and_then(|s| s.strip_suffix(&border[..]))
    else {
        return intensity_range(samples);
    };
    let differs = |&v: &u8| v != border[0];
    let Some(start) = inner.iter().position(differs) else {
        return (border[0], border[0]);
    };
    let end = inner.iter().rposition(differs).unwrap();
    intensity_range(&inner[start..=end])
}

// A gradient can place both ink and paper on the same side of a threshold.
// Repeated strong edges still show that bars extend across this window.
fn has_transitions(samples: &[u8], threshold: u8, required_crossings: u8) -> bool {
    let mut crossings = 0;
    let mut edges = 0;
    for pair in samples.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if (a < threshold) != (b < threshold) {
            crossings += 1;
            if crossings == required_crossings {
                return true;
            }
        }
        if a.abs_diff(b) >= 8 {
            edges += 1;
            if edges == 8 {
                return true;
            }
        }
    }
    false
}

// A shaded label can merge several bars and spaces into one global run.
fn hidden_regions(
    samples: &[u8],
    threshold: u8,
) -> impl Iterator<Item = (core::ops::Range<usize>, (u8, u8))> + '_ {
    let mut start = 0;
    samples
        .chunk_by(move |a, b| (*a < threshold) == (*b < threshold))
        .filter_map(move |run| {
            let left = start;
            start += run.len();
            if run.len() < 24 {
                return None;
            }
            let (low, high) = intensity_range(run);
            if high - low < 16 {
                return None;
            }
            let local = low + (high - low).div_ceil(2);
            has_transitions(run, local, 2).then_some((left..start, (low, high)))
        })
}

// Count how many strong edges a threshold separates, including edges beyond
// the globally merged run. Range updates keep the work linear in window size.
fn edge_threshold(samples: &[u8], current: u8) -> Option<u8> {
    const STEP: usize = 8;
    let mut changes = [0i32; 256 / STEP + 1];
    let mut current_edges = 0;
    for pair in samples.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if a.abs_diff(b) < 16 {
            continue;
        }
        let low = a.min(b) + 4;
        let high = a.max(b) - 4;
        current_edges += i32::from((low..=high).contains(&current));
        changes[usize::from(low).div_ceil(STEP)] += 1;
        changes[usize::from(high) / STEP + 1] -= 1;
    }
    // Choose the middle of the widest contiguous interval at the maximum.
    let bins = &mut changes[..256 / STEP];
    let mut edges = 0;
    for bin in bins.iter_mut() {
        edges += *bin;
        *bin = edges;
    }
    let best = *bins.iter().max()?;
    if best <= current_edges || best < 8 {
        return None;
    }
    let mut start = 0;
    let mut longest = 0;
    let mut threshold = 0;
    for group in bins.chunk_by(|a, b| a == b) {
        if group[0] == best && group.len() > longest {
            longest = group.len();
            threshold = (2 * start + longest - 1) * STEP / 2;
        }
        start += group.len();
    }
    Some(threshold as u8)
}

// Quiet zones separate groups of repeated edges. Keep their margins when
// retrying a group's measurements independently of neighboring symbols.
fn bar_groups(
    samples: &[u8],
) -> impl Iterator<Item = (core::ops::Range<usize>, core::ops::Range<usize>)> + '_ {
    let mut edges = samples
        .windows(2)
        .enumerate()
        .filter(|(_, p)| p[0].abs_diff(p[1]) >= 8)
        .map(|(i, _)| i + 1)
        .peekable();
    let mut window_start = 0;
    core::iter::from_fn(move || loop {
        let first = edges.next()?;
        let mut last = first;
        let mut count = 1;
        while let Some(&next) = edges.peek() {
            let gap = next - last;
            // Split at gaps wider than four average elements of this group.
            if count >= 4 && gap * (count - 1) > 4 * (last - first) {
                break;
            }
            last = next;
            edges.next();
            count += 1;
        }
        let start = window_start;
        window_start = last;
        if count >= 24 {
            let next = edges.peek().copied();
            let end = next.unwrap_or(samples.len());
            // Without a neighboring edge to bound the margin, its background
            // may extend to the frame boundary far outside the printed label.
            let from = if start == 0 { first } else { start };
            let to = next.unwrap_or(last);
            return Some((start..end, from..to));
        }
    })
}

fn build_runs(samples: &[u8], ends: &mut [u8], threshold: u8) -> usize {
    let mut count = 0;
    for (i, pair) in samples.windows(2).enumerate() {
        let [a, b] = [pair[0], pair[1]];
        if (a < threshold) == (b < threshold) {
            continue;
        }
        let delta = u32::from(a.abs_diff(b));
        let fraction = (8 * u32::from(a.abs_diff(threshold)) + delta / 2) / delta;
        let end = i as u32 * 8 + 4 + fraction;
        ends[count * 4..count * 4 + 4].copy_from_slice(&end.to_le_bytes());
        count += 1;
    }
    ends[count * 4..count * 4 + 4].copy_from_slice(&(samples.len() as u32 * 8).to_le_bytes());
    count + 1
}

// Track each end separately. A tilted scanline can cross a horizontal symbol,
// so its left and right ends can reach the top or bottom at different offsets.
// A compact set of adjacent bars must remain continuous at each end; a match
// on the other side of the symbol cannot extend it into a neighboring label.
fn extent(
    image: GrayImage<'_>,
    line: Line,
    probes: &[i32; 4],
    t: u8,
    direction: i32,
    reads: &mut Reads,
) -> Result<(i32, i32), Error> {
    let mut shift = 0;
    let mut offset = 0;
    loop {
        let next = offset + direction;
        let mut winner = None;
        let mut most = 2;
        for step in [0, -1, 1] {
            let trial = shift + step;
            let mut count = 0;
            for (i, &u) in probes.iter().enumerate() {
                let Some(p) = reads.sample(image, line, u + trial, next)? else {
                    break;
                };
                // The same dark bar must continue on every row. Letting a
                // different probe supply the only dark match on successive
                // rows can bridge a narrow white gap on a diagonal scan.
                if i == 0 && p >= t {
                    break;
                }
                if (p < t) == (i & 1 == 0) {
                    count += 1;
                }
                if count + (3 - i) <= most {
                    break;
                }
            }
            if count > most {
                winner = Some(trial);
                most = count;
                if count == 4 {
                    break;
                }
            }
        }
        let Some(trial) = winner else {
            break;
        };
        shift = trial;
        offset = next;
    }
    Ok((shift, offset))
}

fn locate(
    image: GrayImage<'_>,
    line: Line,
    first: i32,
    runs: &Runs<'_>,
    range: (usize, usize),
    threshold: u8,
    reads: &mut Reads,
) -> Result<Option<[Point; 4]>, Error> {
    let (lo, hi) = range;
    let left = first + (runs.boundary(lo) / 8) as i32;
    let right = first + (runs.boundary(hi).div_ceil(8) as i32) - 1;
    let mut edge = |position: i32, start: usize, reverse: bool| -> Result<_, Error> {
        let mut probes = core::array::from_fn(|i| {
            let index = if reverse { start - i } else { start + i };
            first + ((runs.boundary(index) + runs.boundary(index + 1)) / 16) as i32
        });
        // Anchor continuity to the darker of the two bars. On resampled
        // labels a narrow bar's apparent center can fall on an antialiased edge.
        let a = reads.sample(image, line, probes[0], 0)?.unwrap_or(255);
        let b = reads.sample(image, line, probes[2], 0)?.unwrap_or(255);
        if b < a {
            probes.swap(0, 2);
        }
        let (su, top) = extent(image, line, &probes, threshold, -1, reads)?;
        let (sd, bottom) = extent(image, line, &probes, threshold, 1, reads)?;
        Ok((
            line.point(position + su, top),
            line.point(position + sd, bottom),
            bottom - top,
        ))
    };
    let (tl, bl, left_height) = edge(left, lo, false)?;
    let (tr, br, right_height) = edge(right, hi - 1, true)?;
    if left_height < 2 || right_height < 2 {
        return Ok(None);
    }
    Ok(Some([tl, tr, br, bl]))
}

fn center(corners: &[Point; 4]) -> (f32, f32) {
    (
        corners.iter().map(|p| p.x).sum::<f32>() * 0.25,
        corners.iter().map(|p| p.y).sum::<f32>() * 0.25,
    )
}

#[derive(PartialEq, Eq)]
enum ProfileRetry {
    None,
    BarGroups,
    ShadedRegions,
}

struct Search<'a> {
    image: GrayImage<'a>,
    reads: Reads,
    best: Option<Detection>,
    distance: f32,
}

impl Search<'_> {
    fn scan(
        &mut self,
        line: Line,
        samples: &mut [u8],
        ends: &mut [u8],
        output: &mut [u8],
    ) -> Result<(), Error> {
        let (length, height) = if line.vertical {
            (self.image.height(), self.image.width())
        } else {
            (self.image.width(), self.image.height())
        };
        let span = line.span(length, height);
        if span.len() < 20 {
            return Ok(());
        }
        let first = span.start;
        self.reads.consume(span.len())?;
        let samples = &mut samples[..span.len()];
        if line.slope == 0 && !line.vertical {
            samples.copy_from_slice(self.image.row(line.intercept as usize));
        } else {
            for (sample, u) in samples.iter_mut().zip(span) {
                *sample = line.pixel(self.image, u as i32, 0).unwrap();
            }
        }
        let range = scanline_range(samples);
        if !self.scan_profile(line, first, samples, ends, range, output)? {
            return Ok(());
        }
        let mut groups = bar_groups(samples);
        let (Some(first_group), Some(second_group)) = (groups.next(), groups.next()) else {
            return Ok(());
        };
        // Only retry spatially separate groups with different contrast. Their
        // decoding windows overlap only in the quiet space between groups.
        for (window, interior) in [first_group, second_group].into_iter().chain(groups) {
            let contrast = scanline_range(&samples[interior]);
            let local = &samples[window.clone()];
            if contrast == range {
                continue;
            }
            self.scan_profile(line, first + window.start, local, ends, contrast, output)?;
            if self.distance == 0.0 {
                break;
            }
        }
        Ok(())
    }

    fn scan_profile(
        &mut self,
        line: Line,
        first: usize,
        samples: &[u8],
        ends: &mut [u8],
        range: (u8, u8),
        output: &mut [u8],
    ) -> Result<bool, Error> {
        match self.decode_profile(line, first, samples, ends, range, output)? {
            ProfileRetry::None => return Ok(false),
            ProfileRetry::BarGroups => return Ok(true),
            ProfileRetry::ShadedRegions => {}
        }
        let threshold = range.0 + (range.1 - range.0).div_ceil(2);
        let mut regions = hidden_regions(samples, threshold).peekable();
        let mut previous_middle = 0;
        while let Some((region, contrast)) = regions.next() {
            let margin = region.len() / 4;
            let mut from = region.start.saturating_sub(margin);
            let mut to = (region.end + margin).min(samples.len());
            // A gradient can hide only one end of a symbol. Extend the window
            // where more bars are visible at this threshold. The midpoints of
            // neighboring regions bound the total work across a scanline.
            let local = contrast.0 + (contrast.1 - contrast.0).div_ceil(2);
            if has_transitions(&samples[from..region.start], local, 1) {
                from = from.min(previous_middle);
            }
            if has_transitions(&samples[region.end..to], local, 1) {
                let next_middle = regions
                    .peek()
                    .map_or(samples.len(), |(r, _)| r.start + r.len() / 2);
                to = to.max(next_middle);
            }
            let window = &samples[from..to];
            if self.decode_profile(line, first + from, window, ends, contrast, output)?
                == ProfileRetry::ShadedRegions
            {
                if let Some(t) = edge_threshold(window, local) {
                    let count = build_runs(window, ends, t);
                    self.decode_runs(
                        line,
                        first + from,
                        &Runs { ends, count },
                        window[0] < t,
                        t,
                        output,
                        None,
                    )?;
                }
            }
            if self.distance == 0.0 {
                break;
            }
            previous_middle = region.start + region.len() / 2;
        }
        Ok(self.distance != 0.0)
    }

    fn decode_profile(
        &mut self,
        line: Line,
        first: usize,
        samples: &[u8],
        ends: &mut [u8],
        (low, high): (u8, u8),
        output: &mut [u8],
    ) -> Result<ProfileRetry, Error> {
        if high - low < 16 {
            return Ok(ProfileRetry::None);
        }
        let t = low + (high - low).div_ceil(2);
        let count = build_runs(samples, ends, t);
        let runs = Runs { ends, count };
        if count >= 24 {
            self.decode_runs(line, first, &runs, samples[0] < t, t, output, None)?;
        }
        if self.distance == 0.0 || samples.iter().all(|&v| v == low || v == high) {
            return Ok(ProfileRetry::None);
        }
        let merged = (0..count).any(|i| runs.width(i) >= 24 * 8);
        if lowres::plausible(&runs) {
            // Apply the same blur compensation to whole and shaded profiles.
            for phase in [32, 35] {
                let threshold = low + (u16::from(high - low) * phase).div_ceil(64) as u8;
                let count = lowres::build_runs(samples, ends, threshold);
                self.decode_runs(
                    line,
                    first,
                    &Runs { ends, count },
                    samples[0] < threshold,
                    t,
                    output,
                    Some(threshold),
                )?;
                if self.distance == 0.0 {
                    return Ok(ProfileRetry::None);
                }
            }
        }
        Ok(if merged {
            ProfileRetry::ShadedRegions
        } else {
            ProfileRetry::BarGroups
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn decode_runs(
        &mut self,
        line: Line,
        first: usize,
        runs: &Runs<'_>,
        starts_black: bool,
        t: u8,
        output: &mut [u8],
        sharpened: Option<u8>,
    ) -> Result<(), Error> {
        let count = runs.count;
        let first_bar = usize::from(!starts_black);
        for i in (first_bar..count).step_by(2) {
            for reverse in [false, true] {
                let view = View {
                    runs,
                    start: i,
                    reverse,
                };
                if view.quiet_before() < runs.width(i).saturating_mul(2) {
                    continue;
                }
                let hit = if sharpened.is_some() {
                    patterns::codabar(view)
                } else {
                    patterns::ean(view, true)
                        .or_else(|| patterns::ean(view, false))
                        .or_else(|| patterns::codabar(view))
                };
                let Some(hit) = hit else {
                    continue;
                };
                let range = view.bounds(hit.run_count);
                if sharpened.is_some()
                    && runs.boundary(range.1) - runs.boundary(range.0) > 22 * hit.run_count as u32
                {
                    continue;
                }
                let Some(corners) = locate(
                    self.image,
                    line,
                    first as i32,
                    runs,
                    range,
                    t,
                    &mut self.reads,
                )?
                else {
                    continue;
                };
                let (cx, cy) = center(&corners);
                let dx = cx - self.image.width() as f32 * 0.5;
                let dy = cy - self.image.height() as f32 * 0.5;
                let distance = dx * dx + dy * dy;
                if distance < self.distance {
                    if !confirmation::matches(
                        self.image,
                        line,
                        first,
                        view,
                        &hit,
                        &corners,
                        sharpened.unwrap_or(t),
                        sharpened.is_some(),
                        &mut self.reads,
                    )? {
                        continue;
                    }
                    self.distance = distance;
                    if output.len() >= hit.length {
                        hit.write(view, output);
                    }
                    self.best = Some(Detection {
                        format: hit.format,
                        payload_len: hit.length,
                        corners,
                    });
                    if distance == 0.0 {
                        return Ok(());
                    }
                }
            }
        }
        Ok(())
    }
}

/// Returns one linear barcode, prioritizing proximity to the input center.
/// The caller supplies reusable scratch and a byte output buffer. Only the
/// returned payload prefix is valid on success.
pub fn decode<const W: usize, const H: usize>(
    image: GrayImage<'_>,
    config: &Config<W, H>,
    scratch: &mut [u8],
    payload: &mut [u8],
) -> Result<Detection, Error> {
    decode_with_stats(image, config, scratch, payload, &mut 0)
}

/// Like [`decode`], also reporting input pixel reads on success and failure.
/// All scan directions and geometric checks share the configured pixel budget.
pub fn decode_with_stats<const W: usize, const H: usize>(
    image: GrayImage<'_>,
    config: &Config<W, H>,
    scratch: &mut [u8],
    payload: &mut [u8],
    pixel_reads: &mut usize,
) -> Result<Detection, Error> {
    let best = find_with_stats(image, config, scratch, payload, pixel_reads)?;
    if payload.len() < best.payload_len {
        return Err(Error::Decode(crate::core::Error::OutputTooSmall));
    }
    Ok(best)
}

// Automatic selection needs the winning geometry even when the caller's output
// is too small, since another family can still supply a nearer, shorter symbol.
pub(crate) fn find_with_stats<const W: usize, const H: usize>(
    image: GrayImage<'_>,
    config: &Config<W, H>,
    scratch: &mut [u8],
    payload: &mut [u8],
    pixel_reads: &mut usize,
) -> Result<Detection, Error> {
    *pixel_reads = 0;
    config.scratch_bytes()?;
    let (w, h) = (image.width(), image.height());
    if w > W || h > H {
        return Err(Error::ImageTooLarge);
    }
    let needed = scratch_bytes(w, h)?;
    if scratch.len() < needed {
        return Err(Error::ScratchTooSmall);
    }
    let (samples, ends) = scratch[..needed].split_at_mut(w.max(h));
    let mut search = Search {
        image,
        reads: Reads {
            used: 0,
            limit: config.max_pixel_reads,
        },
        best: None,
        distance: f32::INFINITY,
    };
    let result = (|| {
        if uniform_frame(image, &mut search.reads)? {
            return Ok(());
        }
        for slope in [0i32, 17, -17] {
            for vertical in [false, true] {
                let (length, height) = if vertical { (h, w) } else { (w, h) };
                let mid = length as i32 / 2;
                let extra = (mid + 1) * slope.abs() / 64 + i32::from(slope != 0);
                let center = height as i32 / 2;
                // A stride of three retains at least one line through narrow symbols.
                let step = config.row_step.max(3) as i32;
                for ring in 0..=(center + extra + 1) / step {
                    for intercept in [center + ring * step, center - ring * step] {
                        if intercept < -extra || intercept >= height as i32 + extra {
                            continue;
                        }
                        search.scan(
                            Line {
                                vertical,
                                slope,
                                intercept,
                                mid,
                            },
                            samples,
                            ends,
                            payload,
                        )?;
                        if search.distance == 0.0 {
                            return Ok(());
                        }
                        if ring == 0 {
                            break;
                        }
                    }
                }
            }
        }
        Ok(())
    })();
    *pixel_reads = search.reads.used;
    result?;
    search.best.ok_or(Error::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sharpened_profile_recovers_blurred_stop_character() {
        // A synthetic D012589B scanline. Integrate bars with a 1.05 px narrow
        // width, 2.7:1 wide ratio and 1/8 px phase, then apply an 8/84/8%
        // three-tap blur. The last character is ambiguous at the raw midpoint.
        const ROW: [u8; 124] = [
            232, 232, 232, 232, 232, 232, 232, 232, 232, 232, 232, 217, 74, 173, 87, 170, 227, 217,
            58, 25, 49, 216, 228, 179, 80, 181, 66, 196, 55, 195, 67, 194, 229, 209, 38, 25, 72,
            177, 70, 192, 55, 199, 47, 25, 59, 217, 227, 169, 88, 172, 74, 187, 59, 216, 229, 183,
            76, 184, 37, 26, 81, 166, 35, 28, 100, 152, 95, 167, 83, 218, 226, 160, 97, 164, 85,
            218, 226, 152, 33, 31, 122, 131, 115, 145, 101, 156, 34, 29, 109, 143, 108, 221, 224,
            135, 120, 141, 106, 156, 95, 219, 225, 148, 113, 221, 223, 130, 124, 131, 32, 32, 144,
            225, 232, 232, 232, 232, 232, 232, 232, 232, 232, 232, 232, 232,
        ];
        let mut ends = [0; ROW.len() * 4];
        let count = build_runs(&ROW, &mut ends, 129);
        let runs = Runs { ends: &ends, count };
        assert!(patterns::codabar(View {
            runs: &runs,
            start: 1,
            reverse: false
        })
        .is_none());

        let mut pixels = [232; 124 * 11];
        for row in pixels.chunks_exact_mut(124).skip(2).take(7) {
            row.copy_from_slice(&ROW);
        }
        let config = Config::<124, 11>::default();
        let mut scratch = [0; 124 * 5];
        let mut payload = [0; 6];
        let image = GrayImage::new(&pixels, 124, 11, 124).unwrap();
        let result = decode(image, &config, &mut scratch, &mut payload).unwrap();
        assert_eq!((result.format, payload), (Format::Codabar, *b"012589"));

        let truncated = GrayImage::new(&pixels, 103, 11, 124).unwrap();
        assert_eq!(
            decode(truncated, &config, &mut scratch, &mut payload),
            Err(Error::NotFound)
        );
    }
}
