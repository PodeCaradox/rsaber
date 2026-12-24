// In-game HUD like in Beat Saber: CoreGameHUDController with ComboUIController, ScoreUIController,
// ImmediateRankUIPanel, ScoreMultiplierUIController, SongProgressUIController and GameEnergyUIPanel.
// The panels stand upright at the places of the environment (prefabs BasicGameHUD, NarrowGameHUD),
// the sizes of the texts and bars are in HudWindow.slint. The animations are the clips
// FullComboLost and MultiplierIncreased and the timeline EnergyPanelReached0 (Hermite segments of
// the clips).

use std::rc::Rc;

use cgmath::{Quaternion, Rad, Rotation3, Vector3};

use crate::render::model::{Color, ModelRegistry, TubeLight, TubeLightParam, Window, WindowParam};
use crate::scene::format_score;
use crate::ui::slintimpl;
use crate::ui::{CircleHud, ComboHud, ComboLabelHud, ComboNumberHud, EnergyHud, EnergyIconHud, LineHud, MultiplierHud, RankHud, ScoreHud, UILoop};

use super::gameplay::Scoring;

type V3 = Vector3<f32>;

// Places of the panels in the space of Beat Saber [m] (x right, y up, z forward): root object of the
// HUD + LeftPanel (the right one is mirrored) and EnergyPanel.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct HudLayout {
    left: [f32; 3],
    right_x: f32,
    scale: f32, // Of the left and the right panel
    energy: [f32; 2], // y, z
    energy_unit: f32, // [m] Canvas unit of the EnergyPanel
    combo_y: f32, // [m] ComboPanel in the left panel
    score_y: f32, // [m] ScoreCanvas in the left panel
}

impl HudLayout {
    const fn new(x: f32, y: f32, z: f32, energy: [f32; 2], narrow: bool) -> Self {
        Self {
            left: [-x, y, z],
            right_x: x,
            scale: 1.0,
            energy,
            energy_unit: 0.02,
            // NarrowGameHUD, BasicGameHUD
            combo_y: if narrow { 1.303 } else { 1.43 },
            score_y: if narrow { 0.4 } else { 0.5 },
        }
    }

    // Values of the scenes of the environments, otherwise the ones of BasicGameHUD_Template.
    pub fn for_environment(name: &str) -> Self {
        const NARROW: bool = true;
        const BASIC: bool = false;

        match name.to_ascii_lowercase().trim_end_matches("environment") {
            "billie" => Self::new(3.2, 0.4, 7.0, [0.0, 6.5], BASIC),
            "collider" => Self::new(3.2, 0.4, 7.0, [-0.14, 7.75], BASIC),
            "gaga" => Self::new(3.2, 0.5, 7.0, [0.1, 6.5], BASIC),
            "halloween" => Self::new(2.0, 0.5, 7.0, [0.1, 6.5], NARROW),
            "halloween2026" => Self { right_x: 3.25, ..Self::new(3.3, 0.4, 7.5, [0.156, 7.75], BASIC) },
            "interscope" => Self::new(2.0, 0.4, 7.0, [0.1, 6.0], NARROW),
            "lattice" => Self::new(3.2, 0.4, 7.0, [-0.64, 6.0], NARROW),
            "linkinpark2" => Self::new(2.0, 0.44, 7.0, [0.06, 6.5], NARROW),
            "lizzo" => Self::new(3.2, 0.4, 7.0, [0.15, 7.75], BASIC),
            "pyro" => Self::new(3.02, -0.89, 5.63, [-0.47, 6.38], BASIC),
            "queen" => Self::new(2.0, 0.7, 7.31, [-0.1, 7.31], NARROW),
            "rockmixtape" => Self::new(3.02, -0.67, 5.63, [-0.135, 5.66], BASIC),
            "weave" => Self { scale: 0.8, energy_unit: 0.016, ..Self::new(2.0, 0.7, 4.8, [-0.5, 4.8], NARROW) },
            _ => Self::new(3.2, 0.4, 7.0, [-0.64, 7.75], BASIC),
        }
    }

    // Point of the left or right panel (offset in the panel [m], z towards the front) in the space
    // of rsaber (x right, y forward, z up).
    fn point(&self, right: bool, [x, y, z]: [f32; 3]) -> V3 {
        let panel_x = if right { self.right_x } else { self.left[0] };
        V3::new(panel_x + x * self.scale, self.left[2] + z * self.scale, self.left[1] + y * self.scale)
    }
}

