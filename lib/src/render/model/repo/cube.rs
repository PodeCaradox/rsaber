// TODO: rename to Note, to be consistent with songinfo?
use std::cell::RefCell;
use std::rc::Rc;

use cgmath::{One, Quaternion, Vector3, Zero};

use crate::asset::AssetManagerRc;
use crate::output::OutputDeviceRc;
use crate::render::model::{BsModels, Color, InstNoteBuf, InstNoteGlowBuf, InstPhongColorBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, NOTEGLOW_MODE_ARROW, NOTEGLOW_MODE_ARROW_GLOW, NOTEGLOW_CUTOUT_SCALE, NOTEGLOW_MODE_DOT, NOTE_MATERIAL, NoteGlow, Obj, PhongParam};
use crate::ui::UIManagerRc;

pub enum CubeSymbol {
    Arrow,
    Dot,
}

pub struct CubeParam {
    symbol: CubeSymbol,
    body_color: Color,
    body_phong_param: PhongParam,
    symbol_color: Color,
    symbol_phong_param: PhongParam,
    models_opt: Option<Rc<BsModels>>,
}

impl CubeParam {
    pub fn new(symbol: CubeSymbol, body_color: &Color, body_phong_param: &PhongParam, symbol_color: &Color, symbol_phong_param: &PhongParam) -> Self {
        Self {
            symbol,
            body_color: *body_color,
            body_phong_param: *body_phong_param,
            symbol_color: *symbol_color,
            symbol_phong_param: *symbol_phong_param,
            models_opt: None,
        }
    }

    // Use the imported Beat Saber note model, if available.
    pub fn with_models(mut self, models_opt: Option<Rc<BsModels>>) -> Self {
        self.models_opt = models_opt;
        self
    }

    // Front of the note like in Beat Saber: arrow, arrow glow and dot glow (submeshes 2, 3, 4).
    fn has_glows(&self) -> bool {
        self.models_opt.as_ref().is_some_and(|models| models.has_note_glows())
    }
}

impl ModelFactory for CubeParam {
    type Model = Cube;

    fn get_mesh(asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        // Mesh is unit (1m) sized and the object center is at the origin.

        // TODO: Make it possible to use the same submesh, e.g. body_l and body_r are the same, but mirrored.
        Obj::open(asset_mgr, output_device, "cube", &[
            ("body_l", &InstShaderType::PhongColor), // 0
            ("body_r", &InstShaderType::PhongColor), // 1
            ("arrow", &InstShaderType::PhongColor), // 2
            ("dot", &InstShaderType::PhongColor), // 3
        ])
    }

    fn get_mesh_dyn(&self, asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        if let Some(models) = &self.models_opt {
            // With the reflection of Beat Saber, the body is shaded like Beat Saber's notes.

            let body_sh_type = if models.has_reflection() { InstShaderType::Note } else { InstShaderType::PhongColor };

            if self.has_glows() && let Some(mesh) = models.create_mesh(output_device.clone(), &[
                ("note_body_l", body_sh_type.clone()), // 0
                ("note_body_r", body_sh_type.clone()), // 1
                ("note_arrow", InstShaderType::NoteArrow), // 2
                ("note_circle_glow", InstShaderType::NoteGlowDot), // 3
                ("note_arrow_glow", InstShaderType::NoteGlowAdd), // 4
            ]) {
                return mesh;
            }

            if let Some(mesh) = models.create_mesh(output_device.clone(), &[
                ("note_body_l", body_sh_type.clone()), // 0
                ("note_body_r", body_sh_type), // 1
                ("note_arrow", InstShaderType::PhongColor), // 2
                ("note_dot", InstShaderType::PhongColor), // 3
            ]) {
                return mesh;
            }
        }

        Self::get_mesh(asset_mgr, output_device)
    }

