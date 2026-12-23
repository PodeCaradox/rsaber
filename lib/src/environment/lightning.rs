// Lightnings with a moving end (Beat Saber: Custom/SimpleLightning with ENABLE_TARGET_POINT, the
// target is set every frame by MaterialPropertyBlockPositionUpdater): the values of an instance
// for pn_lightning.wgsl.

use cgmath::{ElementWise, InnerSpace, Quaternion, Rotation, Vector3};

pub struct Noise {
    pub scale: f32,
    pub speed: f32,
    pub strength: f32,
}

pub struct Lightning {
    pub extrude: f32,
    pub small: Noise,
    pub big: Noise,
    pub x_strength: f32,
    pub edge_fade: f32,
    pub color_boost: f32,
    pub white_boost: f32,
    // ENABLE_TIME_OFFSET: only _TimeOffset moves the noise (material value, or set by float FX
    // events), without it the time.
    pub time_offset_opt: Option<f32>,
}

pub struct Transform {
    pub scale: Vector3<f32>,
    pub rot: Quaternion<f32>,
    pub pos: Vector3<f32>,
}

impl Lightning {
    // Time of the noises: each lightning has its own by its position (Unity's x + z).
    fn get_time(&self, pos: &Vector3<f32>, time_offset_opt: Option<f32>, ts: f32) -> f32 {
        pos.x + pos.y + match self.time_offset_opt {
            Some(time_offset) => time_offset_opt.unwrap_or(time_offset),
            None => ts / 20.0, // Unity's _Time.x
        }
    }

    // time_offset_opt: _TimeOffset of a float FX event. timing: _TimingTex (one row, repeated,
    // point sampling), a jump of the noises. color: linear, alpha.
    pub fn get_look(&self, xf: &Transform, target: &Vector3<f32>, time_offset_opt: Option<f32>, ts: f32, timing: &[f32], color: [f32; 4]) -> [[f32; 4]; 5] {
        let local = (xf.rot.invert() * (*target - xf.pos)).div_element_wise(xf.scale);
        let time = self.get_time(&xf.pos, time_offset_opt, ts);
        let jump = if timing.is_empty() { 0.0 } else { timing[((time.rem_euclid(1.0) * timing.len() as f32) as usize).min(timing.len() - 1)] };
        let scroll = |noise: &Noise| (time * noise.speed + jump).rem_euclid(1.0);

        [
            [local.x, local.y, local.z, self.extrude],
            [self.small.scale, scroll(&self.small), self.small.strength, self.x_strength],
            [self.big.scale, scroll(&self.big), self.big.strength, self.edge_fade],
            color,
            [self.color_boost, self.white_boost, 0.0, 0.0],
        ]
    }

    // Bounding sphere (world).
    pub fn get_bounds(&self, xf: &Transform, target: &Vector3<f32>) -> (Vector3<f32>, f32) {
        let noise = 0.5 * (self.small.strength.abs() + self.big.strength.abs());
        let width = (noise * self.x_strength).hypot(noise + self.extrude.abs());
        let max_scale = xf.scale.x.abs().max(xf.scale.y.abs()).max(xf.scale.z.abs());
        ((xf.pos + *target) * 0.5, (*target - xf.pos).magnitude() * 0.5 + width * max_scale)
    }
}

#[cfg(test)]
mod tests {
    use cgmath::{One, Rad, Rotation3};

    use super::*;

    fn lightning(time_offset_opt: Option<f32>) -> Lightning {
        // Material SimpleLightning
        Lightning {
            extrude: 2.0,
            small: Noise { scale: 10.0, speed: 25.0, strength: 2.0 },
            big: Noise { scale: 0.2, speed: 5.0, strength: 20.0 },
            x_strength: 0.5,
            edge_fade: 5.0,
            color_boost: 1.0,
            white_boost: 1.0,
            time_offset_opt,
        }
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1.0e-3
    }

    #[test]
    fn target_in_the_space_of_the_object() {
        let xf = Transform { scale: Vector3::new(2.0, 1.0, 1.0), rot: Quaternion::from_angle_z(Rad(std::f32::consts::FRAC_PI_2)), pos: Vector3::new(1.0, 2.0, 3.0) };
        let target = Vector3::new(1.0, 12.0, -1.0);
        let look = lightning(None).get_look(&xf, &target, None, 0.0, &[], [1.0; 4]);
        // The strip ends at the target.
        let end = xf.pos + xf.rot * Vector3::new(look[0][0], look[0][1], look[0][2]).mul_element_wise(xf.scale);
        assert!((end - target).magnitude() < 1.0e-4);
        assert!(near(look[0][0], 5.0) && near(look[0][3], 2.0));
    }

    #[test]
    fn noise_moves_with_time_or_offset() {
        let xf = Transform { scale: Vector3::new(1.0, 1.0, 1.0), rot: Quaternion::one(), pos: Vector3::new(1.0, 2.0, 50.0) };
        let target = Vector3::new(0.0, 0.0, 0.0);
        let timing = [0.0, 0.5, 0.0, 0.0];

        // Time 3 + 0.2 / 20: the first texel of the timing.
        let look = lightning(None).get_look(&xf, &target, None, 0.2, &timing, [1.0; 4]);
        assert!(near(look[1][1], 0.25) && near(look[2][1], 0.05));

        // With the keyword the time doesn't matter; time 3.3: the second texel (0.5).
        let lightning = lightning(Some(0.3));
        for ts in [0.0, 7.0] {
            let look = lightning.get_look(&xf, &target, None, ts, &timing, [1.0; 4]);
            assert!(near(look[1][1], 0.0) || near(look[1][1], 1.0)); // 82.5 + 0.5
            assert!(near(look[2][1], 0.0) || near(look[2][1], 1.0)); // 16.5 + 0.5
        }

        // Set by a float FX event, also negative.
        let look = lightning.get_look(&xf, &target, Some(-3.02), 0.0, &timing, [1.0; 4]);
        assert!(near(look[1][1], 0.5) && near(look[2][1], 0.9));
    }

    #[test]
    fn bounds_contain_the_strip() {
        let xf = Transform { scale: Vector3::new(1.0, 1.0, 1.0), rot: Quaternion::one(), pos: Vector3::new(0.0, 0.0, 0.0) };
        let (center, radius) = lightning(None).get_bounds(&xf, &Vector3::new(0.0, 100.0, 0.0));
        assert_eq!(center, Vector3::new(0.0, 50.0, 0.0));
        // The largest offset of the noises (0.5) at any point of the strip.
        for along in [0.0, 0.5, 1.0] {
            let point = Vector3::new(11.0 * 0.5, 100.0 * along, 11.0 + 2.0);
            assert!((point - center).magnitude() <= radius);
        }
    }
}