// Segments of a curve of the clips: start time [s], then the factors of t^3, t^2, t and 1.
type Curve = [(f32, [f32; 4])];

fn eval(curve: &Curve, time: f32) -> f32 {
    let index = curve.partition_point(|(start, _)| *start <= time).max(1) - 1;
    let (start, [a, b, c, d]) = curve[index];
    let t = (time - start).max(0.0);
    ((a * t + b) * t + c) * t + d
}

const COMBO_LOST_DURATION: f32 = 1.05; // [s]
// ComboCanvas: rotation around z [deg] and local z [units].
const COMBO_LOST_ROT: &Curve = &[(0.0, [0.0, 0.0, 0.0, 0.0]), (0.1, [-41472.0, 5184.0, 0.0, 0.0]), (0.18333334, [162000.05, -16200.002, 0.0, 12.0]), (0.25, [-162000.05, 16200.002, 0.0, -12.0]), (0.31666666, [15113.701, -2644.8977, 0.0, 12.0]), (0.43333334, [0.0, 0.0, 0.0, 0.0])];
const COMBO_LOST_Z: &Curve = &[(0.0, [20000.0, -3000.0, 0.0, 0.0]), (0.1, [0.0, 0.0, 0.0, -10.0]), (0.43333334, [-1766.9081, 584.4794, 0.0, -10.0]), (0.65, [11.0404, -12.1678, 4.4349, -0.5337]), (1.05, [0.0, 0.0, 0.0, 0.0])];
// Lines: x (Line0 to the left, Line1 to the right) and width [units], alpha.
const COMBO_LOST_LINE_X: &Curve = &[(0.0, [-4915.794, 3195.2664, 0.0, 0.0]), (0.43333334, [0.0, 0.0, 0.0, 200.0])];
const COMBO_LOST_LINE_WIDTH: &Curve = &[(0.0, [-243331.81, 158165.67, 0.0, 100.0]), (0.43333334, [0.0, 0.0, 0.0, 10000.0])];
const COMBO_LOST_LINE_ALPHA: &Curve = &[(0.0, [900.8403, -139.8879, 0.0, 1.0]), (0.1, [0.1157, 0.3364, -0.9524, 0.502]), (1.05, [0.0, 0.0, 0.0, 0.0])];

const MULTIPLIER_DURATION: f32 = 0.8333333; // [s]
// TextPanel: rotation around z [deg], scale, local z [units].
const MULTIPLIER_ROT: &Curve = &[(0.0, [0.0, 0.0, 0.0, 0.0]), (0.13333334, [-128000.04, 9600.002, 0.0, 0.0]), (0.18333334, [28000.01, -4200.001, 0.0, 8.0]), (0.28333333, [-108000.02, 10800.002, 0.0, -6.0]), (0.35, [76031.984, -9503.999, 0.0, 10.0]), (0.43333334, [-15113.701, 2644.8977, 0.0, -12.0]), (0.55, [0.0, 0.0, 0.0, 0.0])];
const MULTIPLIER_SCALE: &Curve = &[(0.0, [-632.8123, 140.625, 0.0, 1.0]), (0.13333334, [11.4353, -13.7647, 3.75, 2.0]), (0.55, [65.9475, -24.9135, -1.7647, 2.0]), (0.8333333, [0.0, 0.0, 0.0, 1.0])];
const MULTIPLIER_Z: &Curve = &[(0.0, [126562.48, -25312.496, 0.0, 0.0]), (0.13333334, [1524.7058, -635.2941, 0.0, -150.0]), (0.55, [-9892.128, 3737.025, 264.7059, -150.0]), (0.8333333, [0.0, 0.0, 0.0, 0.0])];
// TextOverlayPanelOutline0 and TextOverlayPanelOutline1.
const OUTLINE_SCALE: [&Curve; 2] = [
    &[(0.0, [-632.8123, 126.5625, 0.0, 1.0]), (0.13333334, [0.0, 0.0, 0.0, 1.75]), (0.55, [65.9475, -28.0277, 0.0, 1.75]), (0.8333333, [0.0, 0.0, 0.0, 1.0])],
    &[(0.0, [-421.8749, 84.375, 0.0, 1.0]), (0.13333334, [0.0, 0.0, 0.0, 1.5]), (0.55, [43.965, -18.6851, 0.0, 1.5]), (0.8333333, [0.0, 0.0, 0.0, 1.0])],
];
const OUTLINE_Z: [&Curve; 2] = [
    &[(0.0, [84374.98, -16874.998, 0.0, 0.0]), (0.13333334, [1016.4706, -423.5294, 0.0, -100.0]), (0.55, [-6594.751, 2491.35, 176.4706, -100.0]), (0.8333333, [0.0, 0.0, 0.0, 0.0])],
    &[(0.0, [42187.49, -8437.499, 0.0, 0.0]), (0.13333334, [508.2353, -211.7647, 0.0, -50.0]), (0.55, [-3297.3755, 1245.675, 88.2353, -50.0]), (0.8333333, [0.0, 0.0, 0.0, 0.0])],
];
const OUTLINE_ALPHA: [f32; 2] = [0.5019608, 0.2509804];
// AnimationCircle: scale and alpha.
const CIRCLE_SCALE: &Curve = &[(0.0, [-319.6022, 70.7386, 0.0, 1.0]), (0.13333334, [13.1059, -6.9444, 1.8182, 1.5]), (0.55, [-140.2693, 54.5724, 2.8571, 2.0]), (0.8333333, [0.0, 0.0, 0.0, 4.0])];
const CIRCLE_ALPHA: &Curve = &[(0.0, [-0.33, 0.2722, 0.0, 0.098]), (0.55, [11.0344, -4.6896, 0.0, 0.1255]), (0.8333333, [0.0, 0.0, 0.0, 0.0])];

