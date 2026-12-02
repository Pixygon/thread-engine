//! GLB export — carved shapes as standard glTF 2.0 binaries.
//!
//! A creation shouldn't be trapped in its editor: `write_glb` packs a meshed
//! [`crate::MeshData`] (positions, normals, UVs, tangents, indices) and an
//! optionally baked PBR set ([`crate::texture::Baked`], embedded as PNGs)
//! into one self-contained `.glb` any tool opens — Blender, Unity, a web
//! viewer, another Thread browser. The exporter mirrors the loader's
//! conventions (CCW-outside winding, glTF ORM packing), and the round-trip is
//! tested against the engine's own glTF reader.

use std::io::Cursor;

use crate::texture::Baked;
use crate::MeshData;

/// One mesh entry of an exported scene.
pub struct SceneMesh<'a> {
    pub name: String,
    pub mesh: &'a MeshData,
    pub baked: Option<&'a Baked>,
    /// Flat base color factor (used alone when no baked maps; multiplies when
    /// there are — the same semantics the browser renders).
    pub base_color: [f32; 4],
    /// Glow strength; >0 writes an `emissiveFactor` (and the strength
    /// extension when it exceeds 1) so the glow survives the export.
    pub emissive: f32,
    /// Leaves and thin cards render both faces; solid parts cull the back.
    pub double_sided: bool,
    /// Clearcoat, sheen, glass… written as the glTF material extensions.
    pub finish: crate::model::Finish,
}

/// One placed node of an exported scene (TRS, glTF conventions).
pub struct SceneNode {
    pub name: String,
    /// Index into the meshes slice.
    pub mesh: usize,
    pub translation: [f32; 3],
    /// Quaternion `[x y z w]`.
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

/// Pack a single mesh (+ optional baked material) into a binary glTF.
pub fn write_glb(mesh: &MeshData, baked: Option<&Baked>, name: &str) -> Result<Vec<u8>, String> {
    write_glb_scene(
        &[SceneMesh {
            name: name.into(),
            mesh,
            baked,
            base_color: [1.0; 4],
            emissive: 0.0,
            finish: Default::default(), double_sided: false,
        }],
        &[SceneNode {
            name: name.into(),
            mesh: 0,
            translation: [0.0; 3],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0; 3],
        }],
    )
}

