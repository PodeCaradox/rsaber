// Burn marks of the sabers on the floor like in Beat Saber:
//
// - SaberBurnMarkArea: where a blade crosses the floor (a plane 1 cm above it, within the area
//   of the player), every frame adds a segment from the last point to the current one. The
//   segments fade out within a second, see render::burnmark for the texture.
// - SaberBurnMarkSparkles: a glow (particles in the effects color of the saber) at the point
//   where the blade crosses the floor (0.5 cm above it), and sparkles along the path, see
//   CutFx::update_burn.

use std::rc::Rc;

use cgmath::Vector3;
use wgpu::TextureView;

use crate::render::burnmark::{BURN_AREA_EXTENT, BURN_AREA_Z, BURN_SEG_RADIUS, BurnMarkSharedRc, BurnSeg};
use crate::render::model::{BURNMARK_MODE_AREA, BURNMARK_MODE_GLOW, BurnMarkQuad, BurnMarkQuadParam, Color, ModelRegistry};

type V3 = Vector3<f32>;

// Beat Saber: SaberBurnMarkArea.
const FADE_OUT_DURATION: f32 = 1.0; // [s]

// Beat Saber: SaberBurnMarkSparkles (plane).
const SPARKLE_Z: f32 = 0.005; // [m]

// Beat Saber: particle systems of the glows (SaberBurnMarkSparkles: SaberBurnMarkCenter,
// SaberClashEffect: SaberClashBurn, both the same).
const GLOW_RATE: f32 = 20.0; // [1/s]
const GLOW_LIFETIME: f32 = 0.4; // [s]
const GLOW_SIZE: (f32, f32) = (0.12, 0.18); // [m]
const GLOW_SIZE_START: f32 = 0.511; // Size over the lifetime: 0.511 -> 1
const GLOW_ALPHA_PEAK: f32 = 0.326; // Alpha over the lifetime: 0 -> 1 (at this time) -> 0
const GLOW_MAX: usize = 10; // Per emitter (8 at a time)

#[derive(Clone, Copy)]
struct Glow {
    age: f32,
    size: f32,
}

// Glows (soft disks, see BurnMarkQuad) emitted at a point: 20 per second, growing, fading in and
// out over 0.4 s, following the point.
pub struct GlowEmitter {
    quads: Box<[Rc<BurnMarkQuad>]>,
    glows: [Option<Glow>; GLOW_MAX],
    mode: f32, // BURNMARK_MODE_*
    emit: bool,
    acc: f32,
    pos: V3,
    random: u32,
}

impl GlowEmitter {
    pub fn new(model_reg: &mut ModelRegistry, texture: &TextureView, mode: f32, seed: u32) -> Self {
        let quads = Box::from_iter((0..GLOW_MAX).map(|_| {
            let quad = model_reg.create(BurnMarkQuadParam::new(texture));
            quad.set_visible(false);
            quad
        }));

        Self {
            quads,
            glows: [None; GLOW_MAX],
            mode,
            emit: false,
            acc: 0.0,
            pos: V3::new(0.0, 0.0, 0.0),
            random: seed,
        }
    }

    fn rand(&mut self) -> f32 {
        let mut x = self.random;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.random = x;

        (x >> 8) as f32 / (1 << 24) as f32
    }

    pub fn set_pos(&mut self, pos: &V3) {
        self.pos = *pos;
    }

    // Plane of the glows (BURNMARK_MODE_*).
    pub fn set_mode(&mut self, mode: f32) {
        self.mode = mode;
    }

    // Starts the emission (if not started yet).
    pub fn start(&mut self) {
        self.emit = true;
    }

    // Stops the emission and removes the glows.
    pub fn stop(&mut self) {
        self.emit = false;
        self.acc = 0.0;
        self.glows = [None; GLOW_MAX];

        for quad in self.quads.iter() {
            quad.set_visible(false);
        }
    }