// Timeline EnergyPanelReached0 (GameEnergyUIPanel._playableDirector, once when the energy reaches 0),
// sizes in units of the EnergyPanel.
const ENERGY_FAIL_DURATION: f32 = 2.5; // [s]
const ENERGY_LASER_END: f32 = 0.7; // [s] Control Track (1), the Laser is active from the start
const ENERGY_FAIL_ICON_START: f32 = 0.06666667; // [s] Control Track, the FailIcon stays
// BarBG: sizeDelta (anchored to the 187 units of the panel), alpha.
const ENERGY_BAR_WIDTH: &Curve = &[(0.0, [-433.4199, -358.7922, 4236.1284, -90.0]), (1.55, [0.0, 0.0, 0.0, 4000.0])];
const ENERGY_BAR_HEIGHT: &Curve = &[(0.0, [-2608.656, 178.5602, 90.9837, 4.5]), (0.15, [-6.4045, 24.7575, -31.5325, 13.361]), (1.3, [0.0, 0.0, 0.0, 0.1])];
const ENERGY_BAR_ALPHA: &Curve = &[(0.0, [32.3364, 5.7909, -6.1967, 0.749]), (0.2, [0.0, 0.0, 0.0, 0.0])];
// EnergyIconEmpty (anchored to the left side, pivot left) and EnergyIconFull (right side), alpha.
const ENERGY_ICON_EMPTY_X: &Curve = &[(0.0, [9359.5273, 3636.5857, -1722.7439, -55.0]), (0.15, [0.0, 0.0, 0.0, -200.0])];
const ENERGY_ICON_FULL_X: &Curve = &[(0.0, [-13001.3516, -2588.4832, 1654.1362, 54.0]), (0.15, [0.0, 0.0, 0.0, 200.0])];
const ENERGY_ICON_ALPHA: &Curve = &[(0.0, [443.8635, -99.8693, 0.0, 0.749]), (0.15, [0.0, 0.0, 0.0, 0.0])];
// Laser (TubeBloomPrePassLight across the panel, 40 units in front of it): length, width, alpha.
const ENERGY_LASER_LENGTH: &Curve = &[(0.0, [0.0, 0.0, 9677.3232, 0.1]), (1.0333333, [0.0, 0.0, 0.0, 10000.0])];
const ENERGY_LASER_WIDTH: &Curve = &[(0.0, [-98537.1719, 8965.3984, 63.7497, 0.1]), (0.06666667, [-26.5946, 66.3808, -54.6928, 15.0]), (0.8166667, [0.0, 0.0, 0.0, 0.1])];
const ENERGY_LASER_ALPHA: &Curve = &[(0.0, [0.0, 0.0, 0.0, 1.0]), (0.15, [-12.7856, 16.4785, -7.0457, 1.0]), (0.55, [0.0, 0.0, 0.0, 0.0])];
const ENERGY_LASER_COLOR: [f32; 3] = [1.0, 0.01444, 0.01444]; // Linear, (1, 0.1255, 0.1255) in gamma space
const ENERGY_LASER_Z: f32 = -40.0; // [units]
const ENERGY_LASER_GLOW: f32 = 5.2; // BakedBloom: Parametric3SliceSpriteController._widthMultiplier
const ENERGY_PANEL_SIZE: (f32, f32) = (187.0, 14.0); // [units]
const ENERGY_ICON_SIZE: f32 = 8.0; // [units]

