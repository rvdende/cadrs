// The placements of a part drawn from one mesh (`crate::part_batches`): lit as the part
// meshes are (`part_shading.wesl`: the head light, the selection's orange, a metal's sheen,
// the section's planes and the hidden-line modes' flat faces), each vertex placed by its
// instance's matrix. No analysis colours and no see-through parts: a scene drawn with those
// isn't drawn in batches.

struct View {
    clip_from_world: mat4x4<f32>,
    // The camera's frame.
    right: vec4<f32>,
    up: vec4<f32>,
    back: vec4<f32>,
    // The eye; w is 1 in an orthographic view.
    eye: vec4<f32>,
    // The section view's planes (zero for none).
    clip: array<vec4<f32>, 4>,
    // x 1 in the hidden-line modes, z their faces' grey.
    style: vec4<f32>,
}

@group(0) @binding(0) var<uniform> view: View;

struct Vertex {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    // The face's base colour (sRGB); a 1 on a face coloured near the selection's orange.
    @location(2) color: vec4<f32>,
    // The placement: the rows of its matrix, and x 1 when it is selected, y 1 when hovered.
    @location(3) row0: vec4<f32>,
    @location(4) row1: vec4<f32>,
    @location(5) row2: vec4<f32>,
    @location(6) flags: vec4<f32>,
}

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) flags: vec4<f32>,
}

@vertex
fn vertex(in: Vertex) -> Varyings {
    let p = vec4(in.position, 1.0);
    let world = vec3(dot(in.row0, p), dot(in.row1, p), dot(in.row2, p));
    var out: Varyings;
    out.position = view.clip_from_world * vec4(world, 1.0);
    out.world = world;
    out.normal = vec3(
        dot(in.row0.xyz, in.normal),
        dot(in.row1.xyz, in.normal),
        dot(in.row2.xyz, in.normal),
    );
    out.color = in.color;
    out.flags = in.flags;
    return out;
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let lo = c / 12.92;
    let hi = pow((c + 0.055) / 1.055, vec3(2.4));
    return select(hi, lo, c <= vec3(0.04045));
}

// `p` is cut away when it is past every plane.
fn section_removed(p: vec3<f32>) -> bool {
    var planes = 0;
    var removed = true;
    for (var i = 0; i < 4; i++) {
        let c = view.clip[i];
        if (dot(c.xyz, c.xyz) > 0.5) {
            planes += 1;
            if (dot(c.xyz, p) <= c.w) {
                removed = false;
            }
        }
    }
    return planes > 0 && removed;
}

// `crate::parts::SELECTED_BASE` and `SELECTED_DEEP`.
const SELECTED: vec3<f32> = vec3<f32>(0.94509804, 0.70588235, 0.27450980);
const SELECTED_DEEP: vec3<f32> = vec3<f32>(0.88627451, 0.43921569, 0.06274510);

// `crate::parts::INSTANCE_HOVER_TINT`.
const HOVER_TINT: vec4<f32> = vec4<f32>(1.0, 0.68, 0.31, 0.55);

@fragment
fn fragment(in: Varyings) -> @location(0) vec4<f32> {
    if (section_removed(in.world)) {
        discard;
    }
    let len = length(in.normal);
    let n = select(in.normal, in.normal / len, len > 1e-6);
    let right = view.right.xyz;
    let up = view.up.xyz;
    let back = view.back.xyz;
    let selected = in.flags.x > 0.5;
    let base = select(in.color.rgb, select(SELECTED, SELECTED_DEEP, in.color.a > 0.5), selected);
    // `crate::parts::brightness`; a selected part's sides are less dark.
    let b = clamp(0.705 + 0.146 * dot(n, right) + 0.185 * dot(n, up) + 0.25 * dot(n, back), 0.3, 1.1);
    let k = select(b, 1.0 - (1.0 - b) * 0.6, selected);
    var c = clamp(base * k, vec3(0.0), vec3(1.0));
    // The hidden-line modes: flat faces in the paper's grey (a selected part its orange).
    if (view.style.x > 0.5) {
        c = select(vec3(view.style.z), base, selected);
    }
    var lin = srgb_to_linear(c);
    // A metal's sheen: the head light mirrored off the face.
    if (view.style.x <= 0.5) {
        let e = select(normalize(view.eye.xyz - in.world), back, view.eye.w > 0.5);
        let light = normalize(0.42 * right + 0.54 * up + 0.73 * back);
        let d = max(dot(n, normalize(light + e)), 0.0);
        let sheen = 0.24 * pow(d, 36.0) + 0.09 * pow(d, 5.0);
        lin += vec3(sheen * select(1.0, 0.5, selected));
    }
    // A hovered instance: the hover's tint over its faces (`INSTANCE_HOVER_TINT`).
    if (in.flags.y > 0.5) {
        lin = mix(lin, srgb_to_linear(HOVER_TINT.rgb), HOVER_TINT.a);
    }
    return vec4(lin, 1.0);
}
