//! Run widths are measured in eighths of a pixel at interpolated threshold crossings.
use super::Format;

pub(super) struct Runs<'a> {
    pub ends: &'a [u8],
    pub count: usize,
}

impl Runs<'_> {
    pub fn boundary(&self, index: usize) -> u32 {
        if index == 0 {
            return 0;
        }
        let offset = (index - 1) * 4;
        u32::from_le_bytes(self.ends[offset..offset + 4].try_into().unwrap())
    }

    pub fn width(&self, index: usize) -> u32 {
        self.boundary(index + 1) - self.boundary(index)
    }
}

#[derive(Clone, Copy)]
pub(super) struct View<'a> {
    pub runs: &'a Runs<'a>,
    pub start: usize,
    pub reverse: bool,
}

impl View<'_> {
    fn available(self) -> usize {
        if self.reverse {
            self.start + 1
        } else {
            self.runs.count - self.start
        }
    }

    fn width(self, offset: usize) -> u32 {
        let index = if self.reverse {
            self.start - offset
        } else {
            self.start + offset
        };
        self.runs.width(index)
    }

    pub fn quiet_before(self) -> u32 {
        if self.reverse {
            if self.start + 1 == self.runs.count {
                return 0;
            }
            self.runs.width(self.start + 1)
        } else {
            if self.start == 0 {
                return 0;
            }
            self.runs.width(self.start - 1)
        }
    }

    pub fn bounds(self, count: usize) -> (usize, usize) {
        if self.reverse {
            (self.start + 1 - count, self.start + 1)
        } else {
            (self.start, self.start + count)
        }
    }
}

pub(super) struct Symbol {
    pub format: Format,
    pub run_count: usize,
    pub length: usize,
    pub margins: [u32; 2],
    digits: [u8; 13],
}

impl Symbol {
    pub(super) fn matches_ean_digit(
        &self,
        scan_index: usize,
        mut widths: [u32; 4],
        module: u32,
        reverse: bool,
    ) -> bool {
        let long = self.format == Format::Ean13;
        let index = if reverse {
            widths.reverse();
            self.length - usize::from(long) - 1 - scan_index
        } else {
            scan_index
        };
        let allow_g = long && index < 6;
        let parity = if allow_g {
            (PARITY[(self.digits[0] - b'0') as usize] >> (5 - index)) & 1
        } else {
            0
        };
        ean_digit(widths, module, allow_g) == Some((self.digits[usize::from(long) + index], parity))
    }

    pub fn write(&self, view: View<'_>, output: &mut [u8]) {
        if self.format == Format::Codabar {
            for (index, byte) in output[..self.length].iter_mut().enumerate() {
                // These same runs passed character validation during detection.
                *byte = CODABAR_ALPHABET[codabar_character(view, 8 * (index + 1)).unwrap()];
            }
        } else {
            output[..self.length].copy_from_slice(&self.digits[..self.length]);
        }
    }
}

const EAN_WIDTHS: [[u32; 4]; 10] = [
    [3, 2, 1, 1],
    [2, 2, 2, 1],
    [2, 1, 2, 2],
    [1, 4, 1, 1],
    [1, 1, 3, 2],
    [1, 2, 3, 1],
    [1, 1, 1, 4],
    [1, 3, 1, 2],
    [1, 2, 1, 3],
    [3, 1, 1, 2],
];
const PARITY: [u8; 10] = [
    0, 0b001011, 0b001101, 0b001110, 0b010011, 0b011001, 0b011100, 0b010101, 0b010110, 0b011010,
];

fn guard(view: View<'_>, offset: usize, count: usize, module: u32) -> bool {
    (0..count).all(|i| {
        let width = view.width(offset + i);
        width * 3 >= module && width * 2 <= module * 3 + 4
    })
}

fn digit(view: View<'_>, offset: usize, module: u32, allow_g: bool) -> Option<(u8, u8)> {
    ean_digit(
        core::array::from_fn(|i| view.width(offset + i)),
        module,
        allow_g,
    )
}

fn ean_digit(widths: [u32; 4], module: u32, allow_g: bool) -> Option<(u8, u8)> {
    let total: u32 = widths.iter().sum();
    if total < module * 5 || total > module * 10 {
        return None;
    }
    let mut best = total * 2;
    let mut result = None;
    for (value, pattern) in EAN_WIDTHS.iter().enumerate() {
        for is_g in 0..=usize::from(allow_g) {
            let mut error = 0;
            for (i, width) in widths.iter().enumerate() {
                let expected = pattern[if is_g == 1 { 3 - i } else { i }];
                error += (width * 7).abs_diff(total * expected);
            }
            if error < best {
                best = error;
                result = Some((b'0' + value as u8, is_g as u8));
            }
        }
    }
    result
}