// Unity: Mathf.GammaToLinearSpace (UI materials with GAMMA_TO_LINEAR_ALPHA).
fn gamma_to_linear(value: f32) -> f32 {
    if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
}

// Rotation around the z axis of Unity (counterclockwise for the player) [deg].
fn rot_z(angle: f32) -> Quaternion<f32> {
    Quaternion::from_angle_y(Rad(-angle.to_radians()))
}

// Beat Saber: ImmediateRankUIPanel.RefreshUI, the text changes with at least 0.1 %, format {0:P1}
// (German like the texts of rsaber).
fn percent_changed(prev: f32, relative: f32) -> bool {
    (prev - relative).abs() >= 0.001
}

fn format_percent(relative: f32) -> String {
    format!("{:.1} %", relative * 100.0).replace('.', ",")
}

// Centers of the icons of the EnergyPanel, which fly away (empty, full) [units].
fn energy_icon_centers(t: f32) -> [f32; 2] {
    let side = (ENERGY_PANEL_SIZE.0 - ENERGY_ICON_SIZE) * 0.5;
    [eval(ENERGY_ICON_EMPTY_X, t) - side, eval(ENERGY_ICON_FULL_X, t) + side]
}

// Beat Saber: GameEnergyCounter.batteryEnergy.
fn battery_energy(energy: f32, lives: u32) -> i32 {
    (energy * lives as f32 + 0.5).floor() as i32
}

const PANEL_WINDOW: (f32, f32) = (1.4, 2.4); // [m] 420 x 720 px, from -0.2 m to 2.2 m
const RIGHT_WINDOW: (f32, f32) = (1.2, 1.7); // [m] 360 x 510 px, from 0.15 m to 1.85 m
const RANK_WINDOW: (f32, f32) = (1.32, 0.99); // [m] 240 x 180 px, font size 120 px = 0.66 m
const RANK_Y: f32 = -0.41; // [m] ImmediateRankText in the ScoreCanvas
const MULTIPLIER_Y: f32 = 1.3; // [m] MultiplierCanvas in the right panel
const TEXT_PANEL_OFFSET: [f32; 2] = [-0.013, -0.058]; // [m] TextPanel in the MultiplierCanvas
const LINE_SIZE: (f32, f32) = (0.998, 0.058); // [m] Sprite Rect16 on 100 x 6 units, 0.1 units of its edge are transparent
const LINE_MARGIN: f32 = 0.002; // [m]
const LINE_Y: f32 = 0.35; // [m]

pub struct Hud {
    visible: bool,
    layout: HudLayout,
    ui_loop: UILoop,
    panel: slintimpl::Weak<ComboHud>,
    rank: slintimpl::Weak<RankHud>,
    number: (Rc<Window>, slintimpl::Weak<ComboNumberHud>),
    lines: [Rc<Window>; 2],
    right: slintimpl::Weak<ScoreHud>,
    multiplier: [(Rc<Window>, slintimpl::Weak<MultiplierHud>); 3], // TextPanel and the outlines
    circle: Rc<Window>,
    energy: slintimpl::Weak<EnergyHud>,
    energy_icons: [Rc<Window>; 2], // Empty, full, only while the icons fly away
    energy_laser: Rc<TubeLight>,
    energy_failed: Option<f32>, // [s] Since the energy reached 0
    combo_lost: Option<f32>, // [s] Since the full combo was lost
    increased: Option<f32>, // [s] Since the multiplier increased
    shown_multiplier: u32,
    shown_percent: f32,
}

