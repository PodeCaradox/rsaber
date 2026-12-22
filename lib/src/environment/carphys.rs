// Moving effects of single environments, simulated like Beat Saber:
//
// - CarSim: the hydraulic cars of Interscope (HydraulicCarJumpEffect, HydraulicCarSuspensionEffect).
//   Beat Saber moves rigid bodies with spring joints (PhysX): the body may move up and pitch
//   (constraints 106: position x/z and rotation y/z frozen), the wheels may only move up
//   (constraints 122) and lie on the floor collider of the car. A jump adds a force (applied in
//   one physics step) at a point of the car, the suspension events set the distance of the front
//   spring joint (min = max distance).
// - MovementSim: MovementBeatmapEventEffect (offsets approached per physics step).
// - floating_offset(): FloatingTransformEffect.
//
// All positions of the cars are in the space of the car with Unity axes (y up, z forward).

use crate::environment::pack::{PackCar, PackCarJoint};

pub const FIXED_DT: f32 = 1.0 / 30.0; // [s] Beat Saber: fixed timestep (TimeManager, 4703999 / 141120000 s)
const GRAVITY: f32 = 9.81; // [m/s2] Beat Saber: PhysicsManager gravity (0, -9.81, 0)
const SUBSTEPS: u32 = 8; // The springs of the light wheels are stiff, PhysX solves them implicitly.
const SETTLE_TIME: f32 = 20.0; // [s] Settles the cars before the song (the scene starts with compressed springs, the springs are hardly damped).

#[derive(Clone, Copy, Debug, PartialEq)]
struct BodyState {
    y: f32,
    v: f32,
    angle: f32, // Pitch [rad], > 0: the front (+z) goes up.
    w: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct WheelState {
    y: f32,
    v: f32,
}

#[derive(Clone, Debug, PartialEq)]
struct CarState {
    body: BodyState,
    wheels: Vec<WheelState>,
    distances: Vec<f32>, // Current min = max distance of the joints (suspension), else the pack values.
}

#[derive(Clone, Copy, Debug)]
enum CarEvent {
    Jump(f32), // Force
    Distance(f32),
}

pub struct CarSim {
    car: PackCar,
    events: Box<[(f32, CarEvent)]>, // Sorted by ts.
    settled: CarState,
    state: CarState,
    prev: CarState,
    time: f32, // Time of the state.
    event_index: usize,
    pending_force: f32,
}

// Car pose relative to the scene: body offset up, body pitch, offset of the front wheels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CarPose {
    pub body_dy: f32,
    pub body_angle: f32,
    pub wheel_dy: f32,
}

