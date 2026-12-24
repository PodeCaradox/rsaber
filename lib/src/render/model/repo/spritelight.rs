// Sprite of the player platform lit by a light, e.g. the feet icon (Beat Saber: SpriteRenderer
// with the material NoGlowNoFogSprite, Custom/CustomParticles MAIN_TEXTURE SQUARE_ALPHA
// VERTEX_COLOR, and SpriteLightWithId).
//
// Beat Saber's shader: a = (vertex alpha * _Color.a * _AlphaMultiplier * texture alpha)^2,
// rgb = _Color * vertex color * a. Drawn with the premultiplied alpha blending of the custom
// sabers (see pn_customsaber.wgsl, mask texture mode): the texture is squared when it is
// uploaded and the alpha of the color is squared, so a = (alpha * texture)^2.
//
// The sprites of the menu logo (material AfterGeometrySprite: blend One One, _WHITEBOOSTTYPE_ALWAYS)
// are added to the frame: rgb = color * a + a^2 * _BaseColorBoost - threshold (clamped), see the
// additive mode of pn_customsaber.wgsl.

use std::cell::RefCell;
use std::rc::Rc;

use cgmath::{One, Quaternion, Rotation, Vector3, Zero};
use wgpu::BufferUsages;
use wgpu::util::BufferInitDescriptor;

use crate::asset::AssetManagerRc;
use crate::output::OutputDeviceRc;
use crate::render::model::{InstCustomSaberBuf, InstShaderImplType, InstShaderType, Mesh, Model, ModelFactory, ModelHandle, ModelRegistry, Submesh, TexData, VertexPosNormalExt, VertexShaderType, get_default_primitive_state};
use crate::ui::UIManagerRc;

// Number of different sprite textures per environment. Models are grouped by type (one mesh and
// one texture per type), so every texture gets its own slot; the quad is a unit quad, the size
// and the pivot of each sprite are applied per instance.
pub const SPRITE_LIGHT_SLOTS: usize = 8;

pub struct SpriteLightParam<const SLOT: usize> {
    texture: TexData, // Alpha (R8), not squared yet.
}

// Unit quad in the local xz plane from (0, 0) to (1, 1). Unity's texture rows start at the
// bottom, so v goes up like Unity's uv.
fn unit_quad() -> [VertexPosNormalExt; 4] {
    let v = |x: f32, z: f32| VertexPosNormalExt { pos: [x, 0.0, z], normal: [0.0, -1.0, 0.0], uv0: [x, z], uv1: [x, z], color: [255; 4] };

    [v(0.0, 0.0), v(1.0, 0.0), v(1.0, 1.0), v(0.0, 1.0)]
}

// Local offset of the unit quad's origin, so that the pivot of a sprite of the given size is at
// the sprite's position.
fn pivot_offset(size: [f32; 2], pivot: [f32; 2]) -> Vector3<f32> {
    Vector3::new(-pivot[0] * size[0], 0.0, -pivot[1] * size[1])
}

// Bounding sphere (for the view frustum culling) of a quad in the local xz plane. size: its size,
// center: of the quad, relative to pos in the space of the rotation.
pub fn quad_bounds(size: [f32; 2], center: Vector3<f32>, rot: &Quaternion<f32>, pos: &Vector3<f32>) -> (Vector3<f32>, f32) {
    (*pos + rot.rotate_vector(center), (size[0] * size[0] + size[1] * size[1]).sqrt() * 0.5)
}

// Sprites and particles without alpha don't change the frame: premultiplied blending adds
// nothing, the additive mode only its white boost, which starts above the threshold.
pub fn draws_nothing(alpha: f32, additive: bool, boost: [f32; 2]) -> bool {
    alpha <= 0.0 && (!additive || boost[1] >= 0.0)
}

// The texture alpha squared (SQUARE_ALPHA), on every mip level.
pub fn square_texture(texture: &TexData) -> TexData {
    TexData {
        width: texture.width,
        height: texture.height,
        mip_count: texture.mip_count,
        data: texture.data.iter().map(|&v| {
            let a = v as f32 / 255.0;
            (a * a * 255.0).round() as u8
        }).collect(),
    }
}

impl<const SLOT: usize> ModelFactory for SpriteLightParam<SLOT> {
    type Model = SpriteLight<SLOT>;

