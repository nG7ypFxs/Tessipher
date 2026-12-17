//! Embedded QR decoding with caller-owned memory and no heap allocation.
//!
//! The [`core`] module decodes sampled QR Model 2 matrices. The optional
//! image-detection module scans a borrowed Gray8 region and is enabled by default
//! through the `detect` feature. Disable default features for matrix-only
//! builds; enable `micro-qr` for Micro QR matrix decoding and
//! `micro-qr-detect` for Micro QR image detection. The `linear` feature adds
//! linear barcode reading and automatic QR/linear selection on Gray8 images.
//!
//! The package and Rust library are both named `tessipher`, so applications can
//! write `use tessipher::core::Matrix;`.
//!
//! For sampled Model 2 matrices, [`core::scratch_bytes`] permits smaller allocations
//! when the version is known (460 bytes at V1). Image detection and tracking use
//! the version-independent [`core::SCRATCH_BYTES`] bound. Micro QR matrix and image
//! decoding use `core::MICRO_SCRATCH_BYTES` when the Micro QR features are enabled.
//!
//! ```
//! # #[cfg(feature = "detect")]
//! # fn main() -> Result<(), tessipher::detect::Error> {
//! use tessipher::{Config, GrayImage, Segment};
//! let config = Config::<8, 8>::default();
//! let required = tessipher::memory_requirements(&config)?;
//! assert_eq!(required.core_bytes, tessipher::core::SCRATCH_BYTES);
//! assert_eq!(required.detector_bytes, 4557);
//! let pixels = [255; 64];
//! let image = GrayImage::new(&pixels, 8, 8, 8)?;
//! let mut detector_scratch = [0; 4557];
//! let mut core_scratch = [0; tessipher::core::SCRATCH_BYTES];
//! let mut payload = [0; 32];
//! let mut segments = [Segment::EMPTY; 4];
//! let result = tessipher::decode_gray(image, &config, &mut detector_scratch,
//!     &mut core_scratch, &mut payload, &mut segments);
//! assert_eq!(result, Err(tessipher::detect::Error::NotFound));
//! # Ok(())
//! # }
//! # #[cfg(not(feature = "detect"))]
//! # fn main() {}
//! ```
#![no_std]
#![forbid(unsafe_code)]

#[cfg(feature = "linear")]
pub mod auto;
pub mod core;
#[cfg(feature = "detect")]
pub mod detect;
#[cfg(feature = "linear")]
pub mod linear;

pub use core::{decode as decode_matrix, Decoded, Matrix, Segment};
#[cfg(feature = "micro-qr")]
pub use core::{
    decode_micro as decode_micro_matrix, MicroDecoded, MicroEcLevel, MicroMatrix, MicroVersion,
};

#[cfg(feature = "detect")]
pub use detect::{
    decode as decode_gray, decode_with_mode as decode_gray_with_mode,
    decode_with_sampling as decode_gray_with_sampling,
    decode_with_sampling_cached as decode_gray_with_sampling_cached,
    decode_with_stats as decode_gray_with_stats, Config, DefaultConfig, Detection, DetectionMode,
    GrayImage, Rect, SamplingStrategy, Stats, TrackHint, Tracker, TrackerState, TrackerStats,
};
#[cfg(all(feature = "detect", feature = "micro-qr-detect"))]
pub use detect::{
    decode_micro as decode_micro_gray,
    decode_micro_with_sampling as decode_micro_gray_with_sampling,
    decode_micro_with_stats as decode_micro_gray_with_stats, MicroDetection,
};

/// Minimum scratch requirements, independent of configured image dimensions.
/// Optional Fast storage is queried with [`Config::scratch_bytes_for_mode`].
#[cfg(feature = "detect")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryRequirements {
    /// Core scratch bytes for matrix decoding.
    pub core_bytes: usize,
    /// Detector scratch bytes for the validated finder capacity.
    pub detector_bytes: usize,
    /// Required alignment for both byte scratch buffers.
    pub alignment: usize,
}

/// Returns scratch requirements after validating all configuration settings.
///
/// Does not include payload or segment storage. Returns [`detect::Error::InvalidConfig`]
/// for invalid budgets or compile-time dimensions.
#[cfg(feature = "detect")]
pub fn memory_requirements<const W: usize, const H: usize>(
    config: &Config<W, H>,
) -> Result<MemoryRequirements, detect::Error> {
    Ok(MemoryRequirements {
        core_bytes: core::SCRATCH_BYTES,
        detector_bytes: config.scratch_bytes()?,
        alignment: 1,
    })
}