impl CarSim {
    // events: (ts, event type, value) of the map, sorted by ts. random: [0, 1) per jump.
    pub fn new(car: &PackCar, events: &[(f32, i32, i32)], random: &mut dyn FnMut() -> f32) -> Self {
        let mut list = Vec::new();
        let mut last_jump = f32::NEG_INFINITY;

        for (ts, event_type, value) in events.iter().copied() {
            // HydraulicCarJumpEffect: no jump within the minimum delay after the last one.
            if event_type == car.jump_event && car.jump_values.contains(&value) && ts - last_jump >= car.min_delay {
                last_jump = ts;
                let r = car.randomness * 0.5;
                let factor = 1.0 + (-r + 2.0 * r * random());
                list.push((ts, CarEvent::Jump(car.impulse * factor)));
            }

            // HydraulicCarSuspensionEffect: min = max distance of the joint.
            if event_type == car.contract_event && car.contract_values.contains(&value) {
                list.push((ts, CarEvent::Distance(car.contract)));
            }
            if event_type == car.expand_event && car.expand_values.contains(&value) {
                list.push((ts, CarEvent::Distance(car.expand)));
            }
        }

        let initial = CarState {
            body: BodyState {
                y: car.body_y,
                v: 0.0,
                angle: 0.0,
                w: 0.0,
            },
            wheels: car.joints.iter().map(|joint| WheelState {
                y: joint.wheel_pos[1].max(car.floor_y + joint.wheel_radius),
                v: 0.0,
            }).collect(),
            distances: car.joints.iter().map(|joint| joint.max).collect(),
        };

        let mut settled = initial;
        for _ in 0..(SETTLE_TIME / FIXED_DT) as u32 {
            step(car, &mut settled, 0.0);
        }

        Self {
            car: car.clone(),
            events: list.into_boxed_slice(),
            prev: settled.clone(),
            state: settled.clone(),
            settled,
            time: f32::NEG_INFINITY,
            event_index: 0,
            pending_force: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.state = self.settled.clone();
        self.prev = self.settled.clone();
        self.time = f32::NEG_INFINITY;
        self.event_index = 0;
        self.pending_force = 0.0;
    }

    // Simulates up to ts (fixed steps, the pose interpolates between the last two, like the
    // rigid bodies with interpolation).
    pub fn update(&mut self, ts: f32) -> CarPose {
        if self.time == f32::NEG_INFINITY {
            self.time = ts;
        } else if ts < self.time - 0.1 {
            self.reset();
            self.time = ts;
        }

        while self.time + FIXED_DT <= ts {
            self.time += FIXED_DT;

            while let Some((event_ts, event)) = self.events.get(self.event_index).copied() {
                if event_ts > self.time {
                    break;
                }
                self.event_index += 1;

                match event {
                    CarEvent::Jump(force) => self.pending_force += force,
                    CarEvent::Distance(distance) => {
                        for (joint, current) in self.car.joints.iter().zip(self.state.distances.iter_mut()) {
                            if joint.suspension {
                                *current = distance;
                            }
                        }
                    },
                }
            }

            self.prev = self.state.clone();
            let force = std::mem::take(&mut self.pending_force);
            step(&self.car, &mut self.state, force);
        }

        let f = ((ts - self.time) / FIXED_DT).clamp(0.0, 1.0);
        let lerp = |a: f32, b: f32| a + (b - a) * f;

        let front = usize::try_from(self.car.front).ok().filter(|front| *front < self.state.wheels.len());
        let wheel_dy = front.map_or(0.0, |front| {
            lerp(self.prev.wheels[front].y, self.state.wheels[front].y) - self.car.joints[front].wheel_pos[1]
        });

        CarPose {
            body_dy: lerp(self.prev.body.y, self.state.body.y) - self.car.body_y,
            body_angle: lerp(self.prev.body.angle, self.state.body.angle),
            wheel_dy,
        }
    }
}

// Point (y, z) of the body (relative to its center) rotated by the pitch.
fn rotate(angle: f32, y: f32, z: f32) -> (f32, f32) {
    let (s, c) = angle.sin_cos();
    (y * c + z * s, -y * s + z * c)
}

// One physics step. force: jump force (up) of this step, applied at force_z of the body.
fn step(car: &PackCar, state: &mut CarState, force: f32) {
    // AddForceAtPosition (ForceMode.Force) acts during one step.
    if force != 0.0 {
        state.body.v += force / car.mass.max(1e-3) * FIXED_DT;
        state.body.w += force * car.force_z * FIXED_DT; // Inertia 1 (rigid body without colliders).
    }

    let dt = FIXED_DT / SUBSTEPS as f32;
    for _ in 0..SUBSTEPS {
        substep(car, state, dt);
    }
}

fn substep(car: &PackCar, state: &mut CarState, dt: f32) {
    let body_mass = car.mass.max(1e-3);
    let mut body_force = -GRAVITY * body_mass;
    let mut torque = 0.0;
    let mut wheel_forces: Vec<f32> = car.joints.iter().map(|joint| -GRAVITY * joint.wheel_mass.max(1e-3)).collect();

    for (index, joint) in car.joints.iter().enumerate() {
        let distance = state.distances[index];
        if let Some((f_y, t)) = joint_force(joint, &state.body, car.body_z, &state.wheels[index], distance, distance) {
            body_force += f_y;
            torque += t;
            wheel_forces[index] -= f_y;
        }
    }

    let body = &mut state.body;
    body.v += body_force / body_mass * dt;
    body.y += body.v * dt;
    body.w += torque * dt;
    body.w *= (1.0 - dt * car.angular_drag).max(0.0);
    body.angle += body.w * dt;

    for ((wheel, joint), f) in state.wheels.iter_mut().zip(car.joints.iter()).zip(wheel_forces.iter()) {
        wheel.v += f / joint.wheel_mass.max(1e-3) * dt;
        wheel.v *= (1.0 - dt * joint.wheel_drag).max(0.0);
        wheel.y += wheel.v * dt;

        // The sphere collider of the wheels lies on the floor collider (no bounce).
        let min_y = car.floor_y + joint.wheel_radius;
        if wheel.y < min_y {
            wheel.y = min_y;
            wheel.v = wheel.v.max(0.0);
        }
    }
}

// Force of a spring joint (Unity SpringJoint): inactive while the distance is within
// [min - tolerance, max + tolerance], else spring * (distance - limit) plus damper * relative
// velocity along the joint. Returns the force up on the body and its torque (pitch).
fn joint_force(joint: &PackCarJoint, body: &BodyState, body_z: f32, wheel: &WheelState, min: f32, max: f32) -> Option<(f32, f32)> {
    let (ay, az) = rotate(body.angle, joint.anchor[1], joint.anchor[2]);
    let a = (body.y + ay, body_z + az);
    let b = (wheel.y + joint.connected_anchor[1], joint.wheel_pos[2] + joint.connected_anchor[2]);

    let d = (a.0 - b.0, a.1 - b.1);
    let length = (d.0 * d.0 + d.1 * d.1).sqrt();
    if length < 1e-6 {
        return None;
    }

    let stretch = if length > max + joint.tolerance {
        length - max
    } else if length < min - joint.tolerance {
        length - min
    } else {
        return None;
    };

    let n = (d.0 / length, d.1 / length);
    // Velocity of the anchor on the body: dA/dangle = (az, -ay).
    let v_a = (body.v + body.w * az, -body.w * ay);
    let v_rel = (v_a.0 - wheel.v, v_a.1);
    let v_n = v_rel.0 * n.0 + v_rel.1 * n.1;

    let f = -(joint.spring * stretch + joint.damper * v_n);
    let force = (f * n.0, f * n.1);

    // Generalized force of the pitch: F . dA/dangle.
    Some((force.0, force.0 * az - force.1 * ay))
}

// MovementBeatmapEventEffect: the offset moves to the offset of the movement data selected by
// the same type index of the event (modulo the count), LerpUnclamped(current, target, fixed dt
// * speed) per physics step, and stops once it is within 0.1 m.
pub struct MovementSim {
    speed: f32,
    offsets: Box<[[f32; 3]]>,
    events: Box<[(f32, usize)]>, // (ts, index of the movement data)
    current: [f32; 3],
    prev: [f32; 3],
    target: usize,
    enabled: bool,
    time: f32,
    event_index: usize,
}

impl MovementSim {
    // events: times of the events of the type, sorted.
    pub fn new(speed: f32, offsets: &[[f32; 3]], events: &[f32]) -> Self {
        let count = offsets.len().max(1);
        let first = offsets.first().copied().unwrap_or([0.0; 3]);
        Self {
            speed,
            offsets: Box::from(offsets),
            events: Box::from_iter(events.iter().enumerate().map(|(index, ts)| (*ts, index % count))),
            current: first,
            prev: first,
            target: 0,
            enabled: false,
            time: f32::NEG_INFINITY,
            event_index: 0,
        }
    }

