//! # Model — the agent-native 3D format of the Thread
//!
//! A model is a **flat sequence of carving operations** plus the PBR
//! materials its parts wear. Not a scene graph, not a mesh: the *steps* —
//! "start with a box, blend a sphere, cut a cylinder" — which is how modeling
//! actually reads, and (crucially) the only shape of program a
//! [Weft](../../weft) value can express: Weft has no recursive types, so a
//! tree cannot cross the wire, but a **list of uniform records** can. That
//! constraint is a gift: it makes models generable by loops
//! (`Iota`/`Map`/`Fold`), diffable line by line, and streamable.
//!
//! ```jsonc
//! { "name": "amphora",
//!   "nodes": [
//!     { "prim": "lathe", "profile": [0,0, 0.32,0, 0.5,0.9, 0.3,1.66, 0,1.66] },
//!     { "prim": "torus", "mode": "blend", "k": 0.06, "y": 1.5, "r": 0.36, "r2": 0.05 }
//!   ],
//!   "materials": [ { "kind": "fbm", "colors": [0.5,0.27,0.16, 0.68,0.42,0.26] } ] }
//! ```
//!
//! **PBR is the default, not an upgrade.** Every part carries a material
//! recipe that bakes the full set — base color, tangent-space normal,
//! metallic, roughness (or `smoothness`, the Unity spelling), and ambient
//! occlusion — so an exported `.glb` is complete without an artist ever
//! opening a texture editor.

use serde::{Deserialize, Serialize};

use crate::shape::{Group, Lathe, Prim, Shape, DISPLACE_KINDS};
use crate::texture::TextureRecipe;

/// Named PBR material presets synthesized automatically when `texture` is `None`.
pub const PRESETS: &[&str] = &[
    "marble",
    "granite",
    "ashlar",
    "terracotta",
    "oak",
    "walnut",
    "iron",
    "bronze",
    "gold",
    "brass",
    "copper",
    "glass",
    "porcelain",
    "linen",
    "leather",
    "verdigris",
    "sandstone",
    "celadon",
    "velvet",
    "obsidian",
    "mossy_ashlar",
];

/// Declarative attachment socket on a [`Model`]: either an explicit point `at`
/// or a `ray` direction (`"top"`, `"bottom"`, `"front"`, `"back"`, `"left"`,
/// `"right"`) cast onto the meshed surface so sockets track parametric bounds.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ModelSocket {
    pub name: String,
    #[serde(default, skip_serializing_if = "is_zero_vec3")]
    pub at: [f32; 3],
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ray: String,
}

/// A complete model: named, in parts, PBR-ready.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Model {
    #[serde(default = "unnamed")]
    pub name: String,
    /// The carving steps, in order.
    pub nodes: Vec<Node>,
    /// One entry per part (`node.part` indexes here). An empty list means a
    /// single default-stone part — a model is never material-less.
    #[serde(default)]
    pub materials: Vec<PartMaterial>,
    /// Attachment points (explicit or raycast onto the built mesh).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sockets: Vec<ModelSocket>,
}

impl Default for Model {
    fn default() -> Self {
        Self {
            name: unnamed(),
            nodes: Vec::new(),
            materials: Vec::new(),
            sockets: Vec::new(),
        }
    }
}

fn unnamed() -> String {
    "model".to_string()
}

/// One carving step. Uniform on purpose: every field exists for every node so
/// the whole list is one Weft record type (and one JSON shape to learn).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    /// `sphere` · `box` · `cylinder` · `capsule` · `cone` · `torus` · `lathe`.
    /// (`cyl` and `cube` are accepted spellings.)
    pub prim: String,
    /// How this step combines with what's carved so far: `add` (union),
    /// `blend` (smooth union over `k` metres), `cut`, `intersect`. The first
    /// step of a part is the seed whatever its mode.
    #[serde(default = "add_mode")]
    pub mode: String,
    /// Which part (material group) this step belongs to.
    #[serde(default)]
    pub part: u32,
    #[serde(default)]
    pub x: f32,
    #[serde(default)]
    pub y: f32,
    #[serde(default)]
    pub z: f32,
    /// Y-rotation in degrees.
    #[serde(default)]
    pub rot: f32,
    /// Tilt about X, then Z, in degrees (after `rot`). Left out when zero.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rx: f32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rz: f32,
    /// Long axis for the rotational prims: `y` (default), `x`, `z`.
    #[serde(default = "axis_y")]
    pub axis: String,
    /// Radius (sphere/cylinder/capsule/cone/torus-major).
    #[serde(default = "half")]
    pub r: f32,
    /// Secondary radius (cone top / torus minor).
    #[serde(default)]
    pub r2: f32,
    /// Height (cylinder/capsule/cone) and box Y.
    #[serde(default = "one")]
    pub h: f32,
    /// Box X.
    #[serde(default = "one")]
    pub w: f32,
    /// Box Z.
    #[serde(default = "one")]
    pub d: f32,
    /// Box corner rounding.
    #[serde(default)]
    pub round: f32,
    /// Blend radius for `mode: "blend"`.
    #[serde(default = "quarter")]
    pub k: f32,
    /// Lathe profile as flat `r, y` pairs (`prim: "lathe"` only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profile: Vec<f32>,
    /// Hollow wall thickness in metres (`|d| - shell * 0.5`).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub shell: f32,
    /// Extra edge rounding/chamfer in metres.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub bevel: f32,
    /// 3D metric SDF surface displacement (`""` | `"fbm"` | `"voronoi"` | `"strata"` | `"flutes"`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub displace: String,
    /// Displacement amplitude in metres.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub displace_amp: f32,
    /// Displacement spatial scale (or circumferential flute count).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub displace_scale: f32,
    /// Determinism seed for 3D surface displacement.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub seed: u32,
    /// X/Z scale taper from bottom `-0.5` to top `+0.5` along `axis`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub taper: f32,
    /// Twist in degrees per metre along `axis`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub twist: f32,
    /// Symmetric reflection across origin planes: `""` | `"x"` | `"z"` | `"xz"` | `"xyz"`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mirror: String,
    /// Radial or linear array count (`> 1` stamps `repeat` copies).
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub repeat: u32,
    /// Radial array radius around Y when `repeat > 1`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub repeat_r: f32,
    /// Linear array step `[dx, dy, dz]` when `repeat > 1` and `repeat_r == 0`.
    #[serde(default, skip_serializing_if = "is_zero_vec3")]
    pub repeat_step: [f32; 3],
}

