//! Route the Linux package in GPUI Kit's cross-platform lockfile to GPUI Fast.
//! Linux consumers select Fast for both the platform and its matching core.
#![cfg(any(target_os = "linux", target_os = "freebsd"))]

pub use fast::{current_platform, linux_platform};
