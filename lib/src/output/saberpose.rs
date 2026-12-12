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

// Offset of the saber relative to the grip pose (in the space of the grip pose, rsaber axes):
// position and rotation. The rotation includes the mapping of the saber model axes.
pub fn saber_offset(kind: ControllerKind, left: bool) -> (Vector3<f32>, Quaternion<f32>) {
    let (pos, rot) = match kind {
        ControllerKind::Unknown => ([0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]),
        ControllerKind::Oculus => OCULUS_DEFAULT,
        ControllerKind::Valve => VALVE_DEFAULT,
    };

    // VRController.InvertControllerPose: position mirrored on the YZ plane, rotation (x, -y, -z, w).
    let (pos, rot) = if left {
        ([-pos[0], pos[1], pos[2]], [rot[0], -rot[1], -rot[2], rot[3]])
    } else {
        (pos, rot)
    };

    (unity_pos(pos), unity_rot(rot) * saber_model_rot())
}

// Saber pose (rsaber space) from the grip pose (rsaber space).
pub fn saber_pose(grip_pos: Vector3<f32>, grip_rot: Quaternion<f32>, kind: ControllerKind, left: bool) -> (Vector3<f32>, Quaternion<f32>) {
    let (offset_pos, offset_rot) = saber_offset(kind, left);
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
    fn saber_up_is_grip_up() {
        // Unity up of the saber model (rsaber model: -y, see the importer) is the grip up (+z).
        let (_, rot) = saber_offset(ControllerKind::Unknown, false);
        assert!(close(rot.rotate_vector(Vector3::new(0.0, -1.0, 0.0)), Vector3::new(0.0, 0.0, 1.0)));
        assert!(close(rot.rotate_vector(Vector3::new(1.0, 0.0, 0.0)), Vector3::new(1.0, 0.0, 0.0)));
    }
}
