//! Build identity embedded at compile time by `build.rs`. A missing value is
//! the literal `unknown`, never a guess.

pub const UNKNOWN: &str = "unknown";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const COMMIT: &str = env!("GENAIMAGE_BUILD_COMMIT");
/// UTC `SOURCE_DATE_EPOCH`, else the git commit time when the commit came from git.
pub const COMMIT_DATE: &str = env!("GENAIMAGE_COMMIT_DATE");
pub const LONG_VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    " (commit ",
    env!("GENAIMAGE_BUILD_COMMIT"),
    ", commit date ",
    env!("GENAIMAGE_COMMIT_DATE"),
    ")"
);

#[cfg(test)]
#[allow(dead_code)]
mod build_support {
    include!("../../build_support.rs");
}
