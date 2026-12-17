# Linear barcode reading

## Supported formats

The opt-in `linear` Cargo feature exposes linear barcode reading to Rust and C.
Both interfaces accept a Gray8 image and locate one symbol without a supplied
barcode position. A linear-only call recognizes the supported linear formats.
A separate automatic mode recognizes QR Model 2 and the enabled linear
formats. It also recognizes Micro QR when `micro-qr-detect` is enabled.

The linear formats are EAN-13, EAN-8 and
Codabar (NW-7). Return the format, payload bytes and position in the supplied
image. Preserve leading zeros. Return EAN digits as printed, including the
check digit. For Codabar, omit the start and stop characters from the payload.
When cropping a Codabar, leave a clear margin of at least ten narrow elements
at each end so the reader can distinguish its framing letters from data.
The linear reader confirms the full bar pattern on a second scanline. For EAN,
both lines must agree on each digit and, for EAN-13, on the parity pattern
that encodes the leading digit. The separation grows with the bar height so
an enlarged scanline defect is less likely to support the same wrong digit twice.

Both new entry points use the [center selection rule](adr/0001-select-linear-barcodes-by-proximity-to-image-center.md).
Automatic mode selects across formats. If a work limit prevents the search
from resolving whether a closer decodable symbol exists, report an incomplete
search. The existing QR entry points retain their first-success behavior.

## Performance goals

Keep the allocation-free, caller-buffered model. Measure the cost of automatic
selection against the matching dedicated reader on identical images, and check
the existing QR reader for regressions against a pre-change baseline. Include
frames with no symbol and frames with competing symbols: these can require more
search work than a frame with a single centered symbol. Report selection errors
and incomplete searches alongside latency so early exits cannot mask failures.

## Acceptance examples

- Read each linear format at 0°, 90°, 180° and 270°, and at offsets of −15°
  and +15° from each orientation. All 12 images must yield the same payload.
- In a mixed image, aim at the linear barcode and then at the QR code by
  changing the image crop. Automatic mode must return the targeted symbol in
  each crop. Exercise the incomplete-search case with a reduced work budget.
- Decode the tracking-number barcode on at least one Yamato and one Sagawa
  sample label. Compare the returned digits with the printed tracking number.
  Both readers recovered the following printed numbers from Gray8 crops of
  the public examples. Coverage applies to these label designs.