impl Default for Node {
    fn default() -> Self {
        Self {
            prim: "sphere".to_string(),
            mode: add_mode(),
            part: 0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            rot: 0.0,
            rx: 0.0,
            rz: 0.0,
            axis: axis_y(),
            r: half(),
            r2: 0.0,
            h: one(),
            w: one(),
            d: one(),
            round: 0.0,
            k: quarter(),
            profile: Vec::new(),
            shell: 0.0,
            bevel: 0.0,
            displace: String::new(),
            displace_amp: 0.0,
            displace_scale: 0.0,
            seed: 0,
            taper: 0.0,
            twist: 0.0,
            mirror: String::new(),
            repeat: 0,
            repeat_r: 0.0,
            repeat_step: [0.0; 3],
        }
    }
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}
fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}
fn is_zero_vec3(v: &[f32; 3]) -> bool {
    v[0] == 0.0 && v[1] == 0.0 && v[2] == 0.0
}

fn add_mode() -> String {
    "add".to_string()
}
fn axis_y() -> String {
    "y".to_string()
}
fn half() -> f32 {
    0.5
}
fn one() -> f32 {
    1.0
}
fn quarter() -> f32 {
    0.25
}

/// A part's PBR material: a procedural recipe plus the knobs a renderer
/// applies on top of the baked maps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PartMaterial {
    /// The bakeable recipe (albedo ramp, normal height, roughness/metallic
    /// bands, AO). Absent → a plain tinted surface.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<TextureRecipe>,
    /// Multiplied over the baked base color — one recipe, many tints.
    #[serde(default = "white4")]
    pub color: [f32; 4],
    /// Glow strength (0 = lit normally).
    #[serde(default)]
    pub emissive: f32,
    /// Meshing density for this part's carve (default 40, cap 96).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<u32>,
    /// UV projection: `auto` (default — cylindrical for lathes and rotational
    /// prims, spherical for spheres, box otherwise), `box`, `cylindrical`,
    /// `spherical`.
    #[serde(default = "auto_uv")]
    pub uv: String,
    /// Texture repeats per metre (UV scale). Default 0.5.
    #[serde(default = "half")]
    pub uv_scale: f32,
    #[serde(default = "unnamed_part")]
    pub name: String,
    /// How the surface takes light, on top of (or instead of) the baked maps:
    /// a named surface and the physical knobs. Absent fields keep the old look,
    /// and are left out of the recipe, so no published design changes its id.
    #[serde(default, flatten)]
    pub finish: Finish,
}

/// The physical finish of a part — what glTF calls the material extensions
/// (clearcoat, sheen, transmission, volume, ior). `surface` names a preset
/// (`gloss`, `matte`, `plastic`, `fabric`, `metal`, `glass`, `jelly`,
/// `shine`, `gold`); any field given explicitly wins over the preset.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Finish {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub surface: String,
    /// 0 = mirror, 1 = chalk. Unset: the preset's, else the baked map's (or 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roughness: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metallic: Option<f32>,
    /// A lacquer layer over the surface: 0..1, and how rough that layer is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clearcoat: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clearcoat_roughness: Option<f32>,
    /// Cloth: the soft rim of light on fabric and felt. 0..1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheen: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheen_roughness: Option<f32>,
    /// Glass and jelly: how much light passes through (0..1), the index of
    /// refraction, how thick the part reads, and the colour light takes on
    /// over `attenuation_distance` metres inside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transmission: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ior: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thickness: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attenuation_color: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attenuation_distance: Option<f32>,
    /// The curvature wear baked into vertex colour (edges lighten, crevices
    /// darken): 1 = as carved stone always had it, 0 = factory-clean.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weathering: Option<f32>,
    /// Named full-PBR material preset (`"marble"`, `"granite"`, `"ashlar"`,
    /// `"terracotta"`, `"oak"`, `"walnut"`, `"iron"`, `"bronze"`, `"gold"`,
    /// `"brass"`, `"copper"`, `"glass"`, `"porcelain"`, `"linen"`, `"leather"`).
    /// Synthesizes a `TextureRecipe` + `Finish` defaults when `texture` is `None`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub preset: String,
    /// Upward-facing (`normal.y > 0.35`) moss tint & matte blend (0..1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moss: Option<f32>,
    /// Cavity & joint darkening (0..1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grime: Option<f32>,
    /// Crease-angle threshold in degrees for sharp SDF normal splitting (default 38°).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crease_angle: Option<f32>,
}

