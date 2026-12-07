// Cheap bloom: full-screen quad which adds the blurred lights of the bloom fog prepass (low
// resolution, already blurred light texture) to the frame. Beat Saber adds its blurred bright
// parts of the image in the same way (bloom); here the prepass texture of the bloom fog is
// reused, so it costs one texture read per pixel.

#COMMON#

// Input

#UNI#

struct VertexIn {
    #VIEW_INDEX_DEF#
    // Per-vertex
    @location(0) pos: vec3<f32>, // Corner of the quad (-0.5..0.5).
    // Per-instance
    @location(8) pos_size: vec4<f32>,
    @location(9) color: vec4<f32>, // Intensity (rgb).
}

// Implementation

struct VertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) fog_clip: vec4<f32>,
    @location(1) intensity: vec3<f32>,
}

@vertex fn vs_main(in: VertexIn) -> VertexOut {
    var out: VertexOut;

    // Covers the screen, nearest depth (reversed z), w = 1: the fog texture coordinates are
    // linear in screen space.
    let ndc = in.pos.xy * 2.0;
    out.pos = vec4<f32>(ndc, 1.0, 1.0);

    // Point on the view ray in the world -> fog texture clip space.
    let world = uni.inv_view_m[#VIEW_INDEX_VAL#] * vec4<f32>(ndc, 0.5, 1.0);
    out.fog_clip = uni.fog_view_m * world;
    out.intensity = in.color.rgb;

    return out;
}

@fragment fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let light = fog_color(in.fog_clip);
    return vec4<f32>(light * in.intensity, 0.0);
}
