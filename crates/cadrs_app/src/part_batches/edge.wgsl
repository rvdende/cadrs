// The edges of the parts drawn in batches (`crate::part_batches`): a stroke a piece of edge,
// two triangles between its ends, placed by its instance's matrix and made as wide on screen
// as the part edges are (`view.edge.w` px) here, so nothing is worked out when the view moves.
// Drawn after the faces, a little nearer than they are (as the line gizmos' depth bias).

struct View {
    clip_from_world: mat4x4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    back: vec4<f32>,
    eye: vec4<f32>,
    // The section view's planes (zero for none).
    clip: array<vec4<f32>, 4>,
    style: vec4<f32>,
    // The edges' colour (sRGB) and, in w, their width (px).
    edge: vec4<f32>,
    // The view's size (px); z the pixels a millimetre takes (in a perspective view at 1 mm
    // from the eye), w the size on screen (px) a part's edges begin to show at.
    size: vec4<f32>,
}

@group(0) @binding(0) var<uniform> view: View;

struct Corner {
    // The piece's ends, in its part's frame.
    @location(0) a: vec3<f32>,
    @location(1) b: vec3<f32>,
    // x: 0 at `a`, 1 at `b`; y: the side, -1 or 1.
    @location(2) corner: vec2<f32>,
    // The placement: the rows of its matrix, and x 1 when it is selected, y 1 when hovered,
    // z how far across its part is (mm).
    @location(3) row0: vec4<f32>,
    @location(4) row1: vec4<f32>,
    @location(5) row2: vec4<f32>,
    @location(6) flags: vec4<f32>,
}

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) world: vec3<f32>,
    // How much of the edge shows (0 to 1): by its part's size on screen.
    @location(1) show: f32,
}

// A part's edges come in from none at `view.size.w` px across to all of them at this many
// times it (`crate::part_batches::EDGE_FADE`).
const FADE: f32 = 1.25;

// How much nearer than its faces an edge is drawn: `PartEdgeGizmos`' depth bias.
const BIAS: f32 = 4e-5;
const EPSILON: f32 = 4.88e-04;

// `a`, brought to the near plane along the piece when it is behind it and `b` is not (a
// point behind the eye has no place on screen).
fn before_near(a: vec4<f32>, b: vec4<f32>) -> vec4<f32> {
    if (a.z > a.w && b.z <= b.w) {
        let da = a.z - a.w;
        let db = b.z - b.w;
        return mix(a, b, da / (da - db) + EPSILON);
    }
    return a;
}

@vertex
fn vertex(in: Corner) -> Varyings {
    var out: Varyings;
    // A selected or hovered part is outlined in its own colour (`crate::parts`): no dark
    // edges under that.
    out.position = vec4(2.0, 2.0, 2.0, 1.0);
    out.world = vec3(0.0);
    out.show = 0.0;
    if (in.flags.x > 0.5 || in.flags.y > 0.5) {
        return out;
    }
    let pa = vec4(in.a, 1.0);
    let pb = vec4(in.b, 1.0);
    let wa = vec3(dot(in.row0, pa), dot(in.row1, pa), dot(in.row2, pa));
    let wb = vec3(dot(in.row0, pb), dot(in.row1, pb), dot(in.row2, pb));
    let ca = view.clip_from_world * vec4(wa, 1.0);
    let cb = view.clip_from_world * vec4(wb, 1.0);
    // The part's size on screen, at this piece of it (w is how far in front of the eye it
    // is, 1 in an orthographic view): each part has its edges by its own size, so the
    // regions they are drawn in don't show.
    let px = in.flags.z * view.size.z / max(0.5 * (ca.w + cb.w), 1e-6);
    let show = smoothstep(view.size.w, view.size.w * FADE, px);
    if (show <= 0.0) {
        return out;
    }
    let na = before_near(ca, cb);
    let nb = before_near(cb, ca);
    let size = view.size.xy;
    let sa = size * (0.5 * na.xy / na.w + 0.5);
    let sb = size * (0.5 * nb.xy / nb.w + 0.5);
    let run = sb - sa;
    let len = length(run);
    let along = select(vec2(1.0, 0.0), run / max(len, 1e-9), len > 1e-6);
    let across = vec2(-along.y, along.x);
    let half = 0.5 * view.edge.w;
    // (Half a width past each end, so the pieces of a curve leave no gaps where they meet.)
    let screen = mix(sa, sb, in.corner.x)
        + across * (in.corner.y * half)
        + along * ((in.corner.x * 2.0 - 1.0) * half);
    let clip = mix(na, nb, in.corner.x);
    var depth = clip.z;
    if (clip.z > 1e-12 && clip.w > 0.0) {
        depth = clip.z * exp2(BIAS * log2(max(clip.w / clip.z - EPSILON, 1e-12)));
    }
    out.position = vec4(clip.w * (2.0 * screen / size - 1.0), depth, clip.w);
    out.world = mix(wa, wb, in.corner.x);
    out.show = show;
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

@fragment
fn fragment(in: Varyings) -> @location(0) vec4<f32> {
    if (section_removed(in.world)) {
        discard;
    }
    return vec4(srgb_to_linear(view.edge.rgb), in.show);
}
