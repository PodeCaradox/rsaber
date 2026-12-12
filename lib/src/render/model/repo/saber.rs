use std::cell::RefCell;
use std::rc::Rc;

use cgmath::{One, Quaternion, Vector3, Zero};

use crate::asset::AssetManagerRc;
use crate::output::OutputDeviceRc;
use crate::render::model::{BsModels, Color, CustomSaber, InstSaberBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, Obj, SABER_MODE_BLADE, SABER_MODE_EDGES, SABER_MODE_HANDLE};
use crate::ui::UIManagerRc;

pub const SABER_DIR: Vector3<f32> = Vector3::new(0.0, 0.0, 1.0); // Saber direction in case of neutral/identity rotation, including saber length.

// Beat Saber: SetSaberGlowColor of the handle, _Color = saber color * 0.50196 (rgb).
const HANDLE_TINT: f32 = 0.50196;

pub enum SaberVisibility {
    Hidden,
    Handle,
    HandleRay,
}

// Color conversions like Unity's Color.linear and Color.gamma (sRGB).

pub fn srgb_to_linear(value: f32) -> f32 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

pub fn linear_to_srgb(value: f32) -> f32 {
    if value <= 0.0031308 {
        value * 12.92
    } else {
        1.055 * value.max(0.0).powf(1.0 / 2.4) - 0.055
    }
}

pub struct SaberParam {
    color: Color, // Linear
    models_opt: Option<Rc<BsModels>>,
}

impl SaberParam {
    pub fn new(color: &Color) -> Self {
        Self {
            color: *color,
            models_opt: None,
        }
    }

    // Use the imported Beat Saber saber model, if available.
    pub fn with_models(mut self, models_opt: Option<Rc<BsModels>>) -> Self {
        self.models_opt = models_opt;
        self
    }
}

impl ModelFactory for SaberParam {
    type Model = Saber;

    fn get_mesh(asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        Obj::open(asset_mgr, output_device, "saber", &[
            ("handle", &InstShaderType::Saber), // 0
            ("ray", &InstShaderType::Saber), // 1
        ])
    }

    fn get_mesh_dyn(&self, asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        if let Some(models) = &self.models_opt {
            // Beat Saber: handle, blade and glowing edges.

            if let Some(mesh) = models.create_mesh(output_device.clone(), &[
                ("saber_handle", InstShaderType::Saber), // 0
                ("saber_blade", InstShaderType::Saber), // 1
                ("saber_edges", InstShaderType::Saber), // 2
            ]) {
                return mesh;
            }

            // Older import: blade and edges in one mesh.

            if let Some(mesh) = models.create_mesh(output_device.clone(), &[
                ("saber_handle", InstShaderType::Saber), // 0
                ("saber_ray", InstShaderType::Saber), // 1
            ]) {
                return mesh;
            }
        }

        Self::get_mesh(asset_mgr, output_device)
    }

    fn create(self, handle: ModelHandle, _output_device: OutputDeviceRc, inst_sh_impls: &mut [InstShaderImplType], _ui_manager: UIManagerRc) -> Self::Model {
        let submesh_count = inst_sh_impls.len() as u16;
        Saber::new(self, handle, submesh_count)
    }
}

pub struct Saber {
    handle: ModelHandle,
    submesh_count: u16,
    custom_opt: RefCell<Option<Rc<CustomSaber>>>, // Drawn instead of the blade and handle in the game.
    color: Color, // Saber color (linear)
    handle_color: Color, // Beat Saber: (saber color * 0.50196).linear
    inner: RefCell<Inner>,
}

struct Inner {
    pos: Vector3<f32>,
    rot: Quaternion<f32>,
}

impl Saber {
    fn new(param: SaberParam, handle: ModelHandle, submesh_count: u16) -> Self {
        let tint = |value: f32| srgb_to_linear(linear_to_srgb(value) * HANDLE_TINT);
        let color = param.color;

        Self {
            handle,
            submesh_count,
            custom_opt: RefCell::new(None),
            color,
            handle_color: Color([tint(color.0[0]), tint(color.0[1]), tint(color.0[2])]),
            inner: RefCell::new(Inner {
                pos: Vector3::zero(),
                rot: Quaternion::one(),
            }),
        }
    }

    // Custom saber (imported .saber): shown instead of this saber, if the ray is visible.
    pub fn set_custom(&self, custom: Rc<CustomSaber>) {
        custom.set_visible(false);
        self.custom_opt.replace(Some(custom));
    }

    pub fn has_custom(&self) -> bool {
        self.custom_opt.borrow().is_some()
    }

    pub fn set_visible(&self, visibility: SaberVisibility) {
        let (mut handle, mut ray) = match visibility {
            SaberVisibility::Hidden => (false, false),
            SaberVisibility::Handle => (true, false),
            SaberVisibility::HandleRay => (true, true),
        };

        if let Some(custom) = &*self.custom_opt.borrow() {
            custom.set_visible(ray);

            if ray {
                (handle, ray) = (false, false);
            }
        }

        self.handle.set_visible(0, handle);

        for inst_index in 1..self.submesh_count {
            self.handle.set_visible(inst_index, ray);
        }
    }

    pub fn set_pos(&self, pos: &Vector3<f32>) {
        self.inner.borrow_mut().pos = *pos;
        self.update_custom();
    }

    pub fn set_rot(&self, rot: &Quaternion<f32>) {
        self.inner.borrow_mut().rot = *rot;
        self.update_custom();
    }

    fn update_custom(&self) {
        if let Some(custom) = &*self.custom_opt.borrow() {
            let inner = self.inner.borrow();
            custom.set_pose(&inner.pos, &inner.rot);
        }
    }
}

impl Model for Saber {
    fn fill_saber(&self, inst_index: u16) -> InstSaberBuf {
        let (color, color2, mode) = match inst_index {
            0 => (&self.handle_color, &self.color, SABER_MODE_HANDLE), // Color lerped to the rim color.
            1 => (&self.color, &self.color, SABER_MODE_BLADE), // Also the ray of older imports and the rsaber model.
            2 => (&self.color, &self.color, SABER_MODE_EDGES),
            _ => panic!("Unknown inst_index"),
        };

        let inner = self.inner.borrow();
        InstSaberBuf::fill(color, color2, mode, &Vector3::new(1.0, 1.0, 1.0), &inner.rot, &inner.pos)
    }
}
