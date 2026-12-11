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
// Movement of the objects like in Beat Saber, dependency free: its unit tests run here in CI.
#[path = "../../../lib/src/scene/repo/notemove.rs"]
pub mod notemove;

pub mod check;
