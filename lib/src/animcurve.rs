// Unity's AnimationCurve (keyframes with tangents, not weighted): cubic Hermite between the
// keys, clamped outside of them (m_PreInfinity/m_PostInfinity 2, the default). Used for curves
// read from Beat Saber's prefabs and animation clips.

#[derive(Clone, Copy, Debug)]
pub struct Key {
    pub time: f32,
    pub value: f32,
    pub in_slope: f32,
    pub out_slope: f32,
}

impl Key {
    pub const fn new(time: f32, value: f32, in_slope: f32, out_slope: f32) -> Self {
        Self {
            time,
            value,
            in_slope,
            out_slope,
        }
    }
}

// AnimationCurve.Evaluate
pub fn eval(keys: &[Key], t: f32) -> f32 {
    let (Some(first), Some(last)) = (keys.first(), keys.last()) else {
        return 0.0;
    };

    if t <= first.time {
        return first.value;
    }

    if t >= last.time {
        return last.value;
    }

    let i = keys.windows(2).position(|pair| t < pair[1].time).unwrap_or(keys.len() - 2);
    let (k0, k1) = (&keys[i], &keys[i + 1]);
    let dt = k1.time - k0.time;

    if dt <= 0.0 {
        return k1.value;
    }

    let s = (t - k0.time) / dt;
    let s2 = s * s;
    let s3 = s2 * s;

    let h00 = 2.0 * s3 - 3.0 * s2 + 1.0;
    let h10 = s3 - 2.0 * s2 + s;
    let h01 = -2.0 * s3 + 3.0 * s2;
    let h11 = s3 - s2;

    h00 * k0.value + h10 * dt * k0.out_slope + h01 * k1.value + h11 * dt * k1.in_slope
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_and_interpolates() {
        let keys = [Key::new(0.0, 1.0, 0.0, 0.0), Key::new(1.0, 0.0, -1.0, -1.0)];

        assert_eq!(eval(&keys, -1.0), 1.0);
        assert_eq!(eval(&keys, 2.0), 0.0);

        // s = 0.5: h00 = 0.5, h10 = 0.125, h01 = 0.5, h11 = -0.125.
        assert!((eval(&keys, 0.5) - (0.5 + 0.125)).abs() < 1.0e-6);
    }

    #[test]
    fn matches_unity_polynomial_segment() {
        // Beat Saber's ResumeFromPause clip (streamed): the FGCircle alpha between 1/12 s and
        // 0.25 s is -432 t³ + 108 t² (t from the segment start), from 0 to 1 with flat tangents.
        let keys = [Key::new(1.0 / 12.0, 0.0, 0.0, 0.0), Key::new(0.25, 1.0, 0.0, 0.0)];

        for i in 0..=10 {
            let t = i as f32 / 10.0 / 6.0;
            let expected = -432.0 * t * t * t + 108.0 * t * t;
            assert!((eval(&keys, 1.0 / 12.0 + t) - expected).abs() < 1.0e-3);
        }
    }
}
