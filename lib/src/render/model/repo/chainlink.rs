// Chain link like in Beat Saber (BurstSliderNote): a flat slice of a note (halves for the
// debris, like Cube) with a small dot. Without the imported model, the cube is flattened.
use std::cell::RefCell;
use std::rc::Rc;

use cgmath::{One, Quaternion, Vector3, Zero};

use crate::asset::AssetManagerRc;
use crate::output::OutputDeviceRc;
use crate::render::model::{BsModels, Color, InstNoteBuf, InstNoteGlowBuf, InstPhongColorBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, NOTEGLOW_CUTOUT_SCALE, NOTEGLOW_MODE_DOT, NOTE_MATERIAL, NoteGlow, Obj, PhongParam};
use crate::ui::UIManagerRc;

// Without the imported model: the note cube flattened along the arrow axis (Beat Saber:
// CubeNoteSliceHD is 0.08 m thin), the dot smaller.
const FALLBACK_BODY_SCALE: [f32; 3] = [1.0, 1.0, 0.16];
const FALLBACK_DOT_SCALE: [f32; 3] = [0.4, 1.0, 0.4];

pub struct ChainLinkParam {
    color: Color,
    phong_param: PhongParam,
    dot_color: Color,
    dot_phong_param: PhongParam,
    models_opt: Option<Rc<BsModels>>,
}

impl ChainLinkParam {
    pub fn new(color: &Color, phong_param: &PhongParam, dot_color: &Color, dot_phong_param: &PhongParam) -> Self {
        Self {
            color: *color,
            phong_param: *phong_param,
            dot_color: *dot_color,
            dot_phong_param: *dot_phong_param,
            models_opt: None,
        }
    }

    // Use the imported Beat Saber model, if available.
    pub fn with_models(mut self, models_opt: Option<Rc<BsModels>>) -> Self {
        self.models_opt = models_opt;
        self
    }

    fn imported(models_opt: &Option<Rc<BsModels>>) -> bool {
        models_opt.as_ref().is_some_and(|models| models.has_note_glows() && ["note_slice_l", "note_slice_r", "link_circle"].iter().all(|name| models.has(name)))
    }
}

impl ModelFactory for ChainLinkParam {
    type Model = ChainLink;

    fn get_mesh(asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        // Mesh is unit (1m) sized and the object center is at the origin.

        Obj::open(asset_mgr, output_device, "cube", &[
            ("body_l", &InstShaderType::PhongColor), // 0
            ("body_r", &InstShaderType::PhongColor), // 1
            ("dot", &InstShaderType::PhongColor), // 2
        ])
    }

    fn get_mesh_dyn(&self, asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        if let Some(models) = &self.models_opt && Self::imported(&self.models_opt) {
            let body_sh_type = if models.has_reflection() { InstShaderType::Note } else { InstShaderType::PhongColor };

            if let Some(mesh) = models.create_mesh(output_device.clone(), &[
                ("note_slice_l", body_sh_type.clone()), // 0
                ("note_slice_r", body_sh_type), // 1
                ("link_circle", InstShaderType::NoteGlowDot), // 2
            ]) {
                return mesh;
            }
        }

        Self::get_mesh(asset_mgr, output_device)
    }

    fn create(self, handle: ModelHandle, output_device: OutputDeviceRc, inst_sh_impls: &mut [InstShaderImplType], _ui_manager: UIManagerRc) -> Self::Model {
        // Like the notes: reflection cube map of the body, texture of the dot.

        let mut imported = false;

        if let Some(models) = &self.models_opt {
            for inst_sh_impl in inst_sh_impls.iter_mut() {
                if let InstShaderImplType::Note(note) = inst_sh_impl && !note.has_reflection() && let Some((sampler, texture)) = models.get_reflection(&output_device) {
                    note.set_reflection(&sampler, &texture);
                }

                if let InstShaderImplType::NoteGlow(note_glow) = inst_sh_impl {
                    imported = true;

                    if !note_glow.has_texture() && let Some((sampler, texture)) = models.get_note_glow(NoteGlow::Circle, &output_device) {
                        note_glow.set_texture(&sampler, &texture);
                    }
                }
            }
        }

        ChainLink::new(self, handle, imported)
    }
}

pub struct ChainLink {
    param: ChainLinkParam,
    handle: ModelHandle,
    imported: bool,
    inner: RefCell<Inner>,
}

struct Inner {
    sliced: bool,
    hide_body: bool, // Ghost notes.
    arrow_transparency: f32, // Disappearing arrows / ghost notes: fade of the dot (1 visible).
    scale: f32,
    pos: Vector3<f32>,
    pos_l: Vector3<f32>,
    pos_r: Vector3<f32>,
    rot: Quaternion<f32>,
    rot_l: Quaternion<f32>,
    rot_r: Quaternion<f32>,
    cutout: f32, // Dissolve when the level failed (Beat Saber: CutoutEffect).
}

