// Materials colored by several lights (Beat Saber: MaterialLightWithIds, a RuntimeLightWithIds):
// the colors of the lights are mixed (max or add), scaled and limited, then set as a color
// property of the renderer. rsaber supports the emission color (_EmissionTexColor,
// _EmissionColor) of lit surfaces, e.g. the pumpkins and trees of Halloween2, and their second
// color (_RimLightColor, _PrivatePointLightColor, see SurfaceMat::second_color()).
//
// Beat Saber computes with the colors as set by the light manager (gamma space); the material
// gets them converted to linear. rsaber's light states are linear, so they are converted back
// for the mix.

use crate::environment::lightshow::Rgba;
use crate::render::model::{linear_to_srgb, srgb_to_linear};

pub struct LightMix {
    pub lights: Box<[(Option<usize>, f32)]>, // (slot of the light id, _intensity of the entry)
    pub intensity: f32, // _intensity
    pub max_intensity: f32, // _maxIntensity
    pub multiply_color_by_alpha: bool,
    pub add: bool, // _mixType 1 (add), else 0 (max)
    pub set_alpha_only: bool,
    pub alpha_into_color: bool,
    pub set_color_only: bool,
    pub base: [f32; 4], // Color of the material property (gamma), for set_alpha_only / set_color_only.
    pub multiplier: f32, // MixedLightsColorSetterRuntimeLightWithIds: factor of the color.
    pub multiply_with_alpha: bool, // Its MaterialPropertyBlockColorSetter: rgb * alpha.
}

impl LightMix {
    // RuntimeLightWithIds.ProcessNewColorData and MaterialLightWithIds.ColorWasSet with the light
    // colors in gamma space; the result in gamma space.
    pub fn eval_gamma(&self, colors: &[[f32; 4]]) -> [f32; 4] {
        let mut color = [0.0f32; 4];

        for (c, (_, entry_intensity)) in colors.iter().zip(self.lights.iter()) {
            // ProcessColor.
            let mut c = *c;
            c[3] *= entry_intensity;
            if !self.add {
                c[3] = c[3].sqrt();
            }
            if self.multiply_color_by_alpha {
                c[0] *= c[3];
                c[1] *= c[3];
                c[2] *= c[3];
            }

            if self.add {
                // Only rgb are added.
                color[0] += c[0];
                color[1] += c[1];
                color[2] += c[2];
            } else {
                for i in 0..4 {
                    color[i] = color[i].max(c[i]);
                }
            }
        }

        if self.multiply_color_by_alpha {
            for value in color.iter_mut() {
                *value *= self.intensity;
            }
            // Color.grayscale.
            let gray = 0.299 * color[0] + 0.587 * color[1] + 0.114 * color[2];
            if gray > self.max_intensity {
                let f = gray / self.max_intensity;
                for value in color.iter_mut() {
                    *value /= f;
                }
            }
        } else {
            color[3] = (color[3] * self.intensity).min(self.max_intensity);
        }

        // MaterialLightWithIds.ColorWasSet.
        let mut out = if self.set_alpha_only {
            [self.base[0], self.base[1], self.base[2], color[3]]
        } else if self.alpha_into_color {
            [color[3], color[3], color[3], 1.0]
        } else {
            color
        };
        if self.set_color_only {
            out[3] = self.base[3];
        }

        // MixedLightsColorSetterRuntimeLightWithIds.ColorWasSet.
        for value in out.iter_mut() {
            *value *= self.multiplier;
        }
        if self.multiply_with_alpha {
            for i in 0..3 {
                out[i] *= out[3];
            }
        }
        out
    }

    // The color for the shader (linear rgb, alpha) from the linear light states.
    pub fn eval(&self, states: &[Rgba]) -> [f32; 4] {
        let colors: Vec<[f32; 4]> = self.lights.iter().map(|(slot_opt, _)| match slot_opt {
            Some(slot) => {
                let s = states[*slot];
                [linear_to_srgb(s[0]), linear_to_srgb(s[1]), linear_to_srgb(s[2]), s[3]]
            },
            None => [0.0; 4],
        }).collect();

        let c = self.eval_gamma(&colors);
        [srgb_to_linear(c[0].max(0.0)), srgb_to_linear(c[1].max(0.0)), srgb_to_linear(c[2].max(0.0)), c[3]]
    }
}

#[cfg(test)]
mod tests {
    use super::LightMix;

    fn mix(add: bool, multiply: bool, intensity: f32, max_intensity: f32, entries: &[f32]) -> LightMix {
        LightMix {
            lights: entries.iter().map(|i| (None, *i)).collect(),
            intensity,
            max_intensity,
            multiply_color_by_alpha: multiply,
            add,
            set_alpha_only: false,
            alpha_into_color: false,
            set_color_only: false,
            base: [1.0, 1.0, 1.0, 1.0],
            multiplier: 1.0,
            multiply_with_alpha: false,
        }
    }

    fn close(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(b.iter()).all(|(x, y)| (x - y).abs() < 1e-5)
    }

    #[test]
    fn max_mix() {
        // Halloween2's pumpkins: one light, _intensity 1.2 (entry and component), max 10, mix max,
        // multiply by alpha. Alpha 0.25 * 1.2 = 0.3, sqrt = 0.5477; rgb * 0.5477, then all * 1.2.
        let m = mix(false, true, 1.2, 10.0, &[1.2]);
        let a = (0.25f32 * 1.2).sqrt();
        let out = m.eval_gamma(&[[1.0, 0.5, 0.0, 0.25]]);
        assert!(close(out, [a * 1.2, 0.5 * a * 1.2, 0.0, a * 1.2]));

        // Two lights: component-wise max.
        let m = mix(false, true, 1.0, 10.0, &[1.0, 1.0]);
        let out = m.eval_gamma(&[[1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 0.25]]);
        assert!(close(out, [1.0, 0.5, 0.0, 1.0]));
    }

    #[test]
    fn add_mix_and_grayscale_limit() {
        // Mix add: rgb added (alpha not), then * intensity, limited by the grayscale.
        let m = mix(true, true, 3.0, 1.0, &[0.5, 0.5]);
        let out = m.eval_gamma(&[[1.0, 1.0, 1.0, 1.0], [1.0, 1.0, 1.0, 1.0]]);
        // Per light rgb 0.5, sum 1.0, * 3 = 3.0, grayscale 3 > 1: divided by 3.
        assert!(close(out, [1.0, 1.0, 1.0, 0.0]));
    }

    #[test]
    fn without_multiply() {
        // Without multiplyColorByAlpha: only the alpha is scaled and limited.
        let m = mix(false, false, 2.0, 1.0, &[1.0]);
        let out = m.eval_gamma(&[[0.2, 0.4, 0.6, 0.64]]);
        // sqrt(0.64) = 0.8, * 2 = 1.6, min 1.
        assert!(close(out, [0.2, 0.4, 0.6, 1.0]));
    }
}