impl Finish {
    pub fn is_plain(&self) -> bool {
        *self == Finish::default()
    }

    /// Synthesize a rich procedural [`TextureRecipe`] for [`Self::preset`].
    pub fn preset_texture(&self) -> Option<TextureRecipe> {
        let r = match self.preset.as_str() {
            "marble" => TextureRecipe {
                kind: "veins".into(),
                size: 512,
                scale: 3.0,
                octaves: 5,
                seed: 5,
                colors: vec![
                    [0.54, 0.54, 0.57],
                    [0.78, 0.76, 0.72],
                    [0.93, 0.92, 0.90],
                    [0.97, 0.96, 0.94],
                ],
                roughness: [0.22, 0.08],
                height: 0.05,
                ao: 0.16,
                triplanar: 0.5,
                ..Default::default()
            },
            "granite" => TextureRecipe {
                kind: "simplex".into(),
                size: 512,
                scale: 24.0,
                octaves: 6,
                seed: 11,
                colors: vec![
                    [0.26, 0.27, 0.30],
                    [0.50, 0.49, 0.48],
                    [0.74, 0.72, 0.69],
                ],
                roughness: [0.88, 0.62],
                metallic: [0.0, 0.04],
                height: 0.28,
                ao: 0.36,
                triplanar: 0.5,
                ..Default::default()
            },
            "ashlar" => TextureRecipe {
                kind: "bricks".into(),
                size: 512,
                scale: 4.0,
                octaves: 4,
                seed: 19,
                colors: vec![
                    [0.32, 0.30, 0.28],
                    [0.60, 0.57, 0.51],
                    [0.76, 0.72, 0.66],
                    [0.83, 0.79, 0.73],
                ],
                roughness: [0.92, 0.72],
                height: 0.38,
                ao: 0.48,
                triplanar: 0.5,
                ..Default::default()
            },
            "terracotta" => TextureRecipe {
                kind: "simplex".into(),
                size: 512,
                scale: 6.0,
                octaves: 5,
                seed: 4,
                colors: vec![
                    [0.56, 0.28, 0.17],
                    [0.72, 0.40, 0.25],
                    [0.82, 0.50, 0.33],
                ],
                roughness: [0.82, 0.58],
                height: 0.20,
                ao: 0.24,
                ..Default::default()
            },
            "oak" => TextureRecipe {
                kind: "wood".into(),
                size: 512,
                scale: 4.0,
                octaves: 4,
                seed: 7,
                colors: vec![
                    [0.36, 0.23, 0.11],
                    [0.56, 0.39, 0.21],
                    [0.70, 0.52, 0.31],
                ],
                roughness: [0.62, 0.38],
                height: 0.14,
                ao: 0.22,
                ..Default::default()
            },
            "walnut" => TextureRecipe {
                kind: "wood".into(),
                size: 512,
                scale: 4.0,
                octaves: 5,
                seed: 23,
                colors: vec![
                    [0.18, 0.10, 0.06],
                    [0.30, 0.18, 0.10],
                    [0.41, 0.26, 0.15],
                    [0.47, 0.31, 0.18],
                ],
                roughness: [0.48, 0.26],
                height: 0.12,
                ao: 0.22,
                ..Default::default()
            },
            "iron" => TextureRecipe {
                kind: "fbm".into(),
                size: 512,
                scale: 10.0,
                octaves: 5,
                seed: 9,
                colors: vec![
                    [0.21, 0.22, 0.25],
                    [0.29, 0.31, 0.34],
                    [0.37, 0.39, 0.43],
                ],
                roughness: [0.54, 0.32],
                metallic: [0.92, 0.98],
                height: 0.12,
                ao: 0.24,
                ..Default::default()
            },
            "bronze" => TextureRecipe {
                kind: "brushed".into(),
                size: 512,
                scale: 6.0,
                octaves: 4,
                seed: 31,
                colors: vec![
                    [0.58, 0.41, 0.23],
                    [0.68, 0.50, 0.29],
                    [0.76, 0.58, 0.35],
                ],
                roughness: [0.34, 0.18],
                metallic: [0.96, 1.0],
                height: 0.03,
                ao: 0.12,
                ..Default::default()
            },
            "gold" => TextureRecipe {
                kind: "brushed".into(),
                size: 512,
                scale: 6.0,
                octaves: 3,
                seed: 41,
                colors: vec![
                    [0.93, 0.75, 0.30],
                    [0.98, 0.83, 0.37],
                    [1.00, 0.89, 0.45],
                ],
                roughness: [0.22, 0.08],
                metallic: [1.0, 1.0],
                height: 0.02,
                ao: 0.08,
                ..Default::default()
            },
            "brass" => TextureRecipe {
                kind: "brushed".into(),
                size: 512,
                scale: 6.0,
                octaves: 3,
                seed: 13,
                colors: vec![
                    [0.83, 0.69, 0.31],
                    [0.91, 0.78, 0.38],
                    [0.96, 0.84, 0.45],
                ],
                roughness: [0.26, 0.12],
                metallic: [1.0, 1.0],
                height: 0.025,
                ao: 0.08,
                ..Default::default()
            },
            "copper" => TextureRecipe {
                kind: "brushed".into(),
                size: 512,
                scale: 6.0,
                octaves: 4,
                seed: 53,
                colors: vec![
                    [0.84, 0.47, 0.33],
                    [0.93, 0.56, 0.41],
                    [0.98, 0.64, 0.48],
                ],
                roughness: [0.26, 0.11],
                metallic: [1.0, 1.0],
                height: 0.025,
                ao: 0.08,
                ..Default::default()
            },
            "glass" => TextureRecipe {
                kind: "simplex".into(),
                size: 256,
                scale: 3.0,
                octaves: 3,
                seed: 61,
                colors: vec![[0.88, 0.95, 0.97], [0.95, 0.99, 1.0]],
                roughness: [0.03, 0.06],
                metallic: [0.0, 0.0],
                height: 0.015,
                ao: 0.0,
                ..Default::default()
            },
            "porcelain" => TextureRecipe {
                kind: "veins".into(),
                size: 512,
                scale: 4.0,
                octaves: 4,
                seed: 71,
                colors: vec![
                    [0.80, 0.82, 0.84],
                    [0.94, 0.94, 0.92],
                    [0.98, 0.97, 0.95],
                ],
                roughness: [0.14, 0.05],
                metallic: [0.0, 0.0],
                height: 0.03,
                ao: 0.08,
                ..Default::default()
            },
            "linen" => TextureRecipe {
                kind: "weave".into(),
                size: 512,
                scale: 18.0,
                octaves: 4,
                seed: 83,
                colors: vec![
                    [0.68, 0.63, 0.56],
                    [0.84, 0.80, 0.73],
                    [0.92, 0.89, 0.83],
                ],
                roughness: [0.94, 0.82],
                metallic: [0.0, 0.0],
                height: 0.22,
                ao: 0.28,
                ..Default::default()
            },
            "leather" => TextureRecipe {
                kind: "cellular".into(),
                size: 512,
                scale: 14.0,
                octaves: 4,
                seed: 97,
                colors: vec![
                    [0.24, 0.13, 0.07],
                    [0.38, 0.21, 0.12],
                    [0.48, 0.28, 0.16],
                ],
                roughness: [0.58, 0.34],
                metallic: [0.0, 0.0],
                height: 0.20,
                ao: 0.26,
                ..Default::default()
            },
            "verdigris" => TextureRecipe {
                kind: "brushed".into(),
                size: 512,
                scale: 6.0,
                octaves: 4,
                seed: 31,
                colors: vec![
                    [0.54, 0.38, 0.21],
                    [0.68, 0.49, 0.27],
                    [0.78, 0.58, 0.34],
                ],
                roughness: [0.34, 0.16],
                metallic: [0.96, 1.0],
                height: 0.04,
                ao: 0.14,
                over: Some(Box::new(TextureRecipe {
                    kind: "fbm".into(),
                    scale: 6.0,
                    octaves: 5,
                    seed: 109,
                    colors: vec![
                        [0.20, 0.48, 0.41],
                        [0.32, 0.66, 0.55],
                        [0.48, 0.78, 0.67],
                    ],
                    roughness: [0.86, 0.70],
                    metallic: [0.04, 0.12],
                    height: 0.18,
                    ao: 0.28,
                    ..Default::default()
                })),
                mix: 0.48,
                mask_scale: 4.0,
                mask_seed: 73,
                ..Default::default()
            },
            "sandstone" => TextureRecipe {
                kind: "strata".into(),
                size: 512,
                scale: 4.0,
                octaves: 5,
                seed: 37,
                colors: vec![
                    [0.68, 0.53, 0.36],
                    [0.80, 0.66, 0.47],
                    [0.88, 0.76, 0.57],
                    [0.93, 0.83, 0.65],
                ],
                roughness: [0.92, 0.76],
                height: 0.24,
                ao: 0.30,
                triplanar: 0.5,
                ..Default::default()
            },
            "celadon" => TextureRecipe {
                kind: "veins".into(),
                size: 512,
                scale: 5.0,
                octaves: 5,
                seed: 89,
                colors: vec![
                    [0.46, 0.60, 0.53],
                    [0.64, 0.78, 0.70],
                    [0.76, 0.87, 0.80],
                    [0.84, 0.92, 0.86],
                ],
                roughness: [0.15, 0.05],
                metallic: [0.0, 0.0],
                height: 0.05,
                ao: 0.14,
                ..Default::default()
            },
            "velvet" => TextureRecipe {
                kind: "weave".into(),
                size: 512,
                scale: 24.0,
                octaves: 4,
                seed: 67,
                colors: vec![
                    [0.34, 0.05, 0.09],
                    [0.56, 0.08, 0.15],
                    [0.70, 0.13, 0.21],
                ],
                roughness: [0.92, 0.78],
                metallic: [0.0, 0.0],
                height: 0.16,
                ao: 0.26,
                ..Default::default()
            },
            "obsidian" => TextureRecipe {
                kind: "veins".into(),
                size: 512,
                scale: 3.0,
                octaves: 4,
                seed: 131,
                colors: vec![
                    [0.04, 0.04, 0.06],
                    [0.09, 0.10, 0.14],
                    [0.16, 0.15, 0.22],
                ],
                roughness: [0.07, 0.03],
                metallic: [0.0, 0.06],
                height: 0.04,
                ao: 0.12,
                ..Default::default()
            },
            "mossy_ashlar" => TextureRecipe {
                kind: "bricks".into(),
                size: 512,
                scale: 5.0,
                octaves: 4,
                seed: 19,
                colors: vec![
                    [0.28, 0.27, 0.25],
                    [0.54, 0.52, 0.48],
                    [0.68, 0.66, 0.61],
                    [0.76, 0.73, 0.68],
                ],
                roughness: [0.94, 0.74],
                height: 0.36,
                ao: 0.48,
                over: Some(Box::new(TextureRecipe {
                    kind: "simplex".into(),
                    scale: 8.0,
                    octaves: 5,
                    seed: 149,
                    colors: vec![
                        [0.18, 0.34, 0.13],
                        [0.28, 0.50, 0.19],
                        [0.40, 0.62, 0.26],
                    ],
                    roughness: [0.95, 0.85],
                    metallic: [0.0, 0.0],
                    height: 0.24,
                    ao: 0.36,
                    ..Default::default()
                })),
                mix: 0.44,
                mask_scale: 3.0,
                mask_seed: 59,
                triplanar: 0.5,
                ..Default::default()
            },
            _ => return None,
        };
        Some(r)
    }

