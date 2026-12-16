//! What differs by operating system, behind one interface for the other crates (SPEC §10):
//!
//! - [`private`]: files and folders only their owner can read (key files, the API token, the data folder): Unix
//!   modes 0600 and 0700; on Windows, an access list for the user, SYSTEM and the Administrators only.
//! - [`disk`]: free disk space, and whether a folder is on a network file system.
//! - [`path`]: canonical paths, file names as bytes, and record paths (`/` separators) joined to local folders.
//! - [`process`]: programs started in the background, without a console window.
//! - [`staging`]: files written before they are moved into place, in a fresh private folder, never through a link.
//! - [`term`]: hidden input at a terminal (passphrases) and colours.
//! - [`vfs`]: the user's folders (library, downloads, imports), on `std::fs` or, on Android, through the system's
//!   document providers.
//!
//! The Windows calls are in one module, the only place the workspace allows unsafe code outside the app's Qt bridge.

#![cfg_attr(test, allow(clippy::disallowed_methods, reason = "unit tests: plain files on the host"))]
#![warn(missing_docs)]

pub mod disk;
pub mod path;
pub mod private;
pub mod process;
pub mod staging;
pub mod term;
pub mod vfs;

#[cfg(windows)]
#[allow(unsafe_code)]
#[allow(clippy::disallowed_methods, reason = "private files and folders: the data folder and key files")]
mod windows;