/// Pack a whole scene — many meshes, many placed nodes — into one `.glb`.
/// Meshes are shared across nodes (instancing by reference, the glTF way).
pub fn write_glb_scene(meshes: &[SceneMesh], nodes: &[SceneNode]) -> Result<Vec<u8>, String> {
    let mut bin: Vec<u8> = Vec::new();
    let mut views: Vec<serde_json::Value> = Vec::new();
    let mut push_view = |bin: &mut Vec<u8>, bytes: &[u8]| -> usize {
        while bin.len() % 4 != 0 {
            bin.push(0);
        }
        let offset = bin.len();
        bin.extend_from_slice(bytes);
        views.push(serde_json::json!({
            "buffer": 0, "byteOffset": offset, "byteLength": bytes.len(),
        }));
        views.len() - 1
    };

    let f32s = |v: &[f32]| -> Vec<u8> { v.iter().flat_map(|f| f.to_le_bytes()).collect() };
    let mut accessors: Vec<serde_json::Value> = Vec::new();
    let mut images: Vec<serde_json::Value> = Vec::new();
    let mut textures: Vec<serde_json::Value> = Vec::new();
    let mut materials: Vec<serde_json::Value> = Vec::new();
    let mut used: std::collections::BTreeSet<&'static str> = std::collections::BTreeSet::new();
    let mut gltf_meshes: Vec<serde_json::Value> = Vec::new();

    for sm in meshes {
        let mesh = sm.mesh;
        let iv = push_view(
            &mut bin,
            &mesh
                .indices
                .iter()
                .flat_map(|i| i.to_le_bytes())
                .collect::<Vec<_>>(),
        );
        let pv = push_view(
            &mut bin,
            &f32s(&mesh.positions.iter().flatten().copied().collect::<Vec<_>>()),
        );
        let nv = push_view(
            &mut bin,
            &f32s(&mesh.normals.iter().flatten().copied().collect::<Vec<_>>()),
        );
        let uv = push_view(
            &mut bin,
            &f32s(&mesh.uvs.iter().flatten().copied().collect::<Vec<_>>()),
        );
        let tv = push_view(
            &mut bin,
            &f32s(&mesh.tangents.iter().flatten().copied().collect::<Vec<_>>()),
        );
        let cv = push_view(
            &mut bin,
            &f32s(&mesh.colors.iter().flatten().copied().collect::<Vec<_>>()),
        );
        // TEXCOORD_1..3 only when the mesh has one per vertex; otherwise the
        // attribute is simply absent, as it always was.
        let extra: Vec<(u32, usize)> = [(1u32, &mesh.uv2), (2, &mesh.uv3), (3, &mesh.uv4)]
            .into_iter()
            .filter(|(_, set)| !set.is_empty() && set.len() == mesh.positions.len())
            .map(|(n, set)| (n, push_view(&mut bin, &f32s(&set.iter().flatten().copied().collect::<Vec<_>>()))))
            .collect();

        // Position bounds (required by the spec for POSITION accessors).
        let mut pmin = [f32::INFINITY; 3];
        let mut pmax = [f32::NEG_INFINITY; 3];
        for p in &mesh.positions {
            for c in 0..3 {
                pmin[c] = pmin[c].min(p[c]);
                pmax[c] = pmax[c].max(p[c]);
            }
        }
        let vcount = mesh.positions.len();
        let a0 = accessors.len();
        accessors.push(serde_json::json!({ "bufferView": iv, "componentType": 5125, "count": mesh.indices.len(), "type": "SCALAR" }));
        accessors.push(serde_json::json!({ "bufferView": pv, "componentType": 5126, "count": vcount, "type": "VEC3", "min": pmin, "max": pmax }));
        accessors.push(serde_json::json!({ "bufferView": nv, "componentType": 5126, "count": vcount, "type": "VEC3" }));
        accessors.push(serde_json::json!({ "bufferView": uv, "componentType": 5126, "count": vcount, "type": "VEC2" }));
        accessors.push(serde_json::json!({ "bufferView": tv, "componentType": 5126, "count": vcount, "type": "VEC4" }));
        accessors.push(serde_json::json!({ "bufferView": cv, "componentType": 5126, "count": vcount, "type": "VEC4" }));
        let mut attributes = serde_json::json!({ "POSITION": a0 + 1, "NORMAL": a0 + 2, "TEXCOORD_0": a0 + 3,
                                                 "TANGENT": a0 + 4, "COLOR_0": a0 + 5 });
        for (n, view) in extra {
            accessors.push(serde_json::json!({ "bufferView": view, "componentType": 5126, "count": vcount, "type": "VEC2" }));
            attributes[format!("TEXCOORD_{n}")] = serde_json::json!(accessors.len() - 1);
        }

        // The complete PBR set, glTF-canonical: base color, the ORM texture
        // read twice (metallicRoughness takes G/B, occlusion takes R — the
        // standard packing every engine expects), a tangent-space normal map,
        // and emissive. Nothing here needs an artist to finish it.
        let emissive_rgb = if sm.emissive > 0.0 {
            let e = sm.emissive.min(1.0);
            [
                sm.base_color[0] * e,
                sm.base_color[1] * e,
                sm.base_color[2] * e,
            ]
        } else {
            [0.0, 0.0, 0.0]
        };
        let material = if let Some(b) = sm.baked {
            let mut tex_indices = Vec::new();
            for rgba in [&b.albedo, &b.orm, &b.normal] {
                let img = image::RgbaImage::from_raw(b.size, b.size, rgba.to_vec())
                    .ok_or("bad baked buffer size")?;
                let mut out = Cursor::new(Vec::new());
                img.write_to(&mut out, image::ImageFormat::Png)
                    .map_err(|e| e.to_string())?;
                let view = push_view(&mut bin, &out.into_inner());
                images.push(serde_json::json!({
                    "bufferView": view, "mimeType": "image/png", "name": format!("{}-{}", sm.name, images.len()),
                }));
                textures.push(serde_json::json!({ "sampler": 0, "source": images.len() - 1 }));
                tex_indices.push(textures.len() - 1);
            }
            let mut mat = serde_json::json!({
                "name": sm.name,
                "pbrMetallicRoughness": {
                    "baseColorFactor": sm.base_color,
                    "baseColorTexture": { "index": tex_indices[0] },
                    "metallicRoughnessTexture": { "index": tex_indices[1] },
                    "metallicFactor": sm.finish.metallic.map(|v| v.clamp(0.0, 1.0)).unwrap_or(1.0),
                    "roughnessFactor": sm.finish.roughness.map(|v| v.clamp(0.0, 1.0)).unwrap_or(1.0),
                },
                "occlusionTexture": { "index": tex_indices[1], "strength": 1.0 },
                "normalTexture": { "index": tex_indices[2], "scale": 1.0 },
                "emissiveFactor": emissive_rgb,
                "doubleSided": sm.double_sided,
            });
            if sm.emissive > 1.0 {
                mat["extensions"] = serde_json::json!({
                    "KHR_materials_emissive_strength": { "emissiveStrength": sm.emissive },
                });
            }
            // A base colour map with holes in it is a cutout — an impostor's
            // atlas, a leaf card — and says so, or every engine fills the holes.
            if b.albedo.chunks_exact(4).any(|px| px[3] < 250) {
                mat["alphaMode"] = serde_json::json!("MASK");
                mat["alphaCutoff"] = serde_json::json!(0.5);
            }
            mat
        } else {
            serde_json::json!({
                "name": sm.name,
                "pbrMetallicRoughness": {
                    "baseColorFactor": sm.base_color,
                    "metallicFactor": sm.finish.metallic.map(|v| v.clamp(0.0, 1.0)).unwrap_or(0.0),
                    "roughnessFactor": sm.finish.roughness.map(|v| v.clamp(0.0, 1.0)).unwrap_or(1.0),
                },
                "emissiveFactor": emissive_rgb,
                "doubleSided": sm.double_sided,
            })
        };
        let mut material = material;
        if sm.emissive > 1.0 && material.get("extensions").is_none() {
            material["extensions"] = serde_json::json!({ "KHR_materials_emissive_strength": { "emissiveStrength": sm.emissive } });
        }
        add_finish(&mut material, &sm.finish, sm.base_color, &mut used);
        materials.push(material);
        gltf_meshes.push(serde_json::json!({
            "name": sm.name,
            "primitives": [{
                "attributes": attributes,
                "indices": a0,
                "material": materials.len() - 1,
            }],
        }));
    }

    let gltf_nodes: Vec<serde_json::Value> = nodes
        .iter()
        .map(|n| {
            serde_json::json!({
                "name": n.name, "mesh": n.mesh,
                "translation": n.translation, "rotation": n.rotation, "scale": n.scale,
            })
        })
        .collect();
    let uses_emissive_strength = meshes.iter().any(|m| m.emissive > 1.0);
    let mut ext_used: Vec<&str> = used.into_iter().collect();
    if uses_emissive_strength { ext_used.push("KHR_materials_emissive_strength"); }
    ext_used.sort();
    ext_used.dedup();
    let json = serde_json::json!({
        "asset": { "version": "2.0", "generator": "chisel (the Thread)" },
        "extensionsUsed": ext_used,
        "scene": 0,
        "scenes": [{ "nodes": (0..nodes.len()).collect::<Vec<_>>() }],
        "nodes": gltf_nodes,
        "meshes": gltf_meshes,
        "materials": materials,
        "samplers": [{ "wrapS": 10497, "wrapT": 10497 }],
        "images": images,
        "textures": textures,
        "accessors": accessors,
        "bufferViews": views,
        "buffers": [{ "byteLength": bin.len() }],
    });

    // GLB container: header + JSON chunk (space-padded) + BIN chunk (zero-padded).
    let mut json_bytes = serde_json::to_vec(&json).map_err(|e| e.to_string())?;
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    Ok(out)
}

