// Debris of cut notes like in Beat Saber (NoteDebris with the material NoteDebrisHD): one piece
// is the note body (without arrow), cut along the saber plane, see pn_notedebris.wgsl.

use std::cell::RefCell;
use std::rc::Rc;

use cgmath::{One, Quaternion, Vector3, Zero};
use wgpu::{AddressMode, FilterMode, Sampler, TextureFormat, TextureView};

use crate::asset::AssetManagerRc;
use crate::output::{OutputDeviceRc, OutputSamplerDesc};
use crate::render::model::{BsModels, Color, InstNoteDebrisBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle};
use crate::ui::UIManagerRc;

// Beat Saber: Noise3DTexturesGenerator, a 16x16x16 texture of tileable Perlin noise (repeat 6,
// scale 6) with more contrast (1.8), sampled bilinear and repeated.
const NOISE_SIZE: u32 = 16;
const NOISE_SCALE: f32 = 6.0;
const NOISE_REPEAT: i32 = 6;
const NOISE_CONTRAST: f32 = 1.8;

pub struct NoteDebrisParam {
    models: Rc<BsModels>,
}

impl NoteDebrisParam {
    // None, if the imported models don't have the note body and its reflection.
    pub fn new(models: &Rc<BsModels>) -> Option<Self> {
        (models.has_reflection() && models.has("note_body_l") && models.has("note_body_r")).then(|| Self {
            models: Rc::clone(models),
        })
    }
}

impl ModelFactory for NoteDebrisParam {
    type Model = NoteDebris;

    fn get_mesh(_asset_mgr: AssetManagerRc, _output_device: OutputDeviceRc) -> Mesh {
        panic!("NoteDebris needs the imported models, see get_mesh_dyn()");
    }

    fn get_mesh_dyn(&self, _asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        // The whole note body (both halves of the model), the cut plane is in the shader.

        // Debris of chain heads (Beat Saber: NoteDebrisSpawner by gameplayType) is their own body
        // (submeshes 2, 3), if imported.

        let mut parts = vec![
            ("note_body_l", InstShaderType::NoteDebris), // 0
            ("note_body_r", InstShaderType::NoteDebris), // 1
        ];

        if has_heads(&self.models) {
            parts.push(("note_head_l", InstShaderType::NoteDebris)); // 2
            parts.push(("note_head_r", InstShaderType::NoteDebris)); // 3
        }

        self.models.create_mesh(output_device, &parts).expect("Note body is missing")
    }

    fn create(self, handle: ModelHandle, output_device: OutputDeviceRc, inst_sh_impls: &mut [InstShaderImplType], _ui_manager: UIManagerRc) -> Self::Model {
        for inst_sh_impl in inst_sh_impls.iter_mut() {
            if let InstShaderImplType::NoteDebris(debris) = inst_sh_impl && !debris.has_textures() && let Some((sampler, reflection)) = self.models.get_reflection(&output_device) {
                let (cutout_sampler, cutout) = cutout_noise_texture(&output_device);
                debris.set_textures(&sampler, &reflection, &cutout_sampler, &cutout);
            }
        }

        NoteDebris {
            handle,
            heads: has_heads(&self.models),
            inner: RefCell::new(Inner {
                head: false,
                color: Color([1.0, 1.0, 1.0]),
                cut_plane: [1.0, 0.0, 0.0, 0.0],
                cutout: [0.0; 4],
                scale: Vector3::new(1.0, 1.0, 1.0),
                rot: Quaternion::one(),
                pos: Vector3::zero(),
            }),
        }
    }
}

pub struct NoteDebris {
    handle: ModelHandle,
    heads: bool,
    inner: RefCell<Inner>,
}

fn has_heads(models: &BsModels) -> bool {
    models.has("note_head_l") && models.has("note_head_r")
}

