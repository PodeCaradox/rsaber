// Pose of the saber relative to the controller like in Beat Saber.
//
// Beat Saber (Unity OpenXR) reads the controllers with the input actions
// "<XRController>{LeftHand}/devicePosition" and ".../deviceRotation" (BeatSaberInputActions in
// the gameinit scene), which is the OpenXR grip pose. VRController.TryGetControllerOffset moves
// the view anchor of the controller (the saber) by a default pose of the controller manufacturer
// (UnityXRHelper.TryGetPoseOffsetForNode, without "alternative handling") combined with the
// offsets of the player settings (VRController.UpdatePoseOffset, default 0). For the left hand the
// pose is mirrored (VRController.InvertControllerPose). The saber blade goes from the anchor along
// its forward axis (Saber Bottom 0 m, Top 1 m).

use cgmath::{Deg, Quaternion, Rotation, Rotation3, Vector3};

// Manufacturer of the controller (Beat Saber: VRControllerManufacturer, from InputDevice.manufacturer).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControllerKind {
    Unknown, // Beat Saber: identity pose.
    Oculus, // Oculus Touch.
    Valve, // Valve Index. The Steam Frame controllers are made by Valve too.
}

// Default pose offsets of UnityXRHelper..cctor in Unity space (x right, y up, z forward):
// position, rotation (x, y, z, w).
const OCULUS_DEFAULT: ([f32; 3], [f32; 4]) = ([0.01, -0.045, 0.1], [0.173_648_18, 0.0, 0.0, 0.984_807_73]); // kOculusOffsetDefaultPose
const VALVE_DEFAULT: ([f32; 3], [f32; 4]) = ([0.0, 0.0, 0.12], [-0.001_237_133_8, 0.0, 0.0, 0.999_999_2]); // kValveIndexOffsetDefaultPose

// The saber model of rsaber points along its +z axis (SABER_DIR), the forward axis of the grip
// pose is +y in rsaber space (x right, y forward, z up).
fn saber_model_rot() -> Quaternion<f32> {
    Quaternion::from_angle_x(Deg(-90.0))
}

// Unity space (left-handed, y up, z forward) to rsaber space (right-handed, y forward, z up).
fn unity_pos(p: [f32; 3]) -> Vector3<f32> {
    Vector3::new(p[0], p[2], p[1])
}

// Rotation in Unity space to rsaber space: Unity -> OpenXR (-x, -y, z, w), OpenXR -> rsaber
// (x, -z, y) of the vector part.
fn unity_rot(q: [f32; 4]) -> Quaternion<f32> {
    Quaternion::new(q[3], -q[0], -q[2], -q[1])
}

// Unity Quaternion.Euler(x, y, z) [deg] (rotation z, then x, then y) as (x, y, z, w).
fn unity_euler(e: [f32; 3]) -> [f32; 4] {
    let axis = |axis: usize, deg: f32| {
        let half = deg.to_radians() * 0.5;
        let mut q = [0.0, 0.0, 0.0, half.cos()];
        q[axis] = half.sin();
        q
    };

    unity_mul(unity_mul(axis(1, e[1]), axis(0, e[0])), axis(2, e[2]))
}

// Quaternion product a * b, (x, y, z, w).
fn unity_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

// q * v * q^-1.
fn unity_rotate(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let p = unity_mul(unity_mul(q, [v[0], v[1], v[2], 0.0]), [-q[0], -q[1], -q[2], q[3]]);
    [p[0], p[1], p[2]]
}

// Offset of the saber relative to the grip pose (in the space of the grip pose, rsaber axes):
// position and rotation. The rotation includes the mapping of the saber model axes.
pub fn saber_offset(kind: ControllerKind, left: bool) -> (Vector3<f32>, Quaternion<f32>) {
    saber_offset_with_user(kind, left, [0.0; 3], [0.0; 3])
}

// With the offsets of the controller settings (Beat Saber "Controller": position [m] and rotation
// [deg] in Unity space, ControllerSettings / VRControllersValueSettingsOffsets):
// VRController.UpdatePoseOffset applies them in the space of the manufacturer pose
// (AdjustPose: Pose(position, Euler(rotation)).GetTransformedBy(pose)), then the left hand is
// mirrored (InvertControllerPose).
pub fn saber_offset_with_user(kind: ControllerKind, left: bool, user_pos: [f32; 3], user_rot: [f32; 3]) -> (Vector3<f32>, Quaternion<f32>) {
    let (pos, rot) = match kind {
        ControllerKind::Unknown => ([0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]),
        ControllerKind::Oculus => OCULUS_DEFAULT,
        ControllerKind::Valve => VALVE_DEFAULT,
    };

    let moved = unity_rotate(rot, user_pos);
    let pos = [pos[0] + moved[0], pos[1] + moved[1], pos[2] + moved[2]];
    let rot = unity_mul(rot, unity_euler(user_rot));

    // VRController.InvertControllerPose: position mirrored on the YZ plane, rotation (x, -y, -z, w).
    let (pos, rot) = if left {
        ([-pos[0], pos[1], pos[2]], [rot[0], -rot[1], -rot[2], rot[3]])
    } else {
        (pos, rot)
    };

    (unity_pos(pos), unity_rot(rot) * saber_model_rot())
}

