//! Build identity embedded at compile time by `build.rs`. A missing value is
//! the literal `unknown`, never a guess.

pub const UNKNOWN: &str = "unknown";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const COMMIT: &str = env!("GENAIMAGE_BUILD_COMMIT");
/// The `SOURCE_DATE_EPOCH` time when set, otherwise the commit time, in UTC.
pub const DATE: &str = env!("GENAIMAGE_BUILD_DATE");
pub const LONG_VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    " (commit ",
    env!("GENAIMAGE_BUILD_COMMIT"),
    ", built ",
    env!("GENAIMAGE_BUILD_DATE"),
    ")"
);