struct Inner {
    head: bool, // Piece of a chain head.
    color: Color,
    cut_plane: [f32; 4],
    cutout: [f32; 4],
    scale: Vector3<f32>,
    rot: Quaternion<f32>,
    pos: Vector3<f32>,
}

impl NoteDebris {
    pub fn set_visible(&self, visible: bool) {
        let head = self.heads && self.inner.borrow().head;

        self.handle.set_visible(0, visible && !head);
        self.handle.set_visible(1, visible && !head);

        if self.heads {
            self.handle.set_visible(2, visible && head);
            self.handle.set_visible(3, visible && head);
        }
    }

    // Piece of a chain head (its own body) or of a note, call it before set_visible.
    pub fn set_head(&self, head: bool) {
        self.inner.borrow_mut().head = head;
    }

    // cut_plane: normal (model axes) and offset [m] of the plane in the model space (scaled),
    // the kept part is in front of the plane.
    pub fn init(&self, color: &Color, cut_plane: &[f32; 4], cutout_offset: &[f32; 3]) {
        let mut inner = self.inner.borrow_mut();
        inner.color = *color;
        inner.cut_plane = *cut_plane;
        inner.cutout = [cutout_offset[0], cutout_offset[1], cutout_offset[2], 0.0];
    }

    // Dissolve of the debris (0: none, 1: dissolved).
    pub fn set_cutout(&self, cutout: f32) {
        self.inner.borrow_mut().cutout[3] = cutout;
    }

    pub fn set_transform(&self, scale: &Vector3<f32>, rot: &Quaternion<f32>, pos: &Vector3<f32>) {
        let mut inner = self.inner.borrow_mut();
        inner.scale = *scale;
        inner.rot = *rot;
        inner.pos = *pos;
    }
}

impl Model for NoteDebris {
    fn fill_note_debris(&self, _inst_index: u16) -> InstNoteDebrisBuf {
        let inner = self.inner.borrow();
        InstNoteDebrisBuf::fill(&inner.color, &inner.cut_plane, &inner.cutout, &inner.scale, &inner.rot, &inner.pos)
    }
}