    /// The preset's values with every explicit field laid over them.
    pub fn resolved(&self) -> Finish {
        let pr: Finish = match self.preset.as_str() {
            "marble" => Finish {
                clearcoat: Some(0.55),
                clearcoat_roughness: Some(0.08),
                weathering: Some(0.12),
                ..Default::default()
            },
            "granite" => Finish {
                weathering: Some(0.45),
                ..Default::default()
            },
            "ashlar" => Finish {
                weathering: Some(0.45),
                ..Default::default()
            },
            "terracotta" => Finish {
                weathering: Some(0.25),
                ..Default::default()
            },
            "oak" => Finish {
                clearcoat: Some(0.28),
                clearcoat_roughness: Some(0.28),
                weathering: Some(0.15),
                ..Default::default()
            },
            "walnut" => Finish {
                clearcoat: Some(0.48),
                clearcoat_roughness: Some(0.16),
                weathering: Some(0.10),
                ..Default::default()
            },
            "iron" => Finish {
                weathering: Some(0.30),
                ..Default::default()
            },
            "bronze" => Finish {
                weathering: Some(0.22),
                ..Default::default()
            },
            "gold" => Finish {
                clearcoat: Some(0.35),
                clearcoat_roughness: Some(0.10),
                weathering: Some(0.04),
                ..Default::default()
            },
            "brass" | "copper" => Finish {
                weathering: Some(0.12),
                ..Default::default()
            },
            "glass" => Finish {
                roughness: Some(0.03),
                transmission: Some(0.92),
                thickness: Some(0.25),
                ior: Some(1.52),
                attenuation_color: Some([0.82, 0.94, 0.97]),
                attenuation_distance: Some(1.5),
                clearcoat: Some(1.0),
                clearcoat_roughness: Some(0.03),
                weathering: Some(0.0),
                ..Default::default()
            },
            "porcelain" | "celadon" => Finish {
                clearcoat: Some(0.95),
                clearcoat_roughness: Some(0.04),
                weathering: Some(0.04),
                ..Default::default()
            },
            "linen" => Finish {
                sheen: Some(0.85),
                sheen_roughness: Some(0.72),
                weathering: Some(0.08),
                ..Default::default()
            },
            "velvet" => Finish {
                sheen: Some(1.0),
                sheen_roughness: Some(0.42),
                weathering: Some(0.05),
                ..Default::default()
            },
            "leather" => Finish {
                sheen: Some(0.28),
                sheen_roughness: Some(0.50),
                clearcoat: Some(0.22),
                clearcoat_roughness: Some(0.32),
                weathering: Some(0.18),
                ..Default::default()
            },
            "verdigris" => Finish {
                weathering: Some(0.35),
                grime: Some(0.22),
                ..Default::default()
            },
            "sandstone" => Finish {
                weathering: Some(0.42),
                ..Default::default()
            },
            "obsidian" => Finish {
                roughness: Some(0.05),
                transmission: Some(0.36),
                ior: Some(1.50),
                attenuation_color: Some([0.14, 0.12, 0.22]),
                clearcoat: Some(1.0),
                clearcoat_roughness: Some(0.03),
                weathering: Some(0.06),
                ..Default::default()
            },
            "mossy_ashlar" => Finish {
                moss: Some(0.16),
                grime: Some(0.24),
                weathering: Some(0.45),
                ..Default::default()
            },
            _ => Finish::default(),
        };
        let p: Finish = match self.surface.as_str() {
            "gloss" => Finish { roughness: Some(0.32), clearcoat: Some(1.0), clearcoat_roughness: Some(0.08), sheen: Some(0.3), weathering: Some(0.0), ..Default::default() },
            "matte" => Finish { roughness: Some(0.78), weathering: Some(0.0), ..Default::default() },
            "plastic" => Finish { roughness: Some(0.35), clearcoat: Some(0.8), clearcoat_roughness: Some(0.12), weathering: Some(0.0), ..Default::default() },
            "fabric" => Finish { roughness: Some(0.9), sheen: Some(0.9), sheen_roughness: Some(0.7), weathering: Some(0.0), ..Default::default() },
            "fuzzy" => Finish { roughness: Some(0.95), sheen: Some(1.0), sheen_roughness: Some(0.85), weathering: Some(0.0), ..Default::default() },
            "metal" => Finish { roughness: Some(0.26), metallic: Some(0.9), clearcoat: Some(0.6), clearcoat_roughness: Some(0.2), weathering: Some(0.0), ..Default::default() },
            "gold" => Finish { roughness: Some(0.22), metallic: Some(1.0), clearcoat: Some(0.5), weathering: Some(0.0), ..Default::default() },
            "shine" => Finish { roughness: Some(0.05), clearcoat: Some(1.0), clearcoat_roughness: Some(0.02), weathering: Some(0.0), ..Default::default() },
            "glass" => Finish { roughness: Some(0.03), transmission: Some(1.0), thickness: Some(0.3), ior: Some(1.45), clearcoat: Some(1.0), weathering: Some(0.0), ..Default::default() },
            "jelly" => Finish { roughness: Some(0.08), transmission: Some(0.62), thickness: Some(1.6), ior: Some(1.28), attenuation_distance: Some(1.2), clearcoat: Some(1.0), clearcoat_roughness: Some(0.04), weathering: Some(0.0), ..Default::default() },
            _ => Finish::default(),
        };
        Finish {
            surface: self.surface.clone(),
            preset: self.preset.clone(),
            roughness: self.roughness.or(p.roughness).or(pr.roughness),
            metallic: self.metallic.or(p.metallic).or(pr.metallic),
            clearcoat: self.clearcoat.or(p.clearcoat).or(pr.clearcoat),
            clearcoat_roughness: self.clearcoat_roughness.or(p.clearcoat_roughness).or(pr.clearcoat_roughness),
            sheen: self.sheen.or(p.sheen).or(pr.sheen),
            sheen_roughness: self.sheen_roughness.or(p.sheen_roughness).or(pr.sheen_roughness),
            transmission: self.transmission.or(p.transmission).or(pr.transmission),
            ior: self.ior.or(p.ior).or(pr.ior),
            thickness: self.thickness.or(p.thickness).or(pr.thickness),
            attenuation_color: self.attenuation_color.or(p.attenuation_color).or(pr.attenuation_color),
            attenuation_distance: self.attenuation_distance.or(p.attenuation_distance).or(pr.attenuation_distance),
            weathering: self.weathering.or(p.weathering).or(pr.weathering),
            moss: self.moss,
            grime: self.grime,
            crease_angle: self.crease_angle,
        }
    }
}