impl ChainLink {
    fn new(param: ChainLinkParam, handle: ModelHandle, imported: bool) -> Self {
        Self {
            param,
            handle,
            imported,
            inner: RefCell::new(Inner {
                sliced: false,
                hide_body: false,
                arrow_transparency: 1.0,
                scale: 1.0,
                pos: Vector3::zero(),
                pos_l: Vector3::zero(),
                pos_r: Vector3::zero(),
                rot: Quaternion::one(),
                rot_l: Quaternion::one(),
                rot_r: Quaternion::one(),
                cutout: 0.0,
            }),
        }
    }

    // Level failed: the link dissolves (0: none, 1: dissolved), the dot goes at once (Beat
    // Saber: ColorNoteVisuals hides arrow and circle when the dissolving starts).
    pub fn set_cutout(&self, cutout: f32) {
        self.inner.borrow_mut().cutout = cutout;
        self.handle.set_visible(2, false);
    }

    // Ghost notes: the body is not drawn. Call it before set_visible.
    pub fn set_hide_body(&self, hide: bool) {
        self.inner.borrow_mut().hide_body = hide;
    }

    pub fn set_arrow_transparency(&self, transparency: f32) {
        self.inner.borrow_mut().arrow_transparency = transparency.clamp(0.0, 1.0);
    }

    pub fn set_visible(&self, visible: bool) {
        let hide_body = self.inner.borrow().hide_body;
        self.handle.set_visible(0, visible && !hide_body);
        self.handle.set_visible(1, visible && !hide_body);
        self.handle.set_visible(2, visible && !self.inner.borrow().sliced);
    }

    // The halves fly apart (see set_pos_l/r), the dot is not visible.
    pub fn sliced(&self) {
        self.inner.borrow_mut().sliced = true;
        self.handle.set_visible(2, false);
    }

    pub fn set_visible_l(&self, visible: bool) {
        self.handle.set_visible(0, visible);
    }

    pub fn set_visible_r(&self, visible: bool) {
        self.handle.set_visible(1, visible);
    }

    pub fn set_scale(&self, scale: f32) {
        self.inner.borrow_mut().scale = scale;
    }

    pub fn set_pos(&self, pos: &Vector3<f32>) {
        self.inner.borrow_mut().pos = *pos;
    }

    pub fn set_rot(&self, rot: &Quaternion<f32>) {
        self.inner.borrow_mut().rot = *rot;
    }

    pub fn set_pos_l(&self, pos: &Vector3<f32>) {
        self.inner.borrow_mut().pos_l = *pos;
    }

    pub fn set_pos_r(&self, pos: &Vector3<f32>) {
        self.inner.borrow_mut().pos_r = *pos;
    }

    pub fn set_rot_l(&self, rot: &Quaternion<f32>) {
        self.inner.borrow_mut().rot_l = *rot;
    }

    pub fn set_rot_r(&self, rot: &Quaternion<f32>) {
        self.inner.borrow_mut().rot_r = *rot;
    }

    fn get_transform(&self, inst_index: u16) -> (Vector3<f32>, Vector3<f32>, Quaternion<f32>) {
        let inner = self.inner.borrow();

        let (pos, rot) = match (inner.sliced, inst_index) {
            (true, 0) => (inner.pos_l, inner.rot_l),
            (true, 1) => (inner.pos_r, inner.rot_r),
            _ => (inner.pos, inner.rot),
        };

        let factor = match (self.imported, inst_index) {
            (true, _) => [1.0, 1.0, 1.0],
            (false, 2) => FALLBACK_DOT_SCALE,
            (false, _) => FALLBACK_BODY_SCALE,
        };

        (Vector3::new(factor[0], factor[1], factor[2]) * inner.scale, pos, rot)
    }
}

impl Model for ChainLink {
    fn in_floor_mirror(&self) -> bool {
        true
    }

    fn fill_note(&self, inst_index: u16) -> InstNoteBuf {
        assert!(inst_index < 2);

        let (scale, pos, rot) = self.get_transform(inst_index);
        InstNoteBuf::fill(&self.param.color, &NOTE_MATERIAL, &scale, &rot, &pos).with_cutout(self.inner.borrow().cutout)
    }

    fn fill_note_glow(&self, inst_index: u16) -> InstNoteGlowBuf {
        assert!(inst_index == 2);

        let cutout = 1.0 - self.inner.borrow().arrow_transparency;
        let (scale, pos, rot) = self.get_transform(inst_index);
        InstNoteGlowBuf::fill(&self.param.color, NOTEGLOW_MODE_DOT + cutout * NOTEGLOW_CUTOUT_SCALE, &scale, &rot, &pos)
    }

    fn fill_phong_color(&self, inst_index: u16) -> InstPhongColorBuf {
        let (color, phong_param) = match inst_index {
            0 | 1 => (&self.param.color, &self.param.phong_param),
            2 => (&self.param.dot_color, &self.param.dot_phong_param),
            _ => panic!("Unknown inst_index"),
        };

        let (scale, pos, rot) = self.get_transform(inst_index);
        InstPhongColorBuf::fill(color, phong_param, &scale, &rot, &pos)
    }
}
