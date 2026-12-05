// Debris of the bomb explosion like in Beat Saber (BombExplosionEffect, mesh particles with the
// mesh BombDebris and the material of the bombs), shaded like the bombs (see pn_note.wgsl).

use std::cell::RefCell;
use std::rc::Rc;

use cgmath::{One, Quaternion, Vector3, Zero};

use crate::asset::AssetManagerRc;
use crate::output::OutputDeviceRc;
use crate::render::model::{BOMB_MATERIAL, BOMB_NOTE_COLOR, BsModels, InstNoteBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle};
use crate::ui::UIManagerRc;

pub struct BombDebrisParam {
    models: Rc<BsModels>,
}

impl BombDebrisParam {
    // None, if the imported models don't have the debris and the reflection.
    pub fn new(models: &Rc<BsModels>) -> Option<Self> {
        (models.has_reflection() && models.has("bomb_debris")).then(|| Self {
            models: Rc::clone(models),
        })
    }
}

impl ModelFactory for BombDebrisParam {
    type Model = BombDebris;

    fn get_mesh(_asset_mgr: AssetManagerRc, _output_device: OutputDeviceRc) -> Mesh {
        panic!("BombDebris needs the imported models, see get_mesh_dyn()");
    }

    fn get_mesh_dyn(&self, _asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        self.models.create_mesh(output_device, &[
            ("bomb_debris", InstShaderType::Note), // 0
        ]).expect("Bomb debris is missing")
    }

    fn create(self, handle: ModelHandle, output_device: OutputDeviceRc, inst_sh_impls: &mut [InstShaderImplType], _ui_manager: UIManagerRc) -> Self::Model {
        for inst_sh_impl in inst_sh_impls.iter_mut() {
            if let InstShaderImplType::Note(note) = inst_sh_impl && !note.has_reflection() && let Some((sampler, texture)) = self.models.get_reflection(&output_device) {
                note.set_reflection(&sampler, &texture);
            }
        }

        BombDebris {
            handle,
            inner: RefCell::new(Inner {
                scale: 1.0,
                rot: Quaternion::one(),
                pos: Vector3::zero(),
            }),
        }
    }
}

pub struct BombDebris {
    handle: ModelHandle,
    inner: RefCell<Inner>,
}

struct Inner {
    scale: f32,
    rot: Quaternion<f32>,
    pos: Vector3<f32>,
}

impl BombDebris {
    pub fn set_visible(&self, visible: bool) {
        if self.handle.get_visible(0) != visible {
            self.handle.set_visible(0, visible);
        }
    }

    pub fn set_transform(&self, scale: f32, rot: &Quaternion<f32>, pos: &Vector3<f32>) {
        let mut inner = self.inner.borrow_mut();
        inner.scale = scale;
        inner.rot = *rot;
        inner.pos = *pos;
    }
}

impl Model for BombDebris {
    fn fill_note(&self, inst_index: u16) -> InstNoteBuf {
        assert!(inst_index == 0);

        let inner = self.inner.borrow();
        InstNoteBuf::fill(&BOMB_NOTE_COLOR, &BOMB_MATERIAL, &Vector3::new(inner.scale, inner.scale, inner.scale), &inner.rot, &inner.pos)
    }
}