fn white4() -> [f32; 4] {
    [1.0, 1.0, 1.0, 1.0]
}
fn auto_uv() -> String {
    "auto".to_string()
}
fn unnamed_part() -> String {
    "part".to_string()
}

impl Default for PartMaterial {
    fn default() -> Self {
        PartMaterial {
            texture: None,
            color: white4(),
            emissive: 0.0,
            resolution: None,
            uv: auto_uv(),
            uv_scale: half(),
            name: unnamed_part(),
            finish: Finish::default(),
        }
    }
}

/// One resolved part: the shape its steps carved, and how it looks.
#[derive(Debug, Clone)]
pub struct ResolvedPart {
    pub name: String,
    pub shape: Shape,
    pub material: PartMaterial,
}

impl Model {
    /// Validate the whole model (known words, sane steps, materials present).
    pub fn validate(&self) -> Result<(), String> {
        if self.nodes.is_empty() {
            return Err("a model needs at least one carving step".into());
        }
        for (i, n) in self.nodes.iter().enumerate() {
            if !matches!(
                n.prim.as_str(),
                "sphere"
                    | "box"
                    | "cube"
                    | "cylinder"
                    | "cyl"
                    | "capsule"
                    | "cone"
                    | "torus"
                    | "ellipsoid"
                    | "lathe"
            ) {
                return Err(format!("step {i}: unknown prim '{}'", n.prim));
            }
            if !matches!(
                n.mode.as_str(),
                "add" | "union" | "blend" | "cut" | "intersect"
            ) {
                return Err(format!("step {i}: unknown mode '{}'", n.mode));
            }
            if n.prim == "lathe" && n.profile.len() < 6 {
                return Err(format!("step {i}: a lathe profile needs 3+ `r y` pairs"));
            }
            if !DISPLACE_KINDS.contains(&n.displace.as_str()) {
                return Err(format!("step {i}: unknown displace '{}'", n.displace));
            }
            if !matches!(
                n.mirror.as_str(),
                "" | "x" | "y" | "z" | "xz" | "xy" | "yz" | "xyz"
            ) {
                return Err(format!("step {i}: unknown mirror '{}'", n.mirror));
            }
        }
        for (i, m) in self.materials.iter().enumerate() {
            if let Some(t) = &m.texture {
                t.validate()?;
            }
            if !m.finish.preset.is_empty() && !PRESETS.contains(&m.finish.preset.as_str()) {
                return Err(format!(
                    "material {i}: unknown preset '{}' — one of {PRESETS:?}",
                    m.finish.preset
                ));
            }
        }
        for (i, s) in self.sockets.iter().enumerate() {
            if s.name.trim().is_empty() {
                return Err(format!("socket {i}: name must not be empty"));
            }
            if !matches!(
                s.ray.as_str(),
                "" | "top" | "bottom" | "front" | "back" | "left" | "right"
            ) {
                return Err(format!("socket {i}: unknown ray '{}'", s.ray));
            }
        }
        self.resolve()?;
        Ok(())
    }

