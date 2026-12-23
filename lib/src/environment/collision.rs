// Lasers shortened by the environment (Beat Saber: TubeBloomPrePassLightCollisionEffect with
// TubeBloomPrePassLightCollisionEffectUpdater):
// - Each frame a ray from the effect transform along its up axis (Unity), as long as the tube
//   (times the local scale y of _scaleTransform with _useScale), is cast against the colliders of
//   _environmentLayerMask (RaycastCommand: hitTriggers, no back faces, no multiple faces).
//   Only tubes with enabled renderers cast (NeedsUpdate, otherwise the mask is 0: no hit).
// - Hit: the collision length of the tube is saturate(hit distance / ray length) * _length, the
//   tube (core, baked glow, bloom pre-pass line) is cut there, the end alpha follows
//   (collisionEndAlpha). The hit point transform goes to the hit point, turned to the normal
//   (Quaternion.LookRotation), its light gets _hitPointDistanceToAlphaCurve(fraction).
// - No hit: the collision length is float.MaxValue (the full tube).
//
// Unity's raycasts don't hit a collider which contains the origin of the ray (boxes, spheres)
// and only the front faces of mesh colliders (hitBackfaces false). The colliders are boxes,
// spheres and meshes (BVH of the triangles) in the local space of their transform.

use std::rc::Rc;

use cgmath::{ElementWise, InnerSpace, Quaternion, Rotation, Vector3, Zero};

#[derive(Clone, Copy, Debug)]
pub struct RayHit {
    pub dist: f32, // Along the ray (the direction is not normalized: in its units)
    pub point: Vector3<f32>,
    pub normal: Vector3<f32>, // Normalized, world
    pub collider: usize, // Index in Colliders.colliders
}

// Triangles of a mesh collider (rsaber space, clockwise front faces like the imported meshes)
// with a bounding volume hierarchy.
pub struct ColliderMesh {
    tris: Box<[[Vector3<f32>; 3]]>,
    nodes: Box<[BvhNode]>,
}

#[derive(Clone, Copy)]
struct BvhNode {
    min: Vector3<f32>,
    max: Vector3<f32>,
    // Leaf: count > 0, triangles start..start + count. Inner node: children start, start + 1.
    start: u32,
    count: u32,
}

const LEAF_TRIS: usize = 4;

fn vmin(a: Vector3<f32>, b: Vector3<f32>) -> Vector3<f32> {
    Vector3::new(a.x.min(b.x), a.y.min(b.y), a.z.min(b.z))
}

fn vmax(a: Vector3<f32>, b: Vector3<f32>) -> Vector3<f32> {
    Vector3::new(a.x.max(b.x), a.y.max(b.y), a.z.max(b.z))
}

impl ColliderMesh {
    pub fn new(tris: &[[f32; 9]]) -> Self {
        let mut tris: Vec<[Vector3<f32>; 3]> = tris.iter().map(|t| [
            Vector3::new(t[0], t[1], t[2]),
            Vector3::new(t[3], t[4], t[5]),
            Vector3::new(t[6], t[7], t[8]),
        ]).collect();

        let mut nodes = Vec::new();
        if !tris.is_empty() {
            nodes.push(BvhNode { min: Vector3::zero(), max: Vector3::zero(), start: 0, count: 0 });
            let len = tris.len();
            Self::build(&mut tris, &mut nodes, 0, 0, len);
        }

        Self {
            tris: tris.into_boxed_slice(),
            nodes: nodes.into_boxed_slice(),
        }
    }

    // Median split along the longest axis of the triangle centers.
    fn build(tris: &mut [[Vector3<f32>; 3]], nodes: &mut Vec<BvhNode>, node: usize, start: usize, end: usize) {
        let mut min = Vector3::new(f32::MAX, f32::MAX, f32::MAX);
        let mut max = -min;
        let mut cmin = min;
        let mut cmax = max;
        for tri in tris[start..end].iter() {
            for v in tri.iter() {
                min = vmin(min, *v);
                max = vmax(max, *v);
            }
            let c = (tri[0] + tri[1] + tri[2]) / 3.0;
            cmin = vmin(cmin, c);
            cmax = vmax(cmax, c);
        }

        if end - start <= LEAF_TRIS {
            nodes[node] = BvhNode { min, max, start: start as u32, count: (end - start) as u32 };
            return;
        }

        let extent = cmax - cmin;
        let axis = if extent.x >= extent.y && extent.x >= extent.z { 0 } else if extent.y >= extent.z { 1 } else { 2 };
        let key = |tri: &[Vector3<f32>; 3]| tri[0][axis] + tri[1][axis] + tri[2][axis];
        let mid = (start + end) / 2;
        tris[start..end].select_nth_unstable_by(mid - start, |a, b| key(a).total_cmp(&key(b)));

        let children = nodes.len();
        nodes.push(BvhNode { min, max, start: 0, count: 0 });
        nodes.push(BvhNode { min, max, start: 0, count: 0 });
        nodes[node] = BvhNode { min, max, start: children as u32, count: 0 };
        Self::build(tris, nodes, children, start, mid);
        Self::build(tris, nodes, children + 1, mid, end);
    }

