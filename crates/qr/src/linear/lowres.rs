//! Recover narrow bars softened by resampling. The normal Codabar character,
//! quiet-zone and off-line geometry checks still apply to these candidate runs.
use super::patterns::Runs;

pub(super) fn plausible(runs: &Runs<'_>) -> bool {
    // Under-resolved labels have many consecutive dark/light elements only a
    // few pixels wide. Look for one such region following a possible margin.
    if runs.count < 24 {
        return false;
    }
    let mut short_runs = 0;
    let mut after_margin = false;
    for index in 0..runs.count {
        match runs.width(index) {
            0..=40 if after_margin => {
                short_runs += 1;
                if short_runs >= 20 {
                    return true;
                }
            }
            width => {
                after_margin = width >= 48;
                short_runs = 0;
            }
        }
    }
    false
}

pub(super) fn build_runs(samples: &[u8], ends: &mut [u8], threshold: u8) -> usize {
    // Three-sample unsharp mask, scaled by three. Keep signed, unclipped
    // values so interpolation retains fractional widths near black and white.
    let threshold = i32::from(threshold) * 3;
    let mut previous = 3 * i32::from(samples[0]);
    let mut count = 0;
    for i in 1..samples.len() {
        let current = if i + 1 == samples.len() {
            3 * i32::from(samples[i])
        } else {
            5 * i32::from(samples[i]) - i32::from(samples[i - 1]) - i32::from(samples[i + 1])
        };
        if (previous < threshold) != (current < threshold) {
            let delta = current.abs_diff(previous);
            let fraction = (8 * previous.abs_diff(threshold) + delta / 2) / delta;
            let position = (i as u32 - 1) * 8 + 4 + fraction;
            ends[count * 4..count * 4 + 4].copy_from_slice(&position.to_le_bytes());
            count += 1;
        }
        previous = current;
    }
    ends[count * 4..count * 4 + 4].copy_from_slice(&(samples.len() as u32 * 8).to_le_bytes());
    count + 1
}
