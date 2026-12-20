// Particle like Beat Saber's Custom/CustomParticles, added to the frame. Two modes (stretch.w):
// - 0, dot: small quad facing the eye with Unity's default particle texture (soft round dot),
//   keywords MAIN_TEXTURE, SQUARE_ALPHA, VERTEX_COLOR.
// - 1, sparkle: stretched billboard of the cut sparkles (material Sparkle: keywords
//   CLOSE_TO_CAMERA_DISAPPEAR, MAIN_TEXTURE, SQUARE_ALPHA, VERTEX_COLOR, _WHITEBOOSTTYPE_ALWAYS;
//   _AlphaMultiplier 3, _BaseColorBoost 1.5, _BaseColorBoostThreshold 0.1, _CloseToCameraOffset
//   0.5, _CloseToCameraFactor 0.5, _Intensity 1, _QuestWhiteboostMultiplier 1, blend SrcAlpha One).
// - 2, burn sparkle: like 1 with the material SaberBurnMarkSparkle (texture Sparkle, no
//   CLOSE_TO_CAMERA_DISAPPEAR, _AlphaMultiplier 1, _BaseColorBoost 1, threshold 0.1).
// The vertex color of 1 and 2 is used as it is (Beat Saber: the particle renderers don't convert
// it to linear, so it holds the sRGB values of the colors).

#COMMON#

// Input

#UNI#

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>, // Corner of the quad (-0.5..0.5).
    // Per-instance
    @location(8) pos_size: vec4<f32>, // dot: center, size; sparkle: tail, width
    @location(9) color: vec4<f32>, // dot: rgb (premultiplied by the intensity), alpha (with multiplier); sparkle: vertex color
    @location(10) stretch: vec4<f32>, // sparkle: vector from the tail to the head, mode
}

// Implementation

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) mode_depth: vec2<f32>,
}

const MODE_SPARKLE: f32 = 1.0;

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    let cam = view_cam_pos(#VIEW_INDEX_VAL#);
    var pos: vec3<f32>;
    var uv: vec2<f32>;

    if in.stretch.w < 0.5 {
        let center = in.pos_size.xyz;
        let to_eye = cam - center;
        let n = to_eye * inverseSqrt(max(dot(to_eye, to_eye), 1e-8));

        var right = cross(vec3<f32>(0.0, 0.0, 1.0), n);
        if dot(right, right) < 1e-6 {
            right = vec3<f32>(1.0, 0.0, 0.0);
        }
        right = normalize(right);
        let up = cross(n, right);

        pos = center + (right * in.pos.x + up * in.pos.y) * in.pos_size.w;
        uv = in.pos.xy * 2.0;
    } else {
        // Unity's stretched billboard: along the velocity, turned around it to face the eye.
        let along = in.pos.y + 0.5; // 0: tail, 1: head
        let axis = in.stretch.xyz;
        let center = in.pos_size.xyz + axis * along;
        var side = cross(axis, cam - center);
        if dot(side, side) < 1e-12 {
            side = cross(axis, vec3<f32>(0.0, 0.0, 1.0));
        }
        side = normalize(side);

        pos = center + side * (in.pos.x * in.pos_size.w);
        uv = vec2<f32>(1.0 - along, in.pos.x + 0.5); // Texture u = 0 at the head.
    }

    var out: VertexOut;
    out.pos = uni.view_m[#VIEW_INDEX_VAL#] * vec4<f32>(pos, 1.0);
    out.uv = uv;
    out.color = in.color;
    out.mode_depth = vec2<f32>(in.stretch.w, out.pos.w); // w: view depth (perspective).

    return out;
}

// Alpha of the texture Sparkle (256x16): along the streak (u, 17 samples) and across (v, 16 rows,
// relative), from the imported game data.
const SPARKLE_U = array<f32, 17>(0.0, 0.827, 0.82, 0.808, 0.78, 0.69, 0.596, 0.51, 0.427, 0.337, 0.267, 0.204, 0.137, 0.086, 0.047, 0.024, 0.0);
const SPARKLE_V = array<f32, 16>(0.039, 0.142, 0.252, 0.41, 0.594, 0.769, 0.904, 0.983, 1.0, 0.959, 0.855, 0.696, 0.509, 0.321, 0.122, 0.0);

fn sparkle_alpha(uv: vec2<f32>) -> f32 {
    var tab_u = SPARKLE_U;
    var tab_v = SPARKLE_V;

    let u = clamp(uv.x, 0.0, 1.0) * 16.0;
    let ui = min(u32(u), 15u);
    let a_u = mix(tab_u[ui], tab_u[ui + 1u], u - f32(ui));

    let v = clamp(uv.y * 16.0 - 0.5, 0.0, 15.0);
    let vi = min(u32(v), 14u);
    let a_v = mix(tab_v[vi], tab_v[vi + 1u], v - f32(vi));

    return a_u * a_v;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    if in.mode_depth.x < 0.5 {
        // Alpha of Unity's Default-Particle texture: soft dot, 0.97 in the center.
        let r2 = dot(in.uv, in.uv);
        let tex_alpha = select(0.0, 0.97 * exp(-5.0 * r2), r2 < 1.0);

        // SQUARE_ALPHA: alpha * saturate(alpha).
        let a = in.color.a * tex_alpha;
        let a2 = a * clamp(a, 0.0, 1.0);

        return vec4<f32>(in.color.rgb * a2, 0.0);
    }

    var a0: f32;
    var boost_mul: f32;
    if in.mode_depth.x < 1.5 {
        // CLOSE_TO_CAMERA_DISAPPEAR: saturate((depth - offset) * factor), _AlphaMultiplier 3.
        let close = clamp((in.mode_depth.y - 0.5) * 0.5, 0.0, 1.0);
        a0 = close * in.color.a * 3.0 * sparkle_alpha(in.uv);
        boost_mul = 1.5;
    } else {
        a0 = in.color.a * sparkle_alpha(in.uv);
        boost_mul = 1.0;
    }

    // SQUARE_ALPHA.
    let a = a0 * clamp(a0, 0.0, 1.0);
    // White boost: (a * _QuestWhiteboostMultiplier)^2 * _BaseColorBoost - threshold.
    let boost = a * a * boost_mul - 0.1;
    let rgb = clamp(in.color.rgb * a + vec3<f32>(boost), vec3<f32>(0.0), vec3<f32>(1.0));

    // Blend SrcAlpha One (the alpha is limited to 1 by the color target).
    return vec4<f32>(rgb * clamp(a, 0.0, 1.0), 0.0);
}
