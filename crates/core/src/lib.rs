//! SizeCraft core: disk usage scanning and analysis.

pub mod cleanup;
pub mod dupes;
pub mod explain;
pub mod expr;
pub mod export;
pub mod format;
pub mod mft;
pub mod node;
pub mod photos;
pub mod programs;
pub mod scan;
pub mod schedule;
pub mod search;
pub mod settings;
pub mod snapshot;
pub mod stats;
pub mod treemap;
mod sys;
pub use sys::{DriveInfo, connect_share, copy_to, delete_permanently, drives, empty_recycle_bin, list_shares, move_to, read_password, recycle, recycle_bin_size, set_compression, set_owner, show_in_explorer, thumbnail};

pub use node::{Node, attr};
pub use scan::{ScanOptions, ScanProgress, scan, scan_many, split_roots};
