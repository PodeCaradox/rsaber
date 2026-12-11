// Baked glow of the light tubes of the environment, like Beat Saber without bloom
// post-processing (TubeBloomPrePassLight._dynamic3SliceSprite: Custom/Parametric3SliceSprite with
// the keywords of its material: ALPHA_WIDTH_SCALE, SQUARE_ALPHA, ENABLE_Y_AXIS_BILLBOARD,
// _WHITEBOOSTTYPE_*, ENABLE_FOG, ENABLE_HEIGHT_FOG): a sprite along the tube with caps at both
// ends, its width changes from the start to the end, added to the frame.
//
// The mesh (Beat Saber: Parametric3SliceSpriteController.CreateMesh): pos.x = -1/1 (side),
// pos.y = 0/1 (start/end of the middle part), pos.z = texture v (0, 0.25 start cap, 0.75, 1 end cap).
// The axis of the sprite is the local z axis.

#COMMON#

// Input

#UNI#

@group(1) @binding(0) var glow_smp: sampler;
@group(1) @binding(1) var glow_tex: texture_2d<f32>;

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>,
    // Per-instance
    @location(6) color: vec4<f32>, // _Color: rgb (linear), alpha (times alphaMultiplier, at least minAlpha)
    @location(7) size: vec4<f32>, // _SizeParams: half width, length, center, length of the caps
    @location(8) shape: vec4<f32>, // _StartWidth, _EndWidth, _AlphaStart, _AlphaEnd
    @location(9) param: vec4<f32>, // _CapUVSize, texture v offset, texture v scale, flags (see FLAG_*)
    @location(10) fog: vec4<f32>, // _FogStartOffset, _FogScale, _FogHeightScale, _FogHeightOffset
    @location(11) trim: vec2<f32>, // Part of the start, end cap which is not drawn (texture zero there)
    @location(14) model_rot: vec4<f32>,
    @location(15) model_pos: vec3<f32>, // Origin of the sprite (its center is at size.z of the length)
}

// Implementation

const FLAG_ALPHA_WIDTH: u32 = 1u; // ALPHA_WIDTH_SCALE
const FLAG_SQUARE_ALPHA: u32 = 2u; // SQUARE_ALPHA
const FLAG_BILLBOARD: u32 = 4u; // ENABLE_Y_AXIS_BILLBOARD
const FLAG_WHITE_BOOST: u32 = 8u; // _WHITEBOOSTTYPE_ALWAYS (and _MAINEFFECT without post-processing)

