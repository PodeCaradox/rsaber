// Gameplay modules of rsaber_lib, compiled standalone for their unit tests (see Cargo.toml).

#![allow(dead_code, unused_imports, unfulfilled_lint_expectations, unexpected_cfgs, clippy::all)]

#[path = "../../../lib/src/modifiers.rs"]
pub mod modifiers;

#[path = "../../../lib/src/scene/repo/gameplay.rs"]
pub mod gameplay;

#[path = "../../../lib/src/audio/duration.rs"]
pub mod duration;

#[path = "../../../lib/src/animcurve.rs"]
pub mod animcurve;

#[path = "../../../lib/src/scene/repo/pausefx.rs"]
pub mod pausefx;

#[path = "../../../lib/src/audio/latency.rs"]
pub mod latency;

#[path = "../../../lib/src/audio/notesound.rs"]
pub mod notesound;

#[path = "../../../lib/src/scene/repo/notemove.rs"]
pub mod notemove;