    pub fn update(&mut self, color: &[f32; 3], dt: f32) {
        for slot in self.glows.iter_mut() {
            if let Some(glow) = slot {
                glow.age += dt;

                if glow.age >= GLOW_LIFETIME {
                    *slot = None;
                }
            }
        }

        if self.emit {
            self.acc += dt * GLOW_RATE;

            while self.acc >= 1.0 {
                self.acc -= 1.0;

                let size = GLOW_SIZE.0 + (GLOW_SIZE.1 - GLOW_SIZE.0) * self.rand();

                if let Some(slot) = self.glows.iter_mut().find(|slot| slot.is_none()) {
                    *slot = Some(Glow {
                        age: 0.0,
                        size,
                    });
                }
            }
        }

        for (slot, quad) in self.glows.iter().zip(self.quads.iter()) {
            match slot {
                Some(glow) => {
                    let t = glow.age / GLOW_LIFETIME;
                    let alpha = if t < GLOW_ALPHA_PEAK { t / GLOW_ALPHA_PEAK } else { (1.0 - t) / (1.0 - GLOW_ALPHA_PEAK) };
                    let size = glow.size * (GLOW_SIZE_START + (1.0 - GLOW_SIZE_START) * t);

                    quad.set(&self.pos, self.mode, &[size, size], &[color[0], color[1], color[2], alpha]);
                    quad.set_visible(true);
                },
                None => quad.set_visible(false),
            }
        }
    }
}

pub struct BurnFx {
    shared: BurnMarkSharedRc,
    area: Rc<BurnMarkQuad>,
    glows: [GlowEmitter; 2],
    colors: [[f32; 3]; 2], // Beat Saber: EffectsColorForSaberType
    prev_mark: [Option<[f32; 2]>; 2], // Last point on the area (coordinates of the area)
    prev_sparkle: [Option<V3>; 2], // Last point on the plane of the sparkles
}

impl BurnFx {
    pub fn new(model_reg: &mut ModelRegistry, shared: &BurnMarkSharedRc, saber_colors: [&Color; 2]) -> Self {
        // The area first, so the glows are added after it.

        let area = model_reg.create(BurnMarkQuadParam::new(shared.get_view()));
        area.set_visible(false);

        let glows = [0x6C8E_9CF5, 0x2F69_3A41].map(|seed| GlowEmitter::new(model_reg, shared.get_view(), BURNMARK_MODE_GLOW, seed));

        Self {
            shared: Rc::clone(shared),
            area,
            glows,
            colors: saber_colors.map(effects_color),
            prev_mark: [None; 2],
            prev_sparkle: [None; 2],
        }
    }

    // blades: (bottom, top) of the sabers (None: not shown). Returns the segments for the
    // sparkles (last and current point on the plane of the sparkles).
    pub fn update(&mut self, blades: &[Option<(V3, V3)>; 2], dt: f32) -> [Option<(V3, V3)>; 2] {
        self.update_marks(blades, dt);

        let mut sparkle_segs = [None; 2];

        for (saber, blade_opt) in blades.iter().enumerate() {
            let cur = blade_opt.and_then(|(bottom, top)| burn_pos(&bottom, &top, SPARKLE_Z));
            let prev = self.prev_sparkle[saber];

            // Beat Saber: the glow follows the point. Its emission starts with the contact, and
            // a frame after the contact, the glow is cleared.

            if let Some(pos) = cur {
                self.glows[saber].set_pos(&pos);
            }

            if cur.is_some() && prev.is_none() {
                self.glows[saber].start();
            } else if cur.is_none() && prev.is_none() {
                self.glows[saber].stop();
            }

            if let (Some(cur), Some(prev)) = (cur, prev) {
                sparkle_segs[saber] = Some((prev, cur));
            }

            self.prev_sparkle[saber] = cur;

            let color = self.colors[saber];
            self.glows[saber].update(&color, dt);
        }

        sparkle_segs
    }