const BASE_COLOR_BOOST: f32 = 1.05; // NoPostProcessMainEffectSO: _BaseColorBoost
const BASE_COLOR_BOOST_THRESHOLD: f32 = 0.0; // _BaseColorBoostThreshold

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uvw: vec3<f32>, // u times the width of the row, v, width of the row
    @location(1) alpha: f32, // _AlphaStart or _AlphaEnd
    @location(2) world_pos: vec3<f32>,
    @location(3) @interpolate(flat) color: vec4<f32>,
    @location(4) @interpolate(flat) param: vec4<f32>,
    @location(5) @interpolate(flat) fog: vec4<f32>,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let size = in.size;
    let flags = u32(in.param.w);
    let v_in = in.pos.z;

    // Width of the row: start, end, the caps extrapolated (at least 1 % of the width).

    let width_start = in.shape.x;
    let width_end = in.shape.y;
    let cap_end = max(width_start + (width_end - width_start) * 1.3333, width_end * 0.01);
    let cap_start = max(width_end + (width_start - width_end) * 1.3333, width_start * 0.01);

    var w = cap_start;
    if v_in > 0.9 {
        w = cap_end;
    } else if v_in > 0.5 {
        w = width_end;
    } else if v_in > 0.1 {
        w = width_start;
    }

    // Performance (overdraw): the outer part of a cap, where the texture is zero (in the mip
    // levels used for sprites larger than a few pixels), is not drawn. The end vertexes move
    // towards the middle part, the width, the texture v and the position are linear along the
    // cap, so the rest of the sprite is unchanged.

    let end = abs(v_in - 0.5) >= 0.49;
    var trim = 0.0;
    if end {
        trim = clamp(select(in.trim.x, in.trim.y, v_in > 0.5), 0.0, 1.0);
        w = mix(w, select(width_start, width_end, v_in > 0.5), trim);
    }

    var x = in.pos.x * size.x * w;

    // Narrower when the glow fades out.

    if (flags & FLAG_ALPHA_WIDTH) != 0u {
        let a = clamp(max(in.shape.z, in.shape.w) * in.color.a, 0.0, 1.0);
        let f = select(0.0, clamp((a - 0.02) / a, 0.0, 1.0), a > 0.0);
        x *= f * f * (3.0 - 2.0 * f);
    }

    // Along the axis, the caps are beyond the ends of the middle part.

    var along = (in.pos.y - size.z) * size.y;
    var v = v_in;

    if end {
        along += (in.pos.y - 0.5) * size.w * (1.0 - trim);
        v = mix(v_in, select(in.param.x, 1.0 - in.param.x, v_in > 0.5), trim);
    } else {
        v += sign(v_in - 0.5) * (0.25 - in.param.x);
    }

    // Turned around the axis towards the eye (billboard) or in the local x z plane.

    var local = vec3<f32>(x, 0.0, along);

    if (flags & FLAG_BILLBOARD) != 0u {
        let eye = view_cam_pos(#VIEW_INDEX_VAL#);
        let q = vec4<f32>(-in.model_rot.xyz, in.model_rot.w);
        let to_eye = apply_rot(eye - in.model_pos, q);
        let len = length(to_eye.xy);
        let dir = select(vec2<f32>(0.0, -1.0), to_eye.xy / len, len > 1.0e-6);
        local = vec3<f32>(-dir.y * x, dir.x * x, along);
    }

    let world = in.model_pos + apply_rot(local, in.model_rot);

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(world, 1.0);
    out.uvw = vec3<f32>((in.pos.x * 0.5 + 0.5) * w, v, w);
    out.alpha = select(in.shape.z, in.shape.w, in.pos.y > 0.5);
    out.world_pos = world;
    out.color = in.color;
    out.param = in.param;
    out.fog = in.fog;

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let flags = u32(in.param.w);
    let fog = in.fog;

    let alpha = in.alpha * in.alpha * in.alpha * in.color.a;

    // Bloom fog (brighter glows are fogged less) and height fog.

    let y = in.world_pos.z * fog.z + fog.w;
    let hx = clamp((y - (uni.fog_param.z + uni.fog_param.w)) / max(uni.fog_param.w, 0.0001), 0.0, 1.0);
    let h = hx * hx * (3.0 - 2.0 * hx);

    let d = in.world_pos - uni.cam_pos;
    let dist2 = max(dot(d, d) - fog.x, 0.0);
    let t = 1.0 / (1.0 + uni.fog_param.x * max(dist2 * fog.y / max(alpha, 1.0) - uni.fog_param.y, 0.0));
    let visible = 1.0 - (1.0 - h * t) * uni.fog_flags.x;

    var a = visible * alpha;
    if (flags & FLAG_SQUARE_ALPHA) != 0u {
        a *= a;
    }

    // Texture of the glow in the stacked glow textures of the environment.

    let u = in.uvw.x / max(in.uvw.z, 1.0e-6);
    let v = in.param.y + clamp(in.uvw.y, 0.004, 0.996) * in.param.z;
    let tex = textureSample(glow_tex, glow_smp, vec2<f32>(u, v)).r;
    a *= tex * tex;

    var rgb = in.color.rgb * a;

    if (flags & FLAG_WHITE_BOOST) != 0u {
        let wb = a * a;
        rgb = clamp(rgb + vec3<f32>(wb * wb * BASE_COLOR_BOOST - BASE_COLOR_BOOST_THRESHOLD), vec3<f32>(0.0), vec3<f32>(1.0));
    }

    return vec4<f32>(rgb, 0.0);
}