    // Nearest front face hit (t in (0, max_t]), flip: front faces counter-clockwise (negative scale).
    fn raycast(&self, o: Vector3<f32>, d: Vector3<f32>, max_t: f32, flip: bool) -> Option<(f32, Vector3<f32>)> {
        if self.nodes.is_empty() {
            return None;
        }

        let inv = Vector3::new(1.0 / d.x, 1.0 / d.y, 1.0 / d.z);
        let mut best_t = max_t;
        let mut best_n = None;
        let mut stack = [0u32; 64];
        let mut sp = 1;

        while sp > 0 {
            sp -= 1;
            let node = &self.nodes[stack[sp] as usize];
            if aabb_enter(o, inv, node.min, node.max).is_none_or(|t| t > best_t) {
                continue;
            }

            if node.count > 0 {
                for tri in self.tris[node.start as usize..(node.start + node.count) as usize].iter() {
                    if let Some((t, n)) = ray_triangle(o, d, tri, flip) && t <= best_t {
                        best_t = t;
                        best_n = Some(n);
                    }
                }
            } else if sp + 2 <= stack.len() {
                stack[sp] = node.start;
                stack[sp + 1] = node.start + 1;
                sp += 2;
            }
        }

        best_n.map(|n| (best_t, n))
    }
}

// Ray parameter where the ray enters the box (0 if it starts inside), None if it misses it.
fn aabb_enter(o: Vector3<f32>, inv: Vector3<f32>, min: Vector3<f32>, max: Vector3<f32>) -> Option<f32> {
    let mut t0 = 0.0f32;
    let mut t1 = f32::MAX;
    for axis in 0..3 {
        let a = (min[axis] - o[axis]) * inv[axis];
        let b = (max[axis] - o[axis]) * inv[axis];
        let (near, far) = if a <= b { (a, b) } else { (b, a) };
        // NaN (0 * inf, origin on a slab of a parallel ray) keeps the interval.
        if near > t0 {
            t0 = near;
        }
        if far < t1 {
            t1 = far;
        }
        if t0 > t1 {
            return None;
        }
    }
    Some(t0)
}

// Möller-Trumbore, front faces only: the imported triangles have clockwise front faces in rsaber
// space, so the front normal is -cross(b - a, c - a) (the other way with flip).
pub fn ray_triangle(o: Vector3<f32>, d: Vector3<f32>, tri: &[Vector3<f32>; 3], flip: bool) -> Option<(f32, Vector3<f32>)> {
    let e1 = tri[1] - tri[0];
    let e2 = tri[2] - tri[0];
    let cross = e1.cross(e2);
    let front = if flip { cross } else { -cross };
    if d.dot(front) >= 0.0 {
        return None; // Back face (or parallel).
    }

    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv_det = 1.0 / det;
    let s = o - tri[0];
    let u = s.dot(p) * inv_det;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv_det;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv_det;
    (t > 0.0).then(|| (t, front.normalize()))
}

// Box (center, half size): the entry point. None if the ray starts inside (Unity).
pub fn ray_box(o: Vector3<f32>, d: Vector3<f32>, center: Vector3<f32>, half: Vector3<f32>, max_t: f32) -> Option<(f32, Vector3<f32>)> {
    let min = center - half;
    let max = center + half;
    let mut t0 = f32::MIN;
    let mut t1 = f32::MAX;
    let mut normal = Vector3::zero();
    for axis in 0..3 {
        if d[axis].abs() < 1e-12 {
            if o[axis] < min[axis] || o[axis] > max[axis] {
                return None;
            }
            continue;
        }
        let a = (min[axis] - o[axis]) / d[axis];
        let b = (max[axis] - o[axis]) / d[axis];
        let (near, far, sign) = if a <= b { (a, b, -1.0) } else { (b, a, 1.0) };
        if near > t0 {
            t0 = near;
            normal = Vector3::zero();
            normal[axis] = sign;
        }
        t1 = t1.min(far);
    }
    (t0 <= t1 && t0 > 0.0 && t0 <= max_t).then_some((t0, normal))
}