    pub fn reset(&mut self) {
        let first = self.offsets.first().copied().unwrap_or([0.0; 3]);
        self.current = first;
        self.prev = first;
        self.target = 0;
        self.enabled = false;
        self.time = f32::NEG_INFINITY;
        self.event_index = 0;
    }

    pub fn update(&mut self, ts: f32) -> [f32; 3] {
        if self.offsets.is_empty() {
            return [0.0; 3];
        }

        if self.time == f32::NEG_INFINITY {
            self.time = ts;
        } else if ts < self.time - 0.1 {
            self.reset();
            self.time = ts;
        }

        while self.time + FIXED_DT <= ts {
            self.time += FIXED_DT;

            while let Some((event_ts, target)) = self.events.get(self.event_index).copied() {
                if event_ts > self.time {
                    break;
                }
                self.event_index += 1;
                self.target = target;
                self.enabled = true;
            }

            if self.enabled {
                self.prev = self.current;
                let target = self.offsets[self.target];
                let t = FIXED_DT * self.speed;
                for (c, goal) in self.current.iter_mut().zip(target.iter()) {
                    *c += (goal - *c) * t;
                }

                let d2: f32 = self.current.iter().zip(target.iter()).map(|(c, goal)| (c - goal) * (c - goal)).sum();
                if d2 < 0.01 {
                    self.enabled = false;
                    self.prev = self.current;
                }
            }
        }

        // LateUpdate: interpolation between the last two physics steps.
        let f = ((ts - self.time) / FIXED_DT).clamp(0.0, 1.0);
        let mut out = [0.0; 3];
        for i in 0..3 {
            out[i] = self.prev[i] + (self.current[i] - self.prev[i]) * f;
        }
        out
    }
}

// FloatingTransformEffect.GetPoint: sin((offset + t) * frequency) * amplitude per axis.
// param: (offset, frequency, amplitude) per axis.
pub fn floating_point(param: &[(f32, f32, f32); 3], t: f32) -> [f32; 3] {
    let mut out = [0.0; 3];
    for (o, (offset, frequency, amplitude)) in out.iter_mut().zip(param.iter()) {
        *o = ((offset + t) * frequency).sin() * amplitude;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn joint(z: f32, suspension: bool) -> PackCarJoint {
        PackCarJoint {
            anchor: [0.0, 0.0, z],
            connected_anchor: [0.0; 3],
            spring: 100.0,
            damper: 0.5,
            min: 0.35,
            max: 0.35,
            tolerance: 0.025,
            suspension,
            wheel_pos: [0.0, 0.33, z],
            wheel_mass: 0.05,
            wheel_radius: 0.35,
            wheel_drag: 0.0,
        }
    }

    // Interscope Car1-like values.
    fn car() -> PackCar {
        PackCar {
            jump_event: 8,
            jump_values: vec![0, 1],
            impulse: 70.0,
            randomness: 0.0,
            min_delay: 0.6,
            force_z: 0.2,
            contract_event: 16,
            contract_values: vec![1],
            contract: 0.35,
            expand_event: 17,
            expand_values: vec![1],
            expand: 0.46,
            mass: 1.2,
            angular_drag: 0.05,
            body_y: 0.65,
            body_z: 0.0,
            floor_y: 0.0,
            joints: vec![joint(1.5, true), joint(-1.25, false)],
            front: 0,
            pivot: [0.0; 3],
            axis: [1.0, 0.0, 0.0],
        }
    }

    #[test]
    fn car_settles_on_the_springs() {
        let car = car();
        let mut random = || 0.5;
        let mut sim = CarSim::new(&car, &[], &mut random);
        let pose = sim.update(0.0);
        let pose2 = sim.update(5.0);
        // At rest: the springs carry the body a bit below the scene position, the wheels lie on the floor.
        assert!(pose.body_dy.abs() < 0.1, "{pose:?}");
        assert!((pose2.body_dy - pose.body_dy).abs() < 1e-3, "{pose:?} {pose2:?}");
        assert!((pose2.wheel_dy - 0.02).abs() < 1e-3, "wheel on the floor: {pose2:?}"); // 0.33 -> 0.35
    }

    #[test]
    fn car_jumps_and_lands() {
        let car = car();
        let mut random = || 0.5;
        let mut sim = CarSim::new(&car, &[(1.0, 8, 1), (1.2, 8, 1)], &mut random);
        let rest = sim.update(0.9);
        let mut max_dy: f32 = 0.0;
        let mut ts = 0.9;
        while ts < 1.8 {
            ts += 1.0 / 90.0;
            max_dy = max_dy.max(sim.update(ts).body_dy - rest.body_dy);
        }
        // Force 70 N for 1/30 s on 1.2 kg: about 1.9 m/s up, a jump of some 10 cm.
        assert!(max_dy > 0.05 && max_dy < 0.5, "max {max_dy}");
        let end = sim.update(20.0);
        assert!((end.body_dy - rest.body_dy).abs() < 0.01, "{end:?} {rest:?}");
        // The force is in front of the center: the front goes up.
        assert_eq!(sim.events.len(), 1, "second jump within the minimum delay");
    }

    #[test]
    fn car_suspension_expands_the_front() {
        let car = car();
        let mut random = || 0.5;
        let mut sim = CarSim::new(&car, &[(1.0, 17, 1)], &mut random);
        let rest = sim.update(0.9);
        let expanded = sim.update(8.0);
        // Longer front spring: the body rises and pitches up at the front.
        assert!(expanded.body_dy > rest.body_dy + 0.02, "{expanded:?} {rest:?}");
        assert!(expanded.body_angle > rest.body_angle + 0.01, "{expanded:?} {rest:?}");
    }

    #[test]
    fn movement_approaches_the_offsets() {
        // Same type index 0 -> offset 0, 1 -> offset 1, 2 -> offset 0 (modulo the count).
        let mut sim = MovementSim::new(4.0, &[[0.0, 0.0, 0.0], [0.0, 0.0, 6.0]], &[0.5, 1.0, 5.0]);
        assert_eq!(sim.update(0.0), [0.0; 3]);
        assert_eq!(sim.update(0.9), [0.0; 3]);
        let t1 = sim.update(1.0);
        // One physics step after the event: 6 * (4 / 30) (the step at or after 1.0 s).
        let one = sim.update(1.0 + 2.0 * FIXED_DT);
        assert!(one[2] > t1[2] && one[2] <= 0.8 + 1e-4 + t1[2] + 0.8, "{t1:?} {one:?}");
        let near = sim.update(4.9)[2];
        assert!(near > 5.9 && near <= 6.0, "stops within 0.1 m: {near}");
        let back = sim.update(9.0)[2];
        assert!(back < 0.1, "{back}");
    }

    #[test]
    fn floating_point_axes() {
        let p = floating_point(&[(0.0, 1.0, 2.0), (1.0, 0.5, 1.0), (0.0, 0.0, 3.0)], 1.0);
        assert!((p[0] - 2.0 * 1.0f32.sin()).abs() < 1e-6);
        assert!((p[1] - 1.0f32.sin()).abs() < 1e-6);
        assert_eq!(p[2], 0.0);
    }
}
