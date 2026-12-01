//! A configuration's appearance: the visual properties (`moVisualProperties_c`) in its
//! `Config-N` stream, the part's own colour, its texture and material names and its lighting.
//! Layout from cadmpeg (docs/formats/sldprt.md, `moVisualProperties_c`): u32 colour, u32, u32
//! colour, two strings (the second the material), six f64. Faces' and features' own
//! appearances are stored elsewhere and not read here.

/// The part's appearance in one configuration.
#[derive(Debug, Clone, PartialEq)]
pub struct Appearance {
    /// The colour, red, green, blue (a Windows `COLORREF`).
    pub colour: [u8; 3],
    /// The second colour the record holds (0 when unset; its role isn't known).
    pub colour2: [u8; 3],
    /// The texture or appearance name (often empty).
    pub texture: String,
    /// The material (`Steel`, `Custom Materials|…`).
    pub material: String,
    /// Ambient, diffuse, specular, shininess, transparency, emission (0 to 1).
    pub lighting: [f64; 6],
}

/// The appearance in a `Config-N` stream: its first `moVisualProperties_c`.
pub fn read_appearance(b: &[u8]) -> Option<Appearance> {
    const NAME: &[u8] = b"moVisualProperties_c";
    let at = crate::container::find_at(b, NAME, 0)? + NAME.len();
    let rgb = |p: usize| -> Option<[u8; 3]> {
        let x = b.get(p..p + 4)?;
        (x[3] == 0).then_some([x[0], x[1], x[2]])
    };
    let colour = rgb(at)?;
    let colour2 = rgb(at + 8)?;
    let (texture, p) = crate::equations::counted_string(b, at + 12)?;
    let (material, p) = crate::equations::counted_string(b, p)?;
    let mut lighting = [0.0; 6];
    for (k, l) in lighting.iter_mut().enumerate() {
        let v = f64::from_le_bytes(b.get(p + 8 * k..p + 8 * k + 8)?.try_into().ok()?);
        if !(0.0..=1.0).contains(&v) {
            return None;
        }
        *l = v;
    }
    Some(Appearance {
        colour,
        colour2,
        texture,
        material,
        lighting,
    })
}