// Sphere: the entry point. None if the ray starts inside (Unity).
pub fn ray_sphere(o: Vector3<f32>, d: Vector3<f32>, center: Vector3<f32>, radius: f32, max_t: f32) -> Option<(f32, Vector3<f32>)> {
    let m = o - center;
    let c = m.dot(m) - radius * radius;
    if c <= 0.0 {
        return None; // Inside.
    }
    let a = d.dot(d);
    let b = m.dot(d);
    if b >= 0.0 {
        return None; // Moving away.
    }
    let disc = b * b - a * c;
    if disc < 0.0 {
        return None;
    }
    let t = (-b - disc.sqrt()) / a;
    (t > 0.0 && t <= max_t).then(|| (t, (m + d * t) / radius))
}

pub enum ColliderShape {
    Box { center: Vector3<f32>, half: Vector3<f32> },
    Sphere { center: Vector3<f32>, radius: f32 },
    Mesh(Rc<ColliderMesh>),
}

// Transform of a collider: world = pos + rot * (scale * local).
#[derive(Clone, Copy)]
pub struct ColliderXf {
    pub pos: Vector3<f32>,
    pub rot: Quaternion<f32>,
    pub scale: Vector3<f32>,
}

pub struct Collider {
    pub shape: ColliderShape,
    pub layer_bit: u32,
    pub xf: ColliderXf,
}

impl Collider {
    // Nearest hit within max_t (ray parameter, d need not be normalized).
    pub fn raycast(&self, o: Vector3<f32>, d: Vector3<f32>, max_t: f32) -> Option<(f32, Vector3<f32>)> {
        let xf = &self.xf;
        if xf.scale.x == 0.0 || xf.scale.y == 0.0 || xf.scale.z == 0.0 {
            return None;
        }
        let inv_scale = Vector3::new(1.0 / xf.scale.x, 1.0 / xf.scale.y, 1.0 / xf.scale.z);
        let inv_rot = xf.rot.invert();
        // Local ray: the parameter t is the same.
        let lo = (inv_rot * (o - xf.pos)).mul_element_wise(inv_scale);
        let ld = (inv_rot * d).mul_element_wise(inv_scale);

        let (t, ln) = match &self.shape {
            ColliderShape::Box { center, half } => ray_box(lo, ld, *center, *half, max_t)?,
            ColliderShape::Sphere { center, radius } => {
                // Unity: the radius times the largest absolute scale, so the sphere stays round.
                let s = xf.scale.x.abs().max(xf.scale.y.abs()).max(xf.scale.z.abs());
                let wc = xf.pos + xf.rot * center.mul_element_wise(xf.scale);
                let (t, n) = ray_sphere(o, d, wc, radius * s, max_t)?;
                return Some((t, n));
            },
            ColliderShape::Mesh(mesh) => {
                let flip = xf.scale.x * xf.scale.y * xf.scale.z < 0.0;
                mesh.raycast(lo, ld, max_t, flip)?
            },
        };

        // Normal: inverse transpose of the scale, then the rotation.
        let n = (xf.rot * ln.mul_element_wise(inv_scale)).normalize();
        Some((t, n))
    }
}

pub struct Colliders {
    pub colliders: Box<[Collider]>,
}

impl Colliders {
    // Nearest hit of the colliders of the layer mask along o + t * d, t in (0, 1] (d: the whole ray).
    pub fn raycast(&self, o: Vector3<f32>, d: Vector3<f32>, mask: u32) -> Option<RayHit> {
        let mut best: Option<(f32, Vector3<f32>, usize)> = None;
        for (index, collider) in self.colliders.iter().enumerate() {
            if collider.layer_bit & mask == 0 {
                continue;
            }
            let max_t = best.map_or(1.0, |(t, _, _)| t);
            if let Some((t, n)) = collider.raycast(o, d, max_t) && t <= max_t {
                best = Some((t, n, index));
            }
        }

        best.map(|(t, normal, collider)| RayHit { dist: t, point: o + d * t, normal, collider })
    }
}

// Vector3.Reflect: the direction mirrored at the plane of the (normalized) normal.
pub fn reflect(d: Vector3<f32>, normal: Vector3<f32>) -> Vector3<f32> {
    d - normal * (2.0 * d.dot(normal))
}

