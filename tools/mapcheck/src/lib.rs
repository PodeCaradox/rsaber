// Map parsing modules of rsaber_lib, compiled standalone (see Cargo.toml).

#![allow(dead_code, unused_imports, unfulfilled_lint_expectations, unexpected_cfgs, clippy::all)]

mod shim;

pub use shim::{asset, render};

#[path = "../../../lib/src/ease.rs"]
pub mod ease;
#[path = "../../../lib/src/lightbox.rs"]
pub mod lightbox;
#[path = "../../../lib/src/songdef.rs"]
pub mod songdef;
#[path = "../../../lib/src/songinfo.rs"]
pub mod songinfo;

pub mod check;
