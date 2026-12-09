//! The crate's tests through its public interface, one module per part of `src`, in one
//! test binary.

#[path = "api_tests.rs"]
mod api;

#[path = "catalog/tests.rs"]
mod catalog;

#[path = "component/tests.rs"]
mod component;

#[cfg(all(any(windows, target_os = "macos"), feature = "installer"))]
#[path = "install/velopack_installer/tests.rs"]
mod install_velopack_installer;

#[path = "manifest/tests.rs"]
mod manifest;

#[path = "statistics/tests.rs"]
mod statistics;

#[path = "tests.rs"]
mod lib_tests;

#[path = "announcements/tests.rs"]
mod announcements;