// Quaternion.LookRotation(forward, up = Unity y) in rsaber space, for the local frame of a sprite
// (rsaber: the quad in the local xz plane, its normal local y): local x = Unity's right, local y =
// the forward (normal), local z = Unity's up.
pub fn look_rotation_rs(forward: Vector3<f32>) -> Quaternion<f32> {
    let f = forward.normalize();
    // Unity: right = cross(up, forward) (left-handed); rsaber: cross(forward, up). Beat Saber's
    // normals pointing up or down: Unity turns from the rotation to the forward direction, here
    // right = x.
    let up = Vector3::unit_z();
    let r = f.cross(up);
    let r = if r.magnitude2() < 1e-10 { Vector3::unit_x() } else { r.normalize() };
    let u = r.cross(f).normalize();
    // Columns (local x, y, z) = (r, f, u).
    Quaternion::from(cgmath::Matrix3::from_cols(r, f, u))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: f32, y: f32, z: f32) -> Vector3<f32> {
        Vector3::new(x, y, z)
    }

    #[test]
    fn box_and_sphere() {
        // Ray along +y from the origin, box from y 4 to 6.
        let (t, n) = ray_box(v(0.0, 0.0, 0.0), v(0.0, 10.0, 0.0), v(0.0, 5.0, 0.0), v(1.0, 1.0, 1.0), 1.0).unwrap();
        assert!((t - 0.4).abs() < 1e-6);
        assert_eq!(n, v(0.0, -1.0, 0.0));
        // Starts inside: no hit (Unity).
        assert!(ray_box(v(0.0, 5.0, 0.0), v(0.0, 10.0, 0.0), v(0.0, 5.0, 0.0), v(1.0, 1.0, 1.0), 1.0).is_none());
        // Too short.
        assert!(ray_box(v(0.0, 0.0, 0.0), v(0.0, 3.0, 0.0), v(0.0, 5.0, 0.0), v(1.0, 1.0, 1.0), 1.0).is_none());

        let (t, n) = ray_sphere(v(0.0, 0.0, 0.0), v(0.0, 10.0, 0.0), v(0.0, 5.0, 0.0), 1.0, 1.0).unwrap();
        assert!((t - 0.4).abs() < 1e-6);
        assert!((n - v(0.0, -1.0, 0.0)).magnitude() < 1e-6);
        assert!(ray_sphere(v(0.0, 5.0, 0.0), v(0.0, 10.0, 0.0), v(0.0, 5.0, 0.0), 1.0, 1.0).is_none());
        assert!(ray_sphere(v(3.0, 0.0, 0.0), v(0.0, 10.0, 0.0), v(0.0, 5.0, 0.0), 1.0, 1.0).is_none());
    }

    #[test]
    fn triangle_front_faces() {
        // Clockwise seen from -y (the ray comes from -y): front face.
        let tri = [v(-1.0, 2.0, -1.0), v(-1.0, 2.0, 1.0), v(1.0, 2.0, 0.0)];
        let d = v(0.0, 1.0, 0.0);
        // Seen from -y (looking along +y, x right, z up): a(-1,-1) -> b(-1,1) -> c(1,0) is clockwise.
        let hit = ray_triangle(v(0.0, 0.0, 0.0), d, &tri, false);
        let (t, n) = hit.expect("front face");
        assert!((t - 2.0).abs() < 1e-6);
        assert!((n - v(0.0, -1.0, 0.0)).magnitude() < 1e-6, "{:?}", n);
        // From the other side: back face, no hit (Unity: hitBackfaces false).
        assert!(ray_triangle(v(0.0, 4.0, 0.0), -d, &tri, false).is_none());
        // Mirrored transform: the other side is the front.
        assert!(ray_triangle(v(0.0, 4.0, 0.0), -d, &tri, true).is_some());
    }

    #[test]
    fn bvh_matches_brute_force() {
        // A grid of small triangles in planes y = 1..8, front faces towards -y.
        let mut tris = Vec::new();
        for plane in 1..9 {
            for i in 0..10 {
                for j in 0..10 {
                    let (x, z, y) = (i as f32 - 5.0, j as f32 - 5.0, plane as f32 + (i + j) as f32 * 0.01);
                    tris.push([x, y, z, x, y, z + 1.0, x + 1.0, y, z]);
                }
            }
        }
        let mesh = ColliderMesh::new(&tris);
        let all: Vec<[Vector3<f32>; 3]> = tris.iter().map(|t| [v(t[0], t[1], t[2]), v(t[3], t[4], t[5]), v(t[6], t[7], t[8])]).collect();

        let mut seed = 12345u32;
        let mut rnd = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f32 / 16777216.0
        };
        for _ in 0..200 {
            let o = v(rnd() * 10.0 - 5.0, rnd() * 2.0 - 1.0, rnd() * 10.0 - 5.0);
            let d = v(rnd() - 0.5, 1.0 + rnd(), rnd() - 0.5) * (rnd() * 12.0);
            let brute = all.iter().filter_map(|tri| ray_triangle(o, d, tri, false)).filter(|(t, _)| *t <= 1.0).map(|(t, _)| t).fold(None, |best: Option<f32>, t| Some(best.map_or(t, |b| b.min(t))));
            let bvh = mesh.raycast(o, d, 1.0, false).map(|(t, _)| t);
            match (brute, bvh) {
                (None, None) => {},
                (Some(a), Some(b)) => assert!((a - b).abs() < 1e-5, "{} {}", a, b),
                other => panic!("{:?}", other),
            }
        }
    }

    #[test]
    fn transformed_collider() {
        // Unit box (half 0.5) scaled by 2 in x, at (0, 10, 0), turned by 90 degrees around z.
        let rot = Quaternion::from(cgmath::Matrix3::from_angle_z(cgmath::Deg(90.0)));
        let collider = Collider {
            shape: ColliderShape::Box { center: Vector3::zero(), half: v(0.5, 0.5, 0.5) },
            layer_bit: 1 << 14,
            xf: ColliderXf { pos: v(0.0, 10.0, 0.0), rot, scale: v(2.0, 1.0, 1.0) },
        };
        let colliders = Colliders { colliders: Box::from([collider]) };
        // After the turn the box is 2 m along y: hit at y = 9.
        let hit = colliders.raycast(v(0.0, 0.0, 0.0), v(0.0, 20.0, 0.0), 1 << 14).unwrap();
        assert!((hit.dist - 0.45).abs() < 1e-5, "{}", hit.dist);
        assert!((hit.point - v(0.0, 9.0, 0.0)).magnitude() < 1e-4);
        assert!((hit.normal - v(0.0, -1.0, 0.0)).magnitude() < 1e-4, "{:?}", hit.normal);
        // Other layer: no hit.
        assert!(colliders.raycast(v(0.0, 0.0, 0.0), v(0.0, 20.0, 0.0), 1 << 3).is_none());
    }

    #[test]
    fn look_rotation() {
        // Normal -y (towards the player): the quad faces it (Unity: turned by 180 degrees around up).
        let q = look_rotation_rs(v(0.0, -1.0, 0.0));
        assert!((q * Vector3::unit_y() - v(0.0, -1.0, 0.0)).magnitude() < 1e-5);
        assert!((q * Vector3::unit_z() - v(0.0, 0.0, 1.0)).magnitude() < 1e-5);
        // Normal straight up (no defined right axis).
        let q = look_rotation_rs(v(0.0, 0.0, 1.0));
        assert!((q * Vector3::unit_y() - v(0.0, 0.0, 1.0)).magnitude() < 1e-5);
    }

    #[test]
    fn reflect_and_collider_index() {
        let r = reflect(Vector3::new(1.0, -1.0, 0.0), Vector3::new(0.0, 1.0, 0.0));
        assert!((r - Vector3::new(1.0, 1.0, 0.0)).magnitude() < 1e-6);

        let xf = ColliderXf { pos: Vector3::new(0.0, 0.0, 0.0), rot: Quaternion::new(1.0, 0.0, 0.0, 0.0), scale: Vector3::new(1.0, 1.0, 1.0) };
        let near = Collider { shape: ColliderShape::Box { center: Vector3::new(0.0, 0.0, 5.0), half: Vector3::new(1.0, 1.0, 0.5) }, layer_bit: 1, xf };
        let far = Collider { shape: ColliderShape::Box { center: Vector3::new(0.0, 0.0, 8.0), half: Vector3::new(1.0, 1.0, 0.5) }, layer_bit: 1, xf };
        let colliders = Colliders { colliders: Box::from([far, near]) };
        let hit = colliders.raycast(Vector3::new(0.0, 0.0, 0.0), Vector3::new(0.0, 0.0, 10.0), 1).unwrap();
        assert_eq!(hit.collider, 1);
        assert!((hit.dist - 0.45).abs() < 1e-5);
        assert!((hit.normal - Vector3::new(0.0, 0.0, -1.0)).magnitude() < 1e-5);
    }
}