    /// Alias for [`Self::resolve`]: fold flat steps (expanding `repeat` and `mirror`) into per-part shapes.
    pub fn to_part_shapes(&self) -> Result<Vec<ResolvedPart>, String> {
        self.resolve()
    }

    /// Fold the flat steps into one [`Shape`] per part, in part order.
    pub fn resolve(&self) -> Result<Vec<ResolvedPart>, String> {
        let mut parts: Vec<(u32, Option<Shape>)> = Vec::new();
        for raw_node in &self.nodes {
            for n in expand_node(raw_node) {
                let leaf = node_shape(&n);
                let slot = match parts.iter_mut().find(|(p, _)| *p == n.part) {
                    Some(s) => s,
                    None => {
                        parts.push((n.part, None));
                        parts.last_mut().expect("just pushed")
                    }
                };
                slot.1 = Some(match slot.1.take() {
                    // The first step of a part is the seed, whatever its mode.
                    None => leaf,
                    Some(acc) => {
                        let op = match n.mode.as_str() {
                            "blend" => "blend",
                            "cut" => "cut",
                            "intersect" => "intersect",
                            _ => "union",
                        };
                        Shape::Group(Group {
                            op: op.to_string(),
                            k: n.k,
                            at: [0.0; 3],
                            rot: 0.0,
                            rx: 0.0,
                            rz: 0.0,
                            parts: vec![acc, leaf],
                        })
                    }
                });
            }
        }
        let mut out = Vec::new();
        for (part, shape) in parts {
            let Some(shape) = shape else { continue };
            let material = self
                .materials
                .get(part as usize)
                .cloned()
                .unwrap_or_default();
            let name = if material.name == "part" && !self.name.is_empty() {
                if self.materials.len() > 1 {
                    format!("{}-{}", self.name, part)
                } else {
                    self.name.clone()
                }
            } else {
                material.name.clone()
            };
            out.push(ResolvedPart {
                name,
                shape,
                material,
            });
        }
        if out.is_empty() {
            return Err("no parts resolved".into());
        }
        Ok(out)
    }
}