// Also used by the notes and bombs (dissolve when the level failed, see InstNote).
pub fn cutout_noise_texture(output_device: &OutputDeviceRc) -> (Sampler, TextureView) {
    let size = NOISE_SIZE as usize;
    let mut data = vec![0u8; size * size * size];

    for z in 0..size {
        for y in 0..size {
            for x in 0..size {
                let f = |i: usize| NOISE_SCALE * i as f32 / NOISE_SIZE as f32;
                let v = perlin(f(x), f(y), f(z), NOISE_REPEAT);
                data[x + y * size + z * size * size] = (((v - 0.5) * NOISE_CONTRAST + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
    }

    let view = output_device.create_texture_3d(NOISE_SIZE, NOISE_SIZE, NOISE_SIZE, TextureFormat::R8Unorm, 1, &data);
    let sampler = output_device.create_sampler(&OutputSamplerDesc {
        address_mode_u: AddressMode::Repeat,
        address_mode_v: AddressMode::Repeat,
        address_mode_w: AddressMode::Repeat,
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        ..Default::default()
    });

    (sampler, view)
}

// Ken Perlin's improved noise (reference permutation), tileable with the given repeat. Returns
// 0..1.
fn perlin(x: f32, y: f32, z: f32, repeat: i32) -> f32 {
    let (x, y, z) = if repeat > 0 {
        let r = repeat as f32;
        (x % r, y % r, z % r)
    } else {
        (x, y, z)
    };

    let (xi, yi, zi) = (x as i32 & 255, y as i32 & 255, z as i32 & 255);
    let (xf, yf, zf) = (x - (x as i32) as f32, y - (y as i32) as f32, z - (z as i32) as f32);
    let (u, v, w) = (fade(xf), fade(yf), fade(zf));

    let inc = |n: i32| if repeat > 0 { (n + 1) % repeat } else { n + 1 };
    let p = |i: i32| PERMUTATION[(i & 255) as usize] as i32;
    let hash = |a: i32, b: i32, c: i32| p(p(p(a) + b) + c);

    let aaa = hash(xi, yi, zi);
    let aba = hash(xi, inc(yi), zi);
    let aab = hash(xi, yi, inc(zi));
    let abb = hash(xi, inc(yi), inc(zi));
    let baa = hash(inc(xi), yi, zi);
    let bba = hash(inc(xi), inc(yi), zi);
    let bab = hash(inc(xi), yi, inc(zi));
    let bbb = hash(inc(xi), inc(yi), inc(zi));

    let y1 = lerp(lerp(grad(aaa, xf, yf, zf), grad(baa, xf - 1.0, yf, zf), u), lerp(grad(aba, xf, yf - 1.0, zf), grad(bba, xf - 1.0, yf - 1.0, zf), u), v);
    let y2 = lerp(lerp(grad(aab, xf, yf, zf - 1.0), grad(bab, xf - 1.0, yf, zf - 1.0), u), lerp(grad(abb, xf, yf - 1.0, zf - 1.0), grad(bbb, xf - 1.0, yf - 1.0, zf - 1.0), u), v);

    (lerp(y1, y2, w) + 1.0) / 2.0
}

fn fade(t: f32) -> f32 {
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + t * (b - a)
}

fn grad(hash: i32, x: f32, y: f32, z: f32) -> f32 {
    match hash & 15 {
        0 => x + y,
        1 => -x + y,
        2 => x - y,
        3 => -x - y,
        4 => x + z,
        5 => -x + z,
        6 => x - z,
        7 => -x - z,
        8 => y + z,
        9 => -y + z,
        10 => y - z,
        11 => -y - z,
        12 => y + x,
        13 => -y + z,
        14 => y - x,
        _ => -y - z,
    }
}

const PERMUTATION: [u8; 256] = [
    151, 160, 137, 91, 90, 15, 131, 13, 201, 95, 96, 53, 194, 233, 7, 225, 140, 36, 103, 30, 69, 142, 8, 99, 37, 240, 21, 10, 23,
    190, 6, 148, 247, 120, 234, 75, 0, 26, 197, 62, 94, 252, 219, 203, 117, 35, 11, 32, 57, 177, 33, 88, 237, 149, 56, 87, 174,
    20, 125, 136, 171, 168, 68, 175, 74, 165, 71, 134, 139, 48, 27, 166, 77, 146, 158, 231, 83, 111, 229, 122, 60, 211, 133, 230,
    220, 105, 92, 41, 55, 46, 245, 40, 244, 102, 143, 54, 65, 25, 63, 161, 1, 216, 80, 73, 209, 76, 132, 187, 208, 89, 18, 169,
    200, 196, 135, 130, 116, 188, 159, 86, 164, 100, 109, 198, 173, 186, 3, 64, 52, 217, 226, 250, 124, 123, 5, 202, 38, 147, 118,
    126, 255, 82, 85, 212, 207, 206, 59, 227, 47, 16, 58, 17, 182, 189, 28, 42, 223, 183, 170, 213, 119, 248, 152, 2, 44, 154, 163,
    70, 221, 153, 101, 155, 167, 43, 172, 9, 129, 22, 39, 253, 19, 98, 108, 110, 79, 113, 224, 232, 178, 185, 112, 104, 218, 246, 97,
    228, 251, 34, 242, 193, 238, 210, 144, 12, 191, 179, 162, 241, 81, 51, 145, 235, 249, 14, 239, 107, 49, 192, 214, 31, 181, 199,
    106, 157, 184, 84, 204, 176, 115, 121, 50, 45, 127, 4, 150, 254, 138, 236, 205, 93, 222, 114, 67, 29, 24, 72, 243, 141, 128, 195,
    78, 66, 215, 61, 156, 180,
];