impl Hud {
    pub fn new(model_reg: &mut ModelRegistry, ui_loop: &UILoop, env_name: &str, visible: bool, advanced: bool, battery_lives: u32) -> Self {
        let layout = HudLayout::for_environment(env_name);
        let scale = layout.scale;

        let place = |window: &Rc<Window>, (width, height): (f32, f32), pos: V3| {
            window.set_visible(visible);
            window.set_scale(width * scale, height * scale);
            window.set_pos(&pos);
        };

        // Left panel.

        let score_y = (2.2 - layout.score_y) * 300.0; // [px]
        let panel = model_reg.create(WindowParam::new(420, 720, move || {
            let hud = ComboHud::new().unwrap();
            hud.set_advanced(advanced);
            hud.set_score_y(score_y);
            hud
        }));
        place(&panel, PANEL_WINDOW, layout.point(false, [0.0, 1.0, 0.0]));

        let rank = model_reg.create(WindowParam::new(240, 180, || RankHud::new().unwrap()));
        place(&rank, RANK_WINDOW, layout.point(false, [0.0, layout.score_y + RANK_Y, 0.0]));
        rank.set_visible(visible && advanced); // CoreGameHUDController.Initialize: _immediateRankGO

        let label = model_reg.create(WindowParam::new(480, 120, || ComboLabelHud::new().unwrap()));
        place(&label, (1.2 * 0.7, 0.3), layout.point(false, [0.0, layout.combo_y + 0.13, 0.0]));

        let number = model_reg.create(WindowParam::new(420, 120, || ComboNumberHud::new().unwrap()));
        place(&number, (1.4, 0.4), layout.point(false, [0.0, layout.combo_y - 0.16, 0.0]));

        let lines = [1.0, -1.0].map(|side| {
            let line = model_reg.create(WindowParam::new(4, 4, || LineHud::new().unwrap()));
            place(&line, LINE_SIZE, layout.point(false, [0.0, layout.combo_y + side * LINE_Y, 0.0]));
            line
        });

        // Right panel.

        let right = model_reg.create(WindowParam::new(360, 510, move || {
            let hud = ScoreHud::new().unwrap();
            hud.set_advanced(advanced); // CoreGameHUDController.Initialize: _songProgressPanelGO
            hud
        }));
        place(&right, RIGHT_WINDOW, layout.point(true, [0.0, 1.0, 0.0]));

        let multiplier = [0, 1, 2].map(|index| {
            let window = model_reg.create(WindowParam::new(200, 200, || MultiplierHud::new().unwrap()));
            place(&window, (1.0, 1.0), layout.point(true, [TEXT_PANEL_OFFSET[0], MULTIPLIER_Y + TEXT_PANEL_OFFSET[1], 0.0]));
            window.set_visible(visible && index == 0);

            let weak = window.as_weak::<MultiplierHud>();
            (window, weak)
        });

        let circle = model_reg.create(WindowParam::new(300, 300, || CircleHud::new().unwrap()));
        place(&circle, (1.0, 1.0), layout.point(true, [0.0, MULTIPLIER_Y, 0.0]));
        circle.set_visible(false);

        // Energy.

        let energy = model_reg.create(WindowParam::new(1122, 84, move || {
            let hud = EnergyHud::new().unwrap();
            hud.set_battery_lives(battery_lives as i32);
            hud.set_battery_energy(battery_lives as i32);
            hud
        }));
        energy.set_visible(visible);
        energy.set_scale(187.0 * layout.energy_unit, 14.0 * layout.energy_unit);
        energy.set_pos(&V3::new(0.0, layout.energy[1], layout.energy[0]));

        let energy_icons = [false, true].map(|full| {
            let icon = model_reg.create(WindowParam::new(48, 48, move || {
                let hud = EnergyIconHud::new().unwrap();
                hud.set_full(full);
                hud
            }));
            icon.set_scale(ENERGY_ICON_SIZE * layout.energy_unit, ENERGY_ICON_SIZE * layout.energy_unit);
            icon.set_visible(false);
            icon
        });

        let energy_laser = model_reg.create(TubeLightParam::new());
        energy_laser.set_glow_param([1.0 / ENERGY_LASER_GLOW, 1.0, 0.0, 0.001]);
        energy_laser.set_visible(false);

        let number_weak = number.as_weak::<ComboNumberHud>();

        Self {
            visible,
            layout,
            ui_loop: ui_loop.clone(),
            panel: panel.as_weak::<ComboHud>(),
            rank: rank.as_weak::<RankHud>(),
            number: (number, number_weak),
            lines,
            right: right.as_weak::<ScoreHud>(),
            multiplier,
            circle,
            energy: energy.as_weak::<EnergyHud>(),
            energy_icons,
            energy_laser,
            energy_failed: None,
            combo_lost: None,
            increased: None,
            shown_multiplier: 1,
            shown_percent: -1.0,
        }
    }

    // Place for the performance display above the left panel: bottom center.
    pub fn perf_pos(&self) -> V3 {
        self.layout.point(false, [0.0, 2.25, 0.0])
    }

    pub fn set_fps(&self, fps: i32) {
        let weak = self.panel.clone();

        self.ui_loop.add_callback(move || {
            if let Some(window) = weak.upgrade() {
                window.set_fps(fps);
            }
        });
    }