    fn create(self, handle: ModelHandle, output_device: OutputDeviceRc, inst_sh_impls: &mut [InstShaderImplType], _ui_manager: UIManagerRc) -> Self::Model {
        // The note shader needs the reflection cube map.

        if let Some(models) = &self.models_opt {
            for (index, inst_sh_impl) in inst_sh_impls.iter_mut().enumerate() {
                if let InstShaderImplType::Note(note) = inst_sh_impl && !note.has_reflection() && let Some((sampler, texture)) = models.get_reflection(&output_device) {
                    note.set_reflection(&sampler, &texture);
                }

                // The glow textures (the arrow uses the same shader).

                let glow = if index == 3 { NoteGlow::Circle } else { NoteGlow::Arrow };
                if let InstShaderImplType::NoteGlow(note_glow) = inst_sh_impl && !note_glow.has_texture() && let Some((sampler, texture)) = models.get_note_glow(glow, &output_device) {
                    note_glow.set_texture(&sampler, &texture);
                }
            }
        }

        Cube::new(self, handle)
    }
}

pub struct Cube {
    param: CubeParam,
    handle: ModelHandle,
    glows: bool,
    inner: RefCell<Inner>,
}

struct Inner {
    mode: CubeMode,
    scale: f32,
    hide_body: bool, // Ghost notes (Beat Saber: DisappearingArrowControllerBase._hideMesh).
    arrow_transparency: f32, // 1: visible, 0: gone (Beat Saber: SetArrowTransparency).
    pos: Vector3<f32>,
    pos_l: Vector3<f32>,
    pos_r: Vector3<f32>,
    rot: Quaternion<f32>,
    rot_l: Quaternion<f32>,
    rot_r: Quaternion<f32>,
}

// CubeMode variants don't encapsulate any mode specific data, since
// it is easier to implement logic this way.
// TODO: maybe create an additional model for sliced (half)cubes and simplify this code?
enum CubeMode {
    Single,
    Sliced,
}

impl Cube {
    fn new(param: CubeParam, handle: ModelHandle) -> Self {
        let glows = param.has_glows();

        Self {
            param,
            handle,
            glows,
            inner: RefCell::new(Inner {
                mode: CubeMode::Single,
                scale: 1.0,
                hide_body: false,
                arrow_transparency: 1.0,
                pos: Vector3::zero(),
                pos_l: Vector3::zero(),
                pos_r: Vector3::zero(),
                rot: Quaternion::one(),
                rot_l: Quaternion::one(),
                rot_r: Quaternion::one(),
            }),
        }
    }

    pub fn sliced(&self) {
        let mut inner = self.inner.borrow_mut();
        assert!(matches!(inner.mode, CubeMode::Single));

        inner.mode = CubeMode::Sliced;

        // Symbols are not visible in sliced mode.

        self.handle.set_visible(2, false);
        self.handle.set_visible(3, false);

        if self.glows {
            self.handle.set_visible(4, false);
        }
    }

    pub fn set_visible(&self, visible: bool) {
        let inner = self.inner.borrow();
        assert!(matches!(inner.mode, CubeMode::Single));
        
        let arrow = visible && matches!(self.param.symbol, CubeSymbol::Arrow);

        self.handle.set_visible(0, visible && !inner.hide_body);
        self.handle.set_visible(1, visible && !inner.hide_body);
        self.handle.set_visible(2, arrow);
        self.handle.set_visible(3, visible && matches!(self.param.symbol, CubeSymbol::Dot));

        if self.glows {
            self.handle.set_visible(4, arrow);
        }
    }

    // Ghost notes: the body is not drawn (Beat Saber disables the cube mesh renderer). Call it
    // before set_visible.
    pub fn set_hide_body(&self, hide: bool) {
        self.inner.borrow_mut().hide_body = hide;
    }

    // Disappearing arrows and ghost notes: transparency of the arrow and the glows (1 visible,
    // 0 gone). The arrow dissolves (cutout 1 - transparency), the glows fade.
    pub fn set_arrow_transparency(&self, transparency: f32) {
        self.inner.borrow_mut().arrow_transparency = transparency.clamp(0.0, 1.0);
    }

    pub fn set_visible_l(&self, visible: bool) {
        let inner = self.inner.borrow();
        assert!(matches!(inner.mode, CubeMode::Sliced));
        
        self.handle.set_visible(0, visible);
    }

    pub fn set_visible_r(&self, visible: bool) {
        let inner = self.inner.borrow();
        assert!(matches!(inner.mode, CubeMode::Sliced));
        
        self.handle.set_visible(1, visible);
    }

