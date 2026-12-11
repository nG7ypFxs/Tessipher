//! Verify the full symbol on a separate scanline before accepting its payload.
use super::patterns::{codabar_character, codabar_widths, Symbol, View};
use super::{Error, Format, GrayImage, Line, Point, Reads};

struct Reference<'a> {
    view: View<'a>,
    hit: &'a Symbol,
    lo: usize,
    left: i32,
    right: i32,
    left_margin: i32,
    right_margin: i32,
    ean_module: Option<u32>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn matches(
    image: GrayImage<'_>,
    line: Line,
    first: usize,
    view: View<'_>,
    hit: &Symbol,
    corners: &[Point; 4],
    threshold: u8,
    sharpened: bool,
    reads: &mut Reads,
) -> Result<bool, Error> {
    let count = hit.run_count;
    let (lo, hi) = view.bounds(count);
    let boundary = |i| view.runs.boundary(i);
    let [start_margin, stop_margin] = hit.margins;
    let (left_margin, right_margin) = if view.reverse {
        (stop_margin, start_margin)
    } else {
        (start_margin, stop_margin)
    };
    let width = boundary(hi) - boundary(lo);
    let ean_module = match hit.format {
        Format::Codabar => None,
        Format::Ean8 => Some(width / 67),
        Format::Ean13 => Some(width / 95),
    };
    let reference = Reference {
        view,
        hit,
        lo,
        left: first as i32 + (boundary(lo) / 8) as i32,
        right: first as i32 + boundary(hi).div_ceil(8) as i32,
        left_margin: left_margin.div_ceil(8) as i32,
        right_margin: right_margin.div_ceil(8) as i32,
        ean_module,
    };
    let (length, cross_size) = if line.vertical {
        (image.height(), image.width())
    } else {
        (image.width(), image.height())
    };
    // Adjacent rows can be copies of the same damaged source row after
    // image scaling. Use the bar height to separate observations.
    let cross = |p: Point| if line.vertical { p.x } else { p.y };
    let height = (cross(corners[3]) - cross(corners[0])).min(cross(corners[2]) - cross(corners[1]));
    let separation = (height as i32 / 16).max(1);
    for offset in [separation, separation + 1, separation + 2]
        .into_iter()
        .flat_map(|d| [-d, d])
    {
        let other = Line {
            intercept: line.intercept + offset,
            ..line
        };
        if other.slope == 0 && !(0..cross_size as i32).contains(&other.intercept) {
            continue;
        }
        let span = other.span(length, cross_size);
        // A tilted bar can move laterally between the two digital scanlines.
        let drift = 2.max((offset.abs() + 2) / 3);
        let from = (reference.left - reference.left_margin - drift - 1).max(span.start as i32);
        let to = (reference.right + reference.right_margin + drift + 1).min(span.end as i32);
        if to - from < 3 {
            continue;
        }
        let get = |u| {
            reads.consume(1)?;
            Ok(i32::from(other.pixel(image, u, 0).unwrap()))
        };
        if reference.verify(from, to, threshold, sharpened, drift * 8 + 2, get)? {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Reference<'_> {
    fn character_agrees(&self, last_run: usize, mut widths: [u32; 7], edge_error: u32) -> bool {
        if edge_error == 0 {
            return true;
        }
        let index = if self.view.reverse {
            widths.reverse();
            self.hit.run_count - 1 - last_run
        } else {
            last_run - 6
        };
        match codabar_widths(widths) {
            Some(c) => Some(c) == codabar_character(self.view, index),
            // If resampling made the second character ambiguous, require all
            // eight edges to agree with the first row within 5/8 of a pixel.
            None => edge_error <= 5,
        }
    }

    // The guards bracket two equal groups of digits in either scan direction.
    fn ean_data_offset(&self, run: usize) -> Option<usize> {
        let middle = 3 + 4 * (self.hit.length / 2);
        if (3..middle).contains(&run) {
            Some(run - 3)
        } else if (middle + 5..self.hit.run_count - 3).contains(&run) {
            Some(run - 8)
        } else {
            None
        }
    }

    fn verify(
        &self,
        from: i32,
        to: i32,
        threshold: u8,
        sharpened: bool,
        drift: i32,
        mut get: impl FnMut(i32) -> Result<i32, Error>,
    ) -> Result<bool, Error> {
        let mut before = get(from)?;
        let mut middle = get(from + 1)?;
        let mut previous = 3 * before;
        let threshold = 3 * i32::from(threshold);
        let mut last_edge = from as u32 * 8;
        let mut alignment: Option<i32> = None;
        let mut run = 0;
        let mut widths = [0; 7];
        let mut ean_widths = [0; 4];
        let mut exact_ean_edges = 0;
        let mut edge_error = 0;
        for u in from + 1..to {
            let after = if u + 1 < to { get(u + 1)? } else { middle };
            let current = if sharpened {
                5 * middle - before - after
            } else {
                3 * middle
            };
            if (previous < threshold) != (current < threshold) {
                let delta = current.abs_diff(previous);
                let fraction = (8 * previous.abs_diff(threshold) + delta / 2) / delta;
                let at = u as u32 * 8 - 4 + fraction;
                let width = at - last_edge;
                if let Some(shift) = alignment {
                    if run == self.hit.run_count {
                        return Ok(width + 6 >= self.right_margin as u32 * 8);
                    }
                    let element = run % 8;
                    let reference = self.view.runs.boundary(self.lo + run + 1) as i32 + shift;
                    let difference = (at as i32).abs_diff(reference);
                    if let Some(module) = self.ean_module {
                        // Allow half a module of drift plus one eighth-pixel
                        // for rounding of the two interpolated edges.
                        if difference > module.div_ceil(2) + 1 {
                            return Ok(false);
                        }
                        exact_ean_edges = if difference == 0 {
                            exact_ean_edges + 1
                        } else {
                            0
                        };
                        if let Some(offset) = self.ean_data_offset(run) {
                            let element = offset % 4;
                            ean_widths[element] = width;
                            // Five matching edges give the same four widths. If an
                            // edge moved, verify both the decoded digit and its parity.
                            if element == 3
                                && exact_ean_edges < 5
                                && !self.hit.matches_ean_digit(
                                    offset / 4,
                                    ean_widths,
                                    module,
                                    self.view.reverse,
                                )
                            {
                                return Ok(false);
                            }
                        }
                    } else if element == 7 {
                        // The end of the gap is the first edge of the next character.
                        edge_error = difference;
                    } else {
                        edge_error = edge_error.max(difference);
                        widths[element] = width;
                        if element == 6 && !self.character_agrees(run, widths, edge_error) {
                            return Ok(false);
                        }
                    }
                    run += 1;
                    if run == self.hit.run_count && (at as i32 - self.right * 8).abs() > drift {
                        return Ok(false);
                    }
                } else if current < threshold
                    && (at as i32 - self.left * 8).abs() <= drift
                    && width + 6 >= self.left_margin as u32 * 8
                {
                    alignment = Some(at as i32 - self.view.runs.boundary(self.lo) as i32);
                }
                last_edge = at;
            }
            previous = current;
            before = middle;
            middle = after;
        }
        Ok(run == self.hit.run_count
            && to as u32 * 8 - last_edge + 6 >= self.right_margin as u32 * 8)
    }
}