/// Write a part's finish as the standard glTF material extensions, so three.js,
/// Unity's glTFast and Blender all show the lacquer, the cloth and the glass.
/// Nothing is written for a plain finish: old exports stay byte-identical.
fn add_finish(mat: &mut serde_json::Value, f: &crate::model::Finish, base: [f32; 4], used: &mut std::collections::BTreeSet<&'static str>) {
    let mut ext = mat.get("extensions").cloned().unwrap_or_else(|| serde_json::json!({}));
    let unit = |v: f32| v.clamp(0.0, 1.0);
    if let Some(c) = f.clearcoat.filter(|c| *c > 0.0) {
        ext["KHR_materials_clearcoat"] = serde_json::json!({ "clearcoatFactor": unit(c), "clearcoatRoughnessFactor": unit(f.clearcoat_roughness.unwrap_or(0.1)) });
        used.insert("KHR_materials_clearcoat");
    }
    if let Some(s) = f.sheen.filter(|s| *s > 0.0) {
        // The sheen takes the part's own colour, lifted toward white (cloth catches light paler than it is).
        let tint = |c: f32| unit(c + (1.0 - c) * 0.5) * unit(s);
        ext["KHR_materials_sheen"] = serde_json::json!({ "sheenColorFactor": [tint(base[0]), tint(base[1]), tint(base[2])], "sheenRoughnessFactor": unit(f.sheen_roughness.unwrap_or(0.5)) });
        used.insert("KHR_materials_sheen");
    }
    if let Some(t) = f.transmission.filter(|t| *t > 0.0) {
        ext["KHR_materials_transmission"] = serde_json::json!({ "transmissionFactor": unit(t) });
        used.insert("KHR_materials_transmission");
        let mut vol = serde_json::json!({ "thicknessFactor": f.thickness.unwrap_or(0.3).max(0.0) });
        if let Some(d) = f.attenuation_distance.filter(|d| *d > 0.0) { vol["attenuationDistance"] = serde_json::json!(d); }
        let ac = f.attenuation_color.unwrap_or([base[0], base[1], base[2]]);
        if f.attenuation_distance.is_some() || f.attenuation_color.is_some() { vol["attenuationColor"] = serde_json::json!([unit(ac[0]), unit(ac[1]), unit(ac[2])]); }
        ext["KHR_materials_volume"] = vol;
        used.insert("KHR_materials_volume");
    }
    if let Some(i) = f.ior.filter(|i| *i >= 1.0) {
        ext["KHR_materials_ior"] = serde_json::json!({ "ior": i });
        used.insert("KHR_materials_ior");
    }
    if ext.as_object().is_some_and(|o| !o.is_empty()) {
        mat["extensions"] = ext;
    }
}


