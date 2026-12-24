use std::cell::RefCell;
use std::rc::Rc;

use cgmath::{One, Quaternion, Vector3, Zero};

use crate::asset::AssetManagerRc;
use crate::output::OutputDeviceRc;
use crate::render::model::{BOMB_MATERIAL, BsModels, Color, InstNoteBuf, InstPhongColorBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, Obj, PhongParam};
use crate::ui::UIManagerRc;

pub struct BombParam {
    color: Color,
    phong_param: PhongParam,
    models_opt: Option<Rc<BsModels>>,
}

impl BombParam {
    pub fn new(color: &Color, phong_param: &PhongParam) -> Self {
        Self {
            color: *color,
            phong_param: *phong_param,
            models_opt: None,
        }
    }

    // Use the imported Beat Saber bomb model, if available.
    pub fn with_models(mut self, models_opt: Option<Rc<BsModels>>) -> Self {
        self.models_opt = models_opt;
        self
    }
}

impl ModelFactory for BombParam {
    type Model = Bomb;

    fn get_mesh(asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        // Mesh is unit (1m) sized and the object center is at the origin.

        Obj::open(asset_mgr, output_device, "bomb", &[
            ("bomb", &InstShaderType::PhongColor), // 0
        ])
    }

    fn get_mesh_dyn(&self, asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        // With the reflection of Beat Saber, the bomb is shaded like Beat Saber's bombs.

        if let Some(models) = &self.models_opt && let Some(mesh) = models.create_mesh(output_device.clone(), &[
            ("bomb", if models.has_reflection() { InstShaderType::Note } else { InstShaderType::PhongColor }), // 0
        ]) {
            return mesh;
        }

        Self::get_mesh(asset_mgr, output_device)
    }

    fn create(self, handle: ModelHandle, output_device: OutputDeviceRc, inst_sh_impls: &mut [InstShaderImplType], _ui_manager: UIManagerRc) -> Self::Model {
        if let Some(models) = &self.models_opt {
            for inst_sh_impl in inst_sh_impls.iter_mut() {
                if let InstShaderImplType::Note(note) = inst_sh_impl && !note.has_reflection() && let Some((sampler, texture)) = models.get_reflection(&output_device) {
                    note.set_reflection(&sampler, &texture);
                }
            }
        }

        Bomb::new(self, handle)
    }
}

pub struct Bomb {
    param: BombParam,
    handle: ModelHandle,
    inner: RefCell<Inner>,
}

struct Inner {
    scale: f32,
    pos: Vector3<f32>,
    cutout: f32,
}

impl Bomb {
    fn new(param: BombParam, handle: ModelHandle) -> Self {
        Self {
            param,
            handle,
            inner: RefCell::new(Inner {
                scale: 1.0,
                pos: Vector3::zero(),
                cutout: 0.0,
            }),
        }
    }

    pub fn set_visible(&self, visible: bool) {
        self.handle.set_visible(0, visible);
    }

    pub fn set_scale(&self, scale: f32) {
        self.inner.borrow_mut().scale = scale;
    }

    pub fn set_pos(&self, pos: &Vector3<f32>) {
        self.inner.borrow_mut().pos = *pos;
    }

    // Dissolve when the level failed (Beat Saber: CutoutEffect, 0: none, 1: dissolved). Only with
    // the imported model (note shader).
    pub fn set_cutout(&self, cutout: f32) {
        self.inner.borrow_mut().cutout = cutout;
    }
}

// Beat Saber: BombNoteHD->_SimpleColor (0.251 in gamma space).
pub const BOMB_NOTE_COLOR: Color = Color([0.0513, 0.0513, 0.0513]);

impl Model for Bomb {
    fn in_floor_mirror(&self) -> bool {
        true
    }

    fn fill_note(&self, inst_index: u16) -> InstNoteBuf {
        assert!(inst_index == 0);

        let inner = self.inner.borrow();
        InstNoteBuf::fill(&BOMB_NOTE_COLOR, &BOMB_MATERIAL, &Vector3::new(inner.scale, inner.scale, inner.scale), &Quaternion::one(), &inner.pos).with_cutout(inner.cutout)
    }

    fn fill_phong_color(&self, inst_index: u16) -> InstPhongColorBuf {
        assert!(inst_index == 0);

        let inner = self.inner.borrow();
        InstPhongColorBuf::fill(&self.param.color, &self.param.phong_param, &Vector3::new(inner.scale, inner.scale, inner.scale), &Quaternion::one(), &inner.pos)
    }
}