| Public label sample | Expected Codabar payload |
| --- | --- |
| [Yamato prepaid delivery slip, lower barcode, page 2](https://business.kuronekoyamato.co.jp/promotion/fulfillment/pdf/DLPDF_from_QRcode.pdf#page=2) | `486290651711` |
| [Yamato Nekopos, lower barcode, page 2](https://business.kuronekoyamato.co.jp/promotion/fulfillment/pdf/DLPDF_from_QRcode.pdf#page=2) | `651780602550` |
| [Ship&co sample for Sagawa, A5 label, inquiry number](https://support.shipandco.com/hc/article_attachments/115002904313) | `564845040410` |
| [Ship&co sample for Sagawa, L02 label, inquiry number](https://support.shipandco.com/hc/article_attachments/360000560941) | `564861940823` |

When the Sagawa A5 crop was resized to 80% or 90%, the central tracking
barcode could no longer be verified. Both readers returned `NotFound` on
that barcode alone.
With the upper barcode also visible, both returned its payload `4104144`.
Selection uses proximity among readable symbols, so the returned value on
a multi-barcode slip can belong to a field other than the tracking number.
Across 18 tested scales from 75% to 110%, each at 0°, ±2° and ±8°, the
readers returned the tracking number on 31 images, the upper code on 48
and `NotFound` on 11. Neither printed number was truncated in this set.

The crops are unscaled. In ImageMagick `WIDTHxHEIGHT+X+Y` notation they are
`230x115+191+430` and `230x110+165+258` from page 2's 428×812 and 395×368
embedded Yamato images, respectively, and `300x200+632+90` and
`420x260+366+56` from the A5 and L02 Ship&co originals. Extract the page's
original images with `pdfimages -f 2 -l 2 -png`. Convert a sample to PGM, then
run either the reader or the timed check. For example, from the repository root:

```sh
magick sagawa-l02.png -crop 420x260+366+56 +repage -colorspace Gray -depth 8 target/l02.pgm
cargo run --release -p tessipher --features linear --example read_pgm -- target/l02.pgm auto
cargo run --release -p tessipher --features linear --example symbol_bench -- \
  auto target/l02.pgm Codabar 353634383631393430383233
```

## Host measurements

Measured on macOS arm64 with rustc 1.99.1, release builds, default budgets,
10 warmups and 100 timed calls per case. Timings cover the Gray8 call through
decoded payload; validation and file I/O are outside the timer. The benchmark
reports p50 and p95 in microseconds, caller-owned scratch plus segment and
payload storage in bytes, then counts of correct, incomplete, incorrectly
selected/decoded, and failed calls. The last column shows the final result.
Use `direct`, `fast`, `linear` or `auto` as the reader name.

| Input | Linear p50 / p95 (µs) | Auto p50 / p95 (µs) |
| --- | ---: | ---: |
| Centered EAN-13, 256×128 | 3.42 / 3.58 | 3.17 / 3.25 |
| Yamato prepaid crop | 475 / 555 | 1,596 / 1,720 |
| Yamato Nekopos crop | 394 / 439 | 1,456 / 1,621 |
| Sagawa A5 crop | 1,090 / 1,167 | 3,191 / 3,346 |
| Sagawa L02 crop | 1,250 / 1,398 | 3,656 / 3,799 |
| Blank, 320×240 | 4.21 / 4.25 | 5.75 / 5.75 |
| Pseudorandom noise, 320×240 | 3,892 / 4,055 | 14,072 / 14,437 |

The two readers returned the expected outcome on all 100 calls for each row.
For the four label crops, linear storage ranged from 1,406 to 2,356 bytes.
Automatic storage was 14,194 bytes with a 256-byte payload and 64 QR segments.
These figures exclude the input, stack and executable. The automatic builds in
this table had Micro QR disabled. On two 480×180 mixed images the automatic
reader selected EAN-8 or QR according to aim, at p50 of 2.67 and 564 µs.

Four paired rounds compared the first review revision with the stricter
confirmation, lighting and selection fixes, alternating execution order. On
the centered EAN-13, median p50 in automatic mode went from 1.21 to 1.81 µs.
On Sagawa A5 it went from 1,001 to 1,114 µs in linear mode and from 3,156
to 3,266 µs in automatic mode. On the rotated two-tone QR fixture, automatic
p50 went from 898 to 949 µs. The fixture decodes within two million pixel
reads at gray levels 25/230, 0/255 and 45/91.

To check the cost of searching labels with different contrast, four paired
rounds compared the local-midpoint reader with the reader that also separates
groups of bars at quiet zones. Both builds enabled `linear` with Micro QR off,
and every timed call returned the expected payload. Across the four shipping
label crops, linear p50 increased by 21–65% and automatic p50 by 7–19%.
For example, on Yamato prepaid, linear p50 rose from 486 to 801 µs and
automatic p50 from 1,590 to 1,893 µs. The centered EAN-13 measured 1.8 µs
in both builds and both modes. Both readers returned `NotFound` on every
blank and noise frame. Noise increased linear p50 from 3.80 to 4.01 ms and
automatic p50 from 13.49 to 13.70 ms.

In a separate test, 480 synthetic JAN-13 images varied the ink, paper,
lighting gradient and a short shadow. Both readers decoded 329 with the JAN
alone. Adding a distant, higher-contrast EAN-8 preserved the selected JAN in
all 329. Of the other 151, the mixed image yielded the JAN in 5, the EAN-8
in 128 and `NotFound` in 18. With the outer margin cropped to a frame
width of 379 pixels, 267 of the 480 JANs decoded alone and all 267 also won
in the mixed image. Horizontal reflection and a 90° rotation preserved each
result for both frame sizes.

The default QR-only build was compared with revision `031735c` on all 12 QR
PGMs. Four paired rounds alternated execution order on the same host. Taking
the median across rounds for each image and the geometric mean across images,
Direct p50 was 286.8 µs before and 285.9 µs after. Fast p50 was 105.9 µs
before and 104.9 µs after. The V32 and V40 QR-only work counters matched
the baseline for both modes. The automatic reader decoded all 12 images.
Its p50 ranged from 38 µs on V1 to 7,947 µs on the uneven-lighting fixture.
These host results and label examples do not measure physical camera
recognition rates or MCU latency.