/// Expand declarative `repeat` (radial ring or linear step) and `mirror`
/// (`x` / `z` / `xz` / `xyz`) combinators into concrete carving steps.
fn expand_node(base: &Node) -> Vec<Node> {
    let mut one = base.clone();
    one.repeat = 0;
    one.repeat_r = 0.0;
    one.repeat_step = [0.0; 3];
    one.mirror.clear();

    let count = base.repeat.min(256);
    let mut repeated = Vec::new();
    if count > 1 {
        let is_radial = base.repeat_r > 0.0 || is_zero_vec3(&base.repeat_step);
        for i in 0..count {
            let mut c = one.clone();
            if is_radial {
                let deg = i as f32 * 360.0 / count as f32;
                let (s, cs) = deg.to_radians().sin_cos();
                if base.repeat_r > 0.0 {
                    c.x = base.x + base.repeat_r * s;
                    c.z = base.z + base.repeat_r * cs;
                } else {
                    c.x = base.x * cs + base.z * s;
                    c.z = base.z * cs - base.x * s;
                }
                c.rot = base.rot + deg;
            } else {
                let t = i as f32;
                c.x = base.x + t * base.repeat_step[0];
                c.y = base.y + t * base.repeat_step[1];
                c.z = base.z + t * base.repeat_step[2];
            }
            repeated.push(c);
        }
    } else {
        repeated.push(one);
    }

    let mut out = repeated;
    for axis in ['x', 'y', 'z'] {
        if base.mirror.contains(axis) {
            let cur = std::mem::take(&mut out);
            for item in cur {
                let mut m = item.clone();
                match axis {
                    'x' => {
                        m.x = -m.x;
                        m.rot = -m.rot;
                        m.rz = -m.rz;
                    }
                    'y' => {
                        m.y = -m.y;
                        m.rx = -m.rx;
                        m.rz = -m.rz;
                    }
                    'z' => {
                        m.z = -m.z;
                        m.rot = -m.rot;
                        m.rx = -m.rx;
                    }
                    _ => {}
                }
                let same = m == item;
                out.push(item);
                if !same {
                    out.push(m);
                }
            }
        }
    }
    out
}