#[cfg(test)]
mod tests {
    #[test]
    fn texcoord_1_is_written_only_when_every_vertex_has_one() {
        use crate::model::{Built, BuiltPart};
        let mut m = crate::builtin::cube();
        let plain = Built { name: "plain".into(), parts: vec![BuiltPart { name: "p".into(), mesh: m.clone(), baked: None, color: [1.0; 4], emissive: 0.0, finish: Default::default(), double_sided: false }] };
        let glb = crate::model::export_glb(&plain).unwrap();
        assert!(!String::from_utf8_lossy(&glb).contains("TEXCOORD_1"), "no second UV set unless asked");
        m.uv2 = m.positions.iter().map(|_| [3.0, 7.0]).collect();
        let named = Built { name: "named".into(), parts: vec![BuiltPart { name: "p".into(), mesh: m.clone(), baked: None, color: [1.0; 4], emissive: 0.0, finish: Default::default(), double_sided: false }] };
        let glb = crate::model::export_glb(&named).unwrap();
        assert!(String::from_utf8_lossy(&glb).contains("TEXCOORD_1"));
        m.uv3 = m.positions.iter().map(|_| [0.5, 0.25]).collect();
        m.uv4 = m.positions.iter().map(|_| [1.0, 0.0]).collect();
        let windy = Built { name: "windy".into(), parts: vec![BuiltPart { name: "p".into(), mesh: m.clone(), baked: None, color: [1.0; 4], emissive: 0.0, finish: Default::default(), double_sided: false }] };
        let text = String::from_utf8_lossy(&crate::model::export_glb(&windy).unwrap()).to_string();
        assert!(text.contains("TEXCOORD_2") && text.contains("TEXCOORD_3"), "the wind rides in TEXCOORD_2/3");
        m.uv3.clear();
        m.uv4.clear();
        // Half-filled is not filled: the attribute stays out rather than lying.
        m.uv2.truncate(m.positions.len() / 2);
        let half = Built { name: "half".into(), parts: vec![BuiltPart { name: "p".into(), mesh: m, baked: None, color: [1.0; 4], emissive: 0.0, finish: Default::default(), double_sided: false }] };
        let glb = crate::model::export_glb(&half).unwrap();
        assert!(!String::from_utf8_lossy(&glb).contains("TEXCOORD_1"));
    }
}