// Saber pose (rsaber space) from the grip pose (rsaber space), with the controller settings.
pub fn saber_pose(grip_pos: Vector3<f32>, grip_rot: Quaternion<f32>, kind: ControllerKind, left: bool) -> (Vector3<f32>, Quaternion<f32>) {
    let (user_pos, user_rot) = crate::settings::Settings::get_controller_offset();
    let (offset_pos, offset_rot) = saber_offset_with_user(kind, left, user_pos, user_rot);
    (grip_pos + grip_rot.rotate_vector(offset_pos), grip_rot * offset_rot)
}

#[cfg(test)]
mod tests {
    use cgmath::{InnerSpace, Rotation};

    use super::*;

    fn close(a: Vector3<f32>, b: Vector3<f32>) -> bool {
        (a - b).magnitude() < 1.0e-4
    }

    #[test]
    fn valve_blade_along_grip_forward() {
        // Identity grip: forward is +y. The blade starts 0.12 m in front of the grip.
        let (pos, rot) = saber_pose(Vector3::new(0.0, 0.0, 0.0), Quaternion::new(1.0, 0.0, 0.0, 0.0), ControllerKind::Valve, false);
        assert!(close(pos, Vector3::new(0.0, 0.12, 0.0)));

        let dir = rot.rotate_vector(Vector3::new(0.0, 0.0, 1.0));
        assert!((dir.y - 1.0).abs() < 1.0e-4);
        assert!(dir.z.abs() < 0.003); // -0.14 deg pitch of kValveIndexOffsetDefaultPose.
    }

    #[test]
    fn oculus_pitch_and_mirror() {
        // Unity Quaternion.Euler(20, 0, 0) turns forward down (left-handed): the blade points
        // 20 degrees below the grip forward axis, the left hand mirrored in x.
        let (pos_r, rot_r) = saber_offset(ControllerKind::Oculus, false);
        let (pos_l, rot_l) = saber_offset(ControllerKind::Oculus, true);

        let dir_r = rot_r.rotate_vector(Vector3::new(0.0, 0.0, 1.0));
        let dir_l = rot_l.rotate_vector(Vector3::new(0.0, 0.0, 1.0));
        assert!(close(dir_r, Vector3::new(0.0, 20.0_f32.to_radians().cos(), -20.0_f32.to_radians().sin())));
        assert!(close(dir_l, dir_r));

        assert!(close(pos_r, Vector3::new(0.01, 0.1, -0.045)));
        assert!(close(pos_l, Vector3::new(-0.01, 0.1, -0.045)));
    }

    #[test]
    fn user_offset_in_manufacturer_space_and_mirrored() {
        // Unknown manufacturer: identity pose, the user offset moves the saber 5 cm right and
        // 10 cm forward; the left hand mirrored.
        let (pos_r, _) = saber_offset_with_user(ControllerKind::Unknown, false, [0.05, 0.0, 0.1], [0.0; 3]);
        let (pos_l, _) = saber_offset_with_user(ControllerKind::Unknown, true, [0.05, 0.0, 0.1], [0.0; 3]);
        assert!(close(pos_r, Vector3::new(0.05, 0.1, 0.0)));
        assert!(close(pos_l, Vector3::new(-0.05, 0.1, 0.0)));

        // A user pitch of 20 degrees equals the Oculus default rotation.
        let (_, rot_user) = saber_offset_with_user(ControllerKind::Unknown, false, [0.0; 3], [20.0, 0.0, 0.0]);
        let (_, rot_oculus) = saber_offset(ControllerKind::Oculus, false);
        let blade = Vector3::new(0.0, 0.0, 1.0);
        assert!(close(rot_user.rotate_vector(blade), rot_oculus.rotate_vector(blade)));

        // The user offset rotates with the Oculus pose: 0.1 m forward in its pitched space.
        let (pos, _) = saber_offset_with_user(ControllerKind::Oculus, false, [0.0, 0.0, 0.1], [0.0; 3]);
        let a = 20.0_f32.to_radians();
        assert!(close(pos, Vector3::new(0.01, 0.1 + 0.1 * a.cos(), -0.045 - 0.1 * a.sin())));
    }

    #[test]
    fn saber_up_is_grip_up() {
        // Unity up of the saber model (rsaber model: -y, see the importer) is the grip up (+z).
        let (_, rot) = saber_offset(ControllerKind::Unknown, false);
        assert!(close(rot.rotate_vector(Vector3::new(0.0, -1.0, 0.0)), Vector3::new(0.0, 0.0, 1.0)));
        assert!(close(rot.rotate_vector(Vector3::new(1.0, 0.0, 0.0)), Vector3::new(1.0, 0.0, 0.0)));
    }
}