    fn update_marks(&mut self, blades: &[Option<(V3, V3)>; 2], dt: f32) {
        let mut segs = self.shared.segs_mut();

        // Beat Saber: every frame, each channel of a texel fades out by its part of the
        // strongest channel (dt / duration), at least by 1/255.

        let step = dt / dt.max(FADE_OUT_DURATION);
        let min_step = 1.0 / 255.0;

        for seg in segs.iter_mut() {
            for i in 0..3 {
                seg.fade[i] += (seg.color[i] * step).max(min_step);
            }

            seg.fade[3] += step.max(min_step);
        }

        segs.retain(|seg| seg.fade[3] < 1.0 || (0..3).any(|i| seg.fade[i] < seg.color[i]));

        // New segments.

        for (saber, blade_opt) in blades.iter().enumerate() {
            let cur = blade_opt
                .and_then(|(bottom, top)| burn_pos(&bottom, &top, BURN_AREA_Z))
                .map(|pos| [pos.x / BURN_AREA_EXTENT.1, pos.y / BURN_AREA_EXTENT.1]);

            if let (Some(cur), Some(prev)) = (cur, self.prev_mark[saber]) {
                let c = self.colors[saber];

                segs.push(BurnSeg {
                    seg: [prev[0], prev[1], cur[0], cur[1]],
                    color: [c[0], c[1], c[2], 1.0],
                    fade: [0.0; 4],
                });
            }

            self.prev_mark[saber] = cur;
        }

        // The area is only drawn around the segments.

        if segs.is_empty() {
            self.area.set_visible(false);
            return;
        }

        let mut lo = [f32::MAX; 2];
        let mut hi = [f32::MIN; 2];

        for seg in segs.iter() {
            for i in 0..2 {
                lo[i] = lo[i].min(seg.seg[i]).min(seg.seg[i + 2]);
                hi[i] = hi[i].max(seg.seg[i]).max(seg.seg[i + 2]);
            }
        }

        let r = BURN_SEG_RADIUS * 1.55;
        let scale = BURN_AREA_EXTENT.1;
        let x0 = ((lo[0] - r) * scale).max(-BURN_AREA_EXTENT.0);
        let x1 = ((hi[0] + r) * scale).min(BURN_AREA_EXTENT.0);
        let y0 = ((lo[1] - r) * scale).max(-BURN_AREA_EXTENT.1);
        let y1 = ((hi[1] + r) * scale).min(BURN_AREA_EXTENT.1);

        self.area.set(&V3::new((x0 + x1) * 0.5, (y0 + y1) * 0.5, BURN_AREA_Z), BURNMARK_MODE_AREA, &[x1 - x0, y1 - y0], &[0.0; 4]);
        self.area.set_visible(true);
    }

    // Pause: the sabers leave the floor (the burn marks stay).
    pub fn stop(&mut self) {
        self.prev_mark = [None; 2];
        self.prev_sparkle = [None; 2];

        for glow in self.glows.iter_mut() {
            glow.stop();
        }
    }
}

// Point where the blade (from the bottom to the top) crosses the plane at the height z, within
// the area (Beat Saber: SaberBurnMarkArea.GetBurnMarkPos, Plane.Raycast).
fn burn_pos(bottom: &V3, top: &V3, z: f32) -> Option<V3> {
    let d = *top - *bottom;
    let len = (d.x * d.x + d.y * d.y + d.z * d.z).sqrt();
    if len <= 1.0e-6 {
        return None;
    }

    let dir = d / len;
    if dir.z.abs() <= 1.0e-6 {
        return None;
    }

    let enter = (z - bottom.z) / dir.z;
    if enter <= 0.0 || enter > len {
        return None;
    }

    let pos = *bottom + dir * enter;

    (pos.x > -BURN_AREA_EXTENT.0 && pos.x < BURN_AREA_EXTENT.0 && pos.y > -BURN_AREA_EXTENT.1 && pos.y < BURN_AREA_EXTENT.1).then_some(pos)
}

// Beat Saber: ColorManager.EffectsColorForSaberType, the color with the full value (HSV) of
// its sRGB values.
pub fn effects_color(color: &Color) -> [f32; 3] {
    effects_srgb(color).map(srgb_to_linear)
}

// Beat Saber: SaberClashEffect, the effects colors of both sabers mixed (sRGB values).
pub fn clash_color(color_a: &Color, color_b: &Color) -> [f32; 3] {
    let a = effects_srgb(color_a);
    let b = effects_srgb(color_b);

    [0, 1, 2].map(|i| srgb_to_linear((a[i] + b[i]) * 0.5))
}

fn effects_srgb(color: &Color) -> [f32; 3] {
    let srgb = color.0.map(linear_to_srgb);
    let max = srgb[0].max(srgb[1]).max(srgb[2]);

    if max <= 0.0 {
        return [0.0; 3];
    }

    srgb.map(|c| c / max)
}

pub fn linear_to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);

    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}