pub fn ean(view: View<'_>, long: bool) -> Option<Symbol> {
    let half = if long { 6 } else { 4 };
    let run_count = 3 + half * 8 + 5 + 3;
    if view.available() <= run_count {
        return None;
    }
    let module = (view.width(0) + view.width(1) + view.width(2) + 1) / 3;
    if view.quiet_before() < 5 * module
        || view.width(run_count) < 5 * module
        || !guard(view, 0, 3, module)
        || !guard(view, 3 + 4 * half, 5, module)
        || !guard(view, run_count - 3, 3, module)
    {
        return None;
    }
    let mut digits = [0; 13];
    let mut parity = 0;
    let leading = usize::from(long);
    for i in 0..half {
        let (value, is_g) = digit(view, 3 + 4 * i, module, long)?;
        digits[leading + i] = value;
        parity = (parity << 1) | is_g;
    }
    if long {
        digits[0] = b'0' + PARITY.iter().position(|&p| p == parity)? as u8;
    }
    for i in 0..half {
        digits[leading + half + i] = digit(view, 8 + 4 * (half + i), module, false)?.0;
    }
    let length = leading + half * 2;
    let sum: u32 = digits[..length]
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &d)| u32::from(d - b'0') * if i & 1 == 0 { 1 } else { 3 })
        .sum();
    if sum % 10 != 0 {
        return None;
    }
    Some(Symbol {
        format: if long { Format::Ean13 } else { Format::Ean8 },
        run_count,
        length,
        margins: [5 * module; 2],
        digits,
    })
}

// NW-7 wide-element masks in printed order, most significant element first.
const CODABAR_ALPHABET: &[u8; 20] = b"0123456789-$:/.+ABCD";
const CODABAR_MASKS: [u8; 20] = [
    3, 6, 9, 96, 18, 66, 33, 36, 48, 72, 12, 24, 69, 81, 84, 21, 26, 41, 11, 14,
];

pub(super) fn codabar_character(view: View<'_>, offset: usize) -> Option<usize> {
    codabar_widths(core::array::from_fn(|i| view.width(offset + i)))
}

pub(super) fn codabar_widths(widths: [u32; 7]) -> Option<usize> {
    let total: u32 = widths.iter().sum();
    // Classify bars and spaces against a narrow-element estimate. Start/stop
    // and four punctuation characters have three wide elements, the rest two.
    // Trying both populations avoids a per-character search of twenty masks.
    let mut best = u32::MAX;
    let mut result = None;
    for wide_count in [2, 3] {
        // A ratio of 2.5 gives 2*7 + 3*wide_count half-modules per character.
        let scale = 14 + 3 * wide_count;
        let mut mask = 0u8;
        let mut error = 0;
        for width in widths {
            let wide = width * scale * 2 > total * 7;
            mask = (mask << 1) | u8::from(wide);
            error += (width * scale).abs_diff(total * if wide { 5 } else { 2 });
        }
        if mask.count_ones() == wide_count && error < total * 5 && error < best {
            if let Some(value) = CODABAR_MASKS.iter().position(|&m| m == mask) {
                best = error;
                result = Some(value);
            }
        }
    }
    result
}

// Estimate ten narrow elements from the four narrow runs of the framing
// letter. A half-character of white alone can be a lost bar inside the data.
fn codabar_margin(view: View<'_>, offset: usize, letter: usize) -> u32 {
    let mask = CODABAR_MASKS[letter];
    let narrow: u32 = (0..7)
        .filter(|i| mask & (64 >> i) == 0)
        .map(|i| view.width(offset + i))
        .sum();
    (narrow * 5).div_ceil(2)
}

pub fn codabar(view: View<'_>) -> Option<Symbol> {
    if view.available() < 24 {
        return None;
    }
    let start = codabar_character(view, 0)?;
    if start < 16 {
        return None;
    }
    let start_margin = codabar_margin(view, 0, start);
    if view.quiet_before() < start_margin {
        return None;
    }
    let initial_width: u32 = (0..7).map(|i| view.width(i)).sum();
    let mut offset = 8;
    while offset + 7 < view.available() {
        let gap = view.width(offset - 1);
        if gap * 3 > initial_width || gap * 32 < initial_width {
            return None;
        }
        let width: u32 = (0..7).map(|i| view.width(offset + i)).sum();
        if width * 2 < initial_width || width * 2 > initial_width * 3 {
            return None;
        }
        let c = codabar_character(view, offset)?;
        if c >= 16 {
            let length = offset / 8 - 1;
            let stop_margin = codabar_margin(view, offset, c);
            if length == 0 || view.width(offset + 7) < stop_margin {
                return None;
            }
            return Some(Symbol {
                format: Format::Codabar,
                run_count: offset + 7,
                length,
                margins: [start_margin, stop_margin],
                digits: [0; 13],
            });
        }
        offset += 8;
    }
    None
}