    fn get_mesh(_asset_mgr: AssetManagerRc, output_device: OutputDeviceRc) -> Mesh {
        let vertexes = unit_quad();
        let indexes: [u16; 6] = [0, 1, 2, 0, 2, 3];

        let mut primitive_state = get_default_primitive_state();
        primitive_state.cull_mode = None;
        let submesh = Submesh::new(0, indexes.len() as u32, 0, primitive_state, InstShaderType::CustomSaberBlend);

        let vertex_buf = output_device.create_buffer_init(&BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&vertexes),
            usage: BufferUsages::VERTEX,
        });

        let index_buf = output_device.create_buffer_init(&BufferInitDescriptor {
            label: None,
            contents: bytemuck::cast_slice(&indexes),
            usage: BufferUsages::INDEX,
        });

        Mesh::new(vertex_buf, index_buf, VertexShaderType::PosNormalExt, Box::from([submesh]))
    }

    fn create(self, handle: ModelHandle, output_device: OutputDeviceRc, inst_sh_impls: &mut [InstShaderImplType], _ui_manager: UIManagerRc) -> Self::Model {
        if let InstShaderImplType::Texture(texture) = &mut inst_sh_impls[0] && !texture.has_texture() {
            let (sampler, view) = square_texture(&self.texture).upload(&output_device);
            texture.set_texture(&sampler, &view);
        }

        SpriteLight {
            handle,
            inner: RefCell::new(Inner {
                color: [1.0; 4],
                additive: false,
                boost: [0.0, 0.0],
                size: [1.0, 1.0],
                pivot: [0.5, 0.5],
                rot: Quaternion::one(),
                pos: Vector3::zero(),
            }),
        }
    }
}

pub struct SpriteLight<const SLOT: usize> {
    handle: ModelHandle,
    inner: RefCell<Inner>,
}

struct Inner {
    color: [f32; 4], // rgb (linear), alpha (not squared)
    additive: bool, // Blend One One with the white boost
    boost: [f32; 2], // _BaseColorBoost, threshold
    size: [f32; 2], // [m], local xz plane (Unity: xy)
    pivot: [f32; 2], // 0..1
    rot: Quaternion<f32>,
    pos: Vector3<f32>,
}

// A sprite, independent of its texture slot.
pub trait SpriteLightDyn {
    fn set_visible(&self, visible: bool);
    // Color of the sprite renderer: rgb (linear), alpha (the vertex alpha of Beat Saber).
    fn set_color(&self, color: [f32; 4]);
    // Added to the frame with the white boost (_BaseColorBoost, threshold), otherwise premultiplied.
    fn set_blend(&self, additive: bool, boost: [f32; 2]);
    fn set_transform(&self, rot: &Quaternion<f32>, pos: &Vector3<f32>);
}

impl<const SLOT: usize> SpriteLightDyn for SpriteLight<SLOT> {
    fn set_visible(&self, visible: bool) {
        if self.handle.get_visible(0) != visible {
            self.handle.set_visible(0, visible);
        }
    }

    fn set_color(&self, color: [f32; 4]) {
        self.inner.borrow_mut().color = color;
    }

    fn set_blend(&self, additive: bool, boost: [f32; 2]) {
        let mut inner = self.inner.borrow_mut();
        inner.additive = additive;
        inner.boost = boost;
    }

    fn set_transform(&self, rot: &Quaternion<f32>, pos: &Vector3<f32>) {
        let mut inner = self.inner.borrow_mut();
        inner.rot = *rot;
        inner.pos = *pos;
    }
}

impl<const SLOT: usize> Model for SpriteLight<SLOT> {
    fn get_pos(&self, inst_index: u16) -> Vector3<f32> {
        assert!(inst_index == 0);
        self.inner.borrow().pos
    }

    fn get_bounds(&self, inst_index: u16) -> Option<(Vector3<f32>, f32)> {
        assert!(inst_index == 0);
        let inner = self.inner.borrow();
        let center = Vector3::new((0.5 - inner.pivot[0]) * inner.size[0], 0.0, (0.5 - inner.pivot[1]) * inner.size[1]);
        Some(quad_bounds(inner.size, center, &inner.rot, &inner.pos))
    }

    fn draws_nothing(&self, inst_index: u16) -> bool {
        assert!(inst_index == 0);
        let inner = self.inner.borrow();
        draws_nothing(inner.color[3], inner.additive, inner.boost)
    }

    fn fill_custom_saber(&self, inst_index: u16) -> InstCustomSaberBuf {
        assert!(inst_index == 0);
        let inner = self.inner.borrow();
        let c = inner.color;
        let a = c[3].clamp(0.0, 1.0);

        // Not lit, no matcap, mask texture, not opaque; additive: the white boost in x, y and mode 2.
        let params = if inner.additive { [inner.boost[0], inner.boost[1], 2.0, 0.0] } else { [0.0, 0.0, 1.0, 0.0] };
        let scale = Vector3::new(inner.size[0], 1.0, inner.size[1]);
        let pos = inner.pos + inner.rot.rotate_vector(pivot_offset(inner.size, inner.pivot));
        InstCustomSaberBuf::fill_scaled([c[0], c[1], c[2], a * a], params, [1.0, 1.0, 0.0, 0.0], &scale, &inner.rot, &pos)
    }
}