    pub fn set_scale(&self, scale: f32) {
        self.inner.borrow_mut().scale = scale;
    }

    pub fn set_pos(&self, pos: &Vector3<f32>) {
        let mut inner = self.inner.borrow_mut();
        assert!(matches!(inner.mode, CubeMode::Single));

        inner.pos = *pos;
    }

    pub fn set_pos_l(&self, pos: &Vector3<f32>) {
        let mut inner = self.inner.borrow_mut();
        assert!(matches!(inner.mode, CubeMode::Sliced));

        inner.pos_l = *pos;
    }

    pub fn set_pos_r(&self, pos: &Vector3<f32>) {
        let mut inner = self.inner.borrow_mut();
        assert!(matches!(inner.mode, CubeMode::Sliced));

        inner.pos_r = *pos;
    }

    pub fn set_rot(&self, rot: &Quaternion<f32>) {
        let mut inner = self.inner.borrow_mut();
        assert!(matches!(inner.mode, CubeMode::Single));

        inner.rot = *rot;
    }

    pub fn set_rot_l(&self, rot: &Quaternion<f32>) {
        let mut inner = self.inner.borrow_mut();
        assert!(matches!(inner.mode, CubeMode::Sliced));

        inner.rot_l = *rot;
    }

    pub fn set_rot_r(&self, rot: &Quaternion<f32>) {
        let mut inner = self.inner.borrow_mut();
        assert!(matches!(inner.mode, CubeMode::Sliced));

        inner.rot_r = *rot;
    }
}

impl Cube {
    fn get_transform(&self, inst_index: u16) -> (Vector3<f32>, Vector3<f32>, Quaternion<f32>) {
        let inner = self.inner.borrow();

        let (pos, rot) = match inner.mode {
            CubeMode::Single => (inner.pos, inner.rot),
            CubeMode::Sliced => match inst_index {
                0 => (inner.pos_l, inner.rot_l),
                1 => (inner.pos_r, inner.rot_r),
                _ => panic!("Mode is Sliced"),
            }
        };

        (Vector3::new(inner.scale, inner.scale, inner.scale), pos, rot)
    }
}

impl Model for Cube {
    fn fill_note_glow(&self, inst_index: u16) -> InstNoteGlowBuf {
        let (color, mode) = match inst_index {
            2 => (&self.param.symbol_color, NOTEGLOW_MODE_ARROW),
            3 => (&self.param.body_color, NOTEGLOW_MODE_DOT),
            4 => (&self.param.body_color, NOTEGLOW_MODE_ARROW_GLOW),
            _ => panic!("Unknown inst_index"),
        };

        // The cutout (1 - transparency) is added to the mode (see pn_noteglow.wgsl).
        let cutout = 1.0 - self.inner.borrow().arrow_transparency;
        let mode = mode + cutout * NOTEGLOW_CUTOUT_SCALE;

        let (scale, pos, rot) = self.get_transform(inst_index);
        InstNoteGlowBuf::fill(color, mode, &scale, &rot, &pos)
    }

    fn fill_note(&self, inst_index: u16) -> InstNoteBuf {
        assert!(inst_index < 2);

        let (scale, pos, rot) = self.get_transform(inst_index);
        InstNoteBuf::fill(&self.param.body_color, &NOTE_MATERIAL, &scale, &rot, &pos)
    }

    fn fill_phong_color(&self, inst_index: u16) -> InstPhongColorBuf {
        let (color, phong_param) = match inst_index {
            0 | 1 => (&self.param.body_color, &self.param.body_phong_param),
            2 | 3 => (&self.param.symbol_color, &self.param.symbol_phong_param),
            _ => panic!("Unknown inst_index"),
        };

        let inner = self.inner.borrow();

        let (pos, rot) = match inner.mode {
            CubeMode::Single => (inner.pos, inner.rot),
            CubeMode::Sliced => match inst_index {
                0 => (inner.pos_l, inner.rot_l),
                1 => (inner.pos_r, inner.rot_r),
                _ => panic!("Mode is Sliced"),
            }
        };

        InstPhongColorBuf::fill(color, phong_param, &Vector3::new(inner.scale, inner.scale, inner.scale), &rot, &pos)
    }
}