    // Values changed (combo, score, multiplier, energy).
    pub fn set_values(&mut self, scoring: &Scoring, no_fail: bool) {
        let (relative, rank) = scoring.get_rank(no_fail);
        let percent_opt = percent_changed(self.shown_percent, relative).then(|| format_percent(relative));

        if percent_opt.is_some() {
            self.shown_percent = relative;
        }

        // ComboUIController.HandleComboBreakingEventHappened: only once.
        if scoring.combo_broken && self.combo_lost.is_none() {
            self.combo_lost = Some(0.0);
        }

        // ScoreMultiplierUIController.HandleMultiplierDidChange: animation, when it increases.
        let multiplier = scoring.multiplier;

        if multiplier > self.shown_multiplier {
            self.increased = Some(0.0);
        }

        if multiplier != self.shown_multiplier {
            self.shown_multiplier = multiplier;

            for (_, weak) in &self.multiplier {
                let weak = weak.clone();

                self.ui_loop.add_callback(move || {
                    if let Some(window) = weak.upgrade() {
                        window.set_multiplier(multiplier as i32);
                    }
                });
            }
        }

        let score = format_score(scoring.get_modified_score(no_fail));
        let combo = scoring.combo.try_into().unwrap_or(i32::MAX);
        let energy = scoring.energy;
        let battery_energy = battery_energy(energy, scoring.battery_lives());

        // GameEnergyUIPanel.RefreshEnergyUI: once (the event is removed), not without fail (the panel
        // is inactive).
        if energy <= 0.00001 && !no_fail && self.energy_failed.is_none() {
            self.energy_failed = Some(0.0);
        }

        let (panel, rank_weak, number, energy_weak) = (self.panel.clone(), self.rank.clone(), self.number.1.clone(), self.energy.clone());

        self.ui_loop.add_callback(move || {
            if let Some(window) = panel.upgrade() {
                window.set_score(score.into());

                if let Some(percent) = percent_opt {
                    window.set_percent(percent.into());
                }
            }

            if let Some(window) = rank_weak.upgrade() {
                window.set_rank(rank.into());
            }

            if let Some(window) = number.upgrade() {
                window.set_combo(combo);
            }

            if let Some(window) = energy_weak.upgrade() {
                window.set_energy(energy);
                window.set_battery_energy(battery_energy);
            }
        });
    }

    pub fn set_ring(&self, fill: f32) {
        let weak = self.right.clone();

        self.ui_loop.add_callback(move || {
            if let Some(window) = weak.upgrade() {
                window.set_multiplier_progress(fill);
            }
        });
    }

    // SongProgressUIController: song time and length [s].
    pub fn set_song_time(&self, time: f32, length: f32) {
        let weak = self.right.clone();
        let second = time.min(length).max(0.0) as u32;
        let end = length.max(0.0) as u32;
        let progress = (time / length).clamp(0.0, 1.0);

        self.ui_loop.add_callback(move || {
            if let Some(window) = weak.upgrade() {
                // _progressMinutesFormatString: two digits for songs of at least 10 minutes.
                window.set_minutes(if end >= 600 { format!("{:02}", second / 60) } else { (second / 60).to_string() }.into());
                window.set_seconds(format!("{:02}", second % 60).into());
                window.set_duration_minutes((end / 60).to_string().into());
                window.set_duration_seconds(format!("{:02}", end % 60).into());
                window.set_long_song(end >= 600);
                window.set_progress(progress);
            }
        });
    }