// A sprite with the texture of the given slot (0..SPRITE_LIGHT_SLOTS), None for other slots. All
// sprites of a slot must use the same texture (the first one uploads it).
pub fn create_sprite_light(model_reg: &mut ModelRegistry, slot: usize, texture: TexData, size: [f32; 2], pivot: [f32; 2]) -> Option<Rc<dyn SpriteLightDyn>> {
    fn make<const SLOT: usize>(model_reg: &mut ModelRegistry, texture: TexData, size: [f32; 2], pivot: [f32; 2]) -> Rc<dyn SpriteLightDyn> {
        let model = model_reg.create(SpriteLightParam::<SLOT> { texture });
        {
            let mut inner = model.inner.borrow_mut();
            inner.size = size;
            inner.pivot = pivot;
        }
        model
    }

    Some(match slot {
        0 => make::<0>(model_reg, texture, size, pivot),
        1 => make::<1>(model_reg, texture, size, pivot),
        2 => make::<2>(model_reg, texture, size, pivot),
        3 => make::<3>(model_reg, texture, size, pivot),
        4 => make::<4>(model_reg, texture, size, pivot),
        5 => make::<5>(model_reg, texture, size, pivot),
        6 => make::<6>(model_reg, texture, size, pivot),
        7 => make::<7>(model_reg, texture, size, pivot),
        _ => return None,
    })
}

// Slot of each sprite: sprites with the same texture file share a slot; None when there are more
// different textures than slots.
pub fn sprite_light_slots<'a>(textures: impl IntoIterator<Item = &'a str>) -> Vec<Option<usize>> {
    let mut names: Vec<&str> = Vec::new();
    textures.into_iter().map(|name| {
        let slot = names.iter().position(|n| *n == name).unwrap_or_else(|| {
            names.push(name);
            names.len() - 1
        });
        Some(slot).filter(|slot| *slot < SPRITE_LIGHT_SLOTS)
    }).collect()
}

#[cfg(test)]
mod tests {
    use cgmath::{InnerSpace, Rotation3};

    use super::*;

    #[test]
    fn quad_around_pivot() {
        // A 2 x 1 sprite with the pivot at the bottom middle: the unit quad is moved by -1 in x.
        let q = unit_quad();
        let off = pivot_offset([2.0, 1.0], [0.5, 0.0]);
        let corner = |i: usize| [q[i].pos[0] * 2.0 + off.x, q[i].pos[2] * 1.0 + off.z];
        assert_eq!(corner(0), [-1.0, 0.0]);
        assert_eq!(corner(2), [1.0, 1.0]);
        assert_eq!(q[2].uv0, [1.0, 1.0]);
    }

    #[test]
    fn bounds_of_a_quad() {
        // 6 x 8 m, turned by 90 degrees around x: local z is -y.
        let rot = Quaternion::from_angle_x(cgmath::Deg(90.0));
        let (center, radius) = quad_bounds([6.0, 8.0], Vector3::new(0.0, 0.0, 4.0), &rot, &Vector3::new(1.0, 2.0, 3.0));
        assert!((center - Vector3::new(1.0, -2.0, 3.0)).magnitude() < 1.0e-5);
        assert!((radius - 5.0).abs() < 1.0e-6);
    }

    #[test]
    fn nothing_drawn_without_alpha() {
        assert!(draws_nothing(0.0, false, [0.0, 0.0]));
        assert!(draws_nothing(0.0, true, [1.0, 0.1]));
        assert!(!draws_nothing(0.01, true, [1.0, 0.1]));
        // A negative threshold would brighten the frame without alpha.
        assert!(!draws_nothing(0.0, true, [1.0, -0.1]));
    }

    #[test]
    fn slots_by_texture() {
        let slots = sprite_light_slots(["a.tex", "b.tex", "a.tex", "c.tex"]);
        assert_eq!(slots, vec![Some(0), Some(1), Some(0), Some(2)]);
        let many: Vec<String> = (0..10).map(|i| format!("{i}.tex")).collect();
        let slots = sprite_light_slots(many.iter().map(|s| s.as_str()));
        assert_eq!(slots[7], Some(7));
        assert_eq!(slots[8], None);
    }

    #[test]
    fn squared_alpha() {
        let t = TexData { width: 2, height: 1, mip_count: 1, data: vec![255, 128] };
        assert_eq!(square_texture(&t).data, vec![255, 64]);
    }
}