/// One step's own volume, positioned.
fn node_shape(n: &Node) -> Shape {
    let at = [n.x, n.y, n.z];
    if n.prim == "lathe" {
        let pts: Vec<[f32; 2]> = n.profile.chunks_exact(2).map(|c| [c[0], c[1]]).collect();
        return Shape::Lathe(Lathe { lathe: pts, at });
    }
    let prim = match n.prim.as_str() {
        "cube" => "box",
        "cyl" => "cylinder",
        other => other,
    };
    Shape::Prim(Prim {
        prim: prim.to_string(),
        at,
        rot: n.rot,
        rx: n.rx,
        rz: n.rz,
        r: n.r,
        size: (prim == "box" || prim == "ellipsoid").then_some([n.w, n.h, n.d]),
        h: n.h,
        r2: n.r2,
        rounded: n.round,
        axis: n.axis.clone(),
        shell: n.shell,
        bevel: n.bevel,
        displace: n.displace.clone(),
        displace_amp: n.displace_amp,
        displace_scale: n.displace_scale,
        seed: n.seed,
        taper: n.taper,
        twist: n.twist,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flat_op_sequence_folds_into_carved_parts() {
        let m: Model = serde_json::from_str(
            r#"{ "name": "bell",
                 "nodes": [
                   { "prim": "sphere", "r": 1.0, "y": 1.0 },
                   { "prim": "box", "mode": "cut", "w": 4, "h": 2, "d": 4, "y": 0.0 },
                   { "prim": "cylinder", "mode": "blend", "k": 0.2, "part": 1,
                     "r": 0.1, "h": 2.0, "y": 1.0 }
                 ],
                 "materials": [
                   { "name": "shell", "color": [0.8,0.7,0.3,1] },
                   { "name": "clapper" }
                 ] }"#,
        )
        .unwrap();
        m.validate().unwrap();
        let parts = m.resolve().unwrap();
        assert_eq!(parts.len(), 2, "two material groups → two parts");
        assert_eq!(parts[0].name, "shell");
        assert_eq!(parts[0].material.color[0], 0.8);
        // Part 0 is a cut group over the seed sphere.
        match &parts[0].shape {
            Shape::Group(g) => {
                assert_eq!(g.op, "cut");
                assert_eq!(g.parts.len(), 2);
            }
            other => panic!("expected a cut group, got {other:?}"),
        }
        // A single-step part is just its primitive (no wrapper).
        assert!(matches!(parts[1].shape, Shape::Prim(_)));
    }

    #[test]
    fn defaults_make_the_minimal_model_legal_and_bad_words_fail() {
        let m: Model = serde_json::from_str(r#"{ "nodes": [ { "prim": "sphere" } ] }"#).unwrap();
        m.validate().unwrap();
        let parts = m.resolve().unwrap();
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].material.uv, "auto", "PBR defaults are present");

        let bad: Model = serde_json::from_str(r#"{ "nodes": [ { "prim": "blob" } ] }"#).unwrap();
        assert!(bad.validate().is_err());
        let bad: Model =
            serde_json::from_str(r#"{ "nodes": [ { "prim": "sphere", "mode": "smoosh" } ] }"#)
                .unwrap();
        assert!(bad.validate().is_err());
        let bad: Model =
            serde_json::from_str(r#"{ "nodes": [ { "prim": "lathe", "profile": [0,0] } ] }"#)
                .unwrap();
        assert!(bad.validate().is_err());
    }

    #[test]
    fn mirror_repeat_and_presets_expand_while_default_json_stays_canonical() {
        // Default/zero fields are omitted on serialization so canonical JSON is unchanged.
        let minimal: Model = serde_json::from_str(r#"{ "nodes": [ { "prim": "sphere" } ] }"#).unwrap();
        let ser = serde_json::to_string(&minimal).unwrap();
        for absent in [
            "shell", "bevel", "displace", "taper", "twist", "mirror", "repeat", "sockets",
            "preset", "moss", "grime", "crease_angle",
        ] {
            assert!(!ser.contains(absent), "{absent} must not serialize when unset: {ser}");
        }

        // `mirror: "xz"` stamps 4 table legs; radial `repeat` stamps a ring of 6 pins.
        let m: Model = serde_json::from_str(
            r#"{
                "name": "stool",
                "nodes": [
                    { "prim": "cylinder", "r": 0.4, "h": 0.08, "y": 0.5 },
                    { "prim": "cylinder", "r": 0.04, "h": 0.5, "x": 0.25, "z": 0.25, "y": 0.25, "mirror": "xz" },
                    { "prim": "sphere", "r": 0.03, "y": 0.54, "repeat": 6, "repeat_r": 0.32 }
                ],
                "materials": [{ "preset": "walnut", "weathering": 0.3 }],
                "sockets": [{ "name": "seat", "ray": "top" }]
            }"#,
        )
        .unwrap();
        m.validate().unwrap();
        for p in PRESETS {
            let f = Finish {
                preset: (*p).to_string(),
                ..Default::default()
            };
            assert!(f.preset_texture().is_some(), "preset {p} synthesizes texture");
        }
    }
}