    // Animations, every frame. dt [s].
    pub fn update(&mut self, dt: f32) {
        if !self.visible {
            return;
        }

        let layout = self.layout;
        let scale = layout.scale;

        if let Some(time) = &mut self.combo_lost && *time <= COMBO_LOST_DURATION {
            *time += dt;
            let t = *time;

            if t > COMBO_LOST_DURATION {
                // FullComboLostIdle: the lines are disabled.
                for line in &self.lines {
                    line.set_visible(false);
                }

                self.number.0.set_rot(&rot_z(0.0));
                self.number.0.set_pos(&layout.point(false, [0.0, layout.combo_y - 0.16, 0.0]));
            } else {
                // The number turns around the center of the panel.
                let rot = rot_z(eval(COMBO_LOST_ROT, t));
                let pivot = layout.point(false, [0.0, layout.combo_y, eval(COMBO_LOST_Z, t) * 0.01]);
                self.number.0.set_rot(&rot);
                self.number.0.set_pos(&(pivot + rot * V3::new(0.0, 0.0, -0.16 * scale)));

                let x = eval(COMBO_LOST_LINE_X, t) * 0.01;
                let width = eval(COMBO_LOST_LINE_WIDTH, t) * 0.01 - LINE_MARGIN;
                let opacity = gamma_to_linear(eval(COMBO_LOST_LINE_ALPHA, t).clamp(0.0, 1.0));

                for (line, side) in self.lines.iter().zip([1.0, -1.0]) {
                    line.set_scale(width * scale, LINE_SIZE.1 * scale);
                    line.set_pos(&layout.point(false, [-side * x, layout.combo_y + side * LINE_Y, 0.0]));
                    line.set_opacity(opacity);
                }
            }
        }

        if let Some(time) = &mut self.energy_failed && *time <= ENERGY_FAIL_DURATION {
            let t = *time;
            *time += dt;

            let unit = layout.energy_unit;
            let point = |x: f32, z: f32| V3::new(x * unit, layout.energy[1] + z * unit, layout.energy[0]);

            // Bar and fail icon in the window of the panel (6 px per unit).
            let width = (ENERGY_PANEL_SIZE.0 + eval(ENERGY_BAR_WIDTH, t)) * 6.0;
            let height = eval(ENERGY_BAR_HEIGHT, t) * 6.0;
            let alpha = eval(ENERGY_BAR_ALPHA, t).clamp(0.0, 1.0);
            let fail_icon = t >= ENERGY_FAIL_ICON_START;
            let weak = self.energy.clone();

            self.ui_loop.add_callback(move || {
                if let Some(window) = weak.upgrade() {
                    window.set_failing(true);
                    window.set_fail_icon(fail_icon);
                    window.set_bar_width(width);
                    window.set_bar_height(height);
                    window.set_bar_alpha(alpha);
                }
            });

            let icon_alpha = eval(ENERGY_ICON_ALPHA, t).clamp(0.0, 1.0);

            for (icon, x) in self.energy_icons.iter().zip(energy_icon_centers(t)) {
                icon.set_pos(&point(x, 0.0));
                icon.set_opacity(gamma_to_linear(icon_alpha));
                icon.set_visible(icon_alpha > 0.0);
            }

            let laser_alpha = eval(ENERGY_LASER_ALPHA, t);
            let length = eval(ENERGY_LASER_LENGTH, t) * unit;
            let radius = eval(ENERGY_LASER_WIDTH, t).max(0.0) * ENERGY_LASER_GLOW * 0.5 * unit;
            self.energy_laser.set_color(&Color(ENERGY_LASER_COLOR.map(|value| value * laser_alpha)));
            // The tube runs along its local z axis: across the track, centered.
            self.energy_laser.set_transform(&V3::new(radius, radius, length), &Quaternion::from_angle_y(Rad(std::f32::consts::FRAC_PI_2)), &(point(0.0, ENERGY_LASER_Z) - V3::new(length * 0.5, 0.0, 0.0)));
            self.energy_laser.set_visible(t < ENERGY_LASER_END && laser_alpha > 0.0);
        }

        if let Some(time) = &mut self.increased {
            *time += dt;
            let t = *time;
            let running = t <= MULTIPLIER_DURATION;

            // MultiplierIdle: the outlines and the circle are inactive.
            for (window, _) in &self.multiplier[1..] {
                window.set_visible(running);
            }

            self.circle.set_visible(running);

            let place = |window: &Rc<Window>, scale_mul: f32, z: f32, rot: Quaternion<f32>| {
                window.set_scale(scale_mul * scale, scale_mul * scale);
                window.set_pos(&layout.point(true, [TEXT_PANEL_OFFSET[0], MULTIPLIER_Y + TEXT_PANEL_OFFSET[1], z * 0.01]));
                window.set_rot(&rot);
            };

            if running {
                place(&self.multiplier[0].0, eval(MULTIPLIER_SCALE, t), eval(MULTIPLIER_Z, t), rot_z(eval(MULTIPLIER_ROT, t)));

                for index in 0..2 {
                    let window = &self.multiplier[index + 1].0;
                    place(window, eval(OUTLINE_SCALE[index], t), eval(OUTLINE_Z[index], t), rot_z(0.0));
                    window.set_opacity(gamma_to_linear(OUTLINE_ALPHA[index]));
                }

                let circle_scale = eval(CIRCLE_SCALE, t) * scale;
                self.circle.set_scale(circle_scale, circle_scale);
                self.circle.set_opacity(gamma_to_linear(eval(CIRCLE_ALPHA, t).clamp(0.0, 1.0)));
            } else {
                place(&self.multiplier[0].0, 1.0, 0.0, rot_z(0.0));
                self.increased = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_by_environment() {
        assert_eq!(HudLayout::for_environment("GridEnvironment"), HudLayout::for_environment("DefaultEnvironment"));

        let weave = HudLayout::for_environment("WeaveEnvironment");
        let point = weave.point(true, [0.0, MULTIPLIER_Y, 0.0]);
        assert!((point.x - 2.0).abs() < 1.0e-6 && (point.y - 4.8).abs() < 1.0e-6 && (point.z - 1.74).abs() < 1.0e-5);

        // The halves of the template: 3.2 m to the sides, upright.
        let grid = HudLayout::for_environment("GridEnvironment");
        assert_eq!(grid.point(false, [0.0; 3]), V3::new(-3.2, 7.0, 0.4));
    }

    #[test]
    fn combo_lost_clip() {
        assert_eq!(eval(COMBO_LOST_LINE_WIDTH, 0.0), 100.0);
        assert!((eval(COMBO_LOST_LINE_WIDTH, 0.4333) - 10000.0).abs() < 5.0);
        assert_eq!(eval(COMBO_LOST_LINE_WIDTH, 0.8), 10000.0);
        assert!((eval(COMBO_LOST_LINE_ALPHA, 0.0999) - 0.502).abs() < 0.01);
        assert!(eval(COMBO_LOST_LINE_ALPHA, 1.049).abs() < 0.01);
        assert!((eval(COMBO_LOST_ROT, 0.1833) - 12.0).abs() < 0.1);
        assert!((eval(COMBO_LOST_Z, 0.0999) + 10.0).abs() < 0.1);
    }

    // Keys of the clip of EnergyPanelReached0: the segments meet at the keys.
    #[test]
    fn energy_reached_0_clip() {
        for (curve, joints) in [(ENERGY_BAR_WIDTH, vec![1.55]), (ENERGY_BAR_HEIGHT, vec![0.15, 1.3]), (ENERGY_BAR_ALPHA, vec![0.2]), (ENERGY_ICON_ALPHA, vec![0.15]), (ENERGY_LASER_LENGTH, vec![1.0333333]), (ENERGY_LASER_WIDTH, vec![0.06666667, 0.8166667]), (ENERGY_LASER_ALPHA, vec![0.15, 0.55])] {
            for joint in joints {
                let (before, after) = (eval(curve, joint - 1.0e-5), eval(curve, joint + 1.0e-5));
                assert!((before - after).abs() < 0.2_f32.max(after.abs() * 0.01), "{joint}: {before} {after}");
            }
        }

        assert_eq!(energy_icon_centers(0.0), [-55.0 - 89.5, 54.0 + 89.5]);
        assert!((energy_icon_centers(1.0)[1] - 289.5).abs() < 1.0e-3);
        // Widest laser after 4 frames, gone after 0.55 s.
        assert!((eval(ENERGY_LASER_WIDTH, 0.0667) - 15.0).abs() < 0.1);
        assert_eq!(eval(ENERGY_LASER_ALPHA, 0.6), 0.0);
    }

    #[test]
    fn multiplier_increased_clip() {
        assert_eq!(eval(MULTIPLIER_SCALE, 0.0), 1.0);
        assert!((eval(MULTIPLIER_SCALE, 0.1333) - 2.0).abs() < 0.01);
        assert!((eval(MULTIPLIER_SCALE, 0.8332) - 1.0).abs() < 0.01);
        assert!((eval(MULTIPLIER_Z, 0.1333) + 150.0).abs() < 0.5);
        assert!((eval(CIRCLE_SCALE, 0.8332) - 4.0).abs() < 0.02);
        assert!(eval(CIRCLE_ALPHA, 0.8332).abs() < 0.002);
        assert!((eval(OUTLINE_SCALE[0], 0.3) - 1.75).abs() < 1.0e-6);
    }

    #[test]
    fn texts() {
        assert!(percent_changed(-1.0, 1.0));
        assert!(!percent_changed(0.9, 0.9005) && percent_changed(0.9, 0.9011));
        assert_eq!(format_percent(0.9554), "95,5 %");
        assert_eq!((battery_energy(1.0, 4), battery_energy(0.75, 4), battery_energy(0.0, 4)), (4, 3, 0));
    }
}
