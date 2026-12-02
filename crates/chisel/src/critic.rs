//! Automated geometric & physical critique for carved [`Built`] models.
//!
//! Gives autonomous agents structured, actionable feedback without spinning up
//! a physics engine: disconnected floating islands, ground-plane alignment,
//! static tipping stability (center-of-mass projection against the 2D convex
//! support footprint), sliver/degenerate triangle ratio, and UV stretch.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::model::Built;

/// Structured geometric & physical health report for a [`Built`] model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CritiqueReport {
    /// Connected vertex/AABB components hovering `> 0.015 m` above ground with
    /// no transitive overlap with grounded parts.
    pub floating_islands: usize,
    /// True when the model's lowest point sits within `±0.02 m` of `y = 0`.
    pub grounded: bool,
    /// True when the projected center of mass lies inside the ground support polygon.
    pub stable: bool,
    /// Signed distance (metres) from `[cx, cz]` to the support polygon boundary
    /// (`> 0` inside = safe margin to tipping; `< 0` outside = overhang distance).
    pub stability_margin: f32,
    /// Fraction of triangles that are zero-area or extreme needle slivers (`0..=1`).
    pub degenerate_ratio: f32,
    /// 95th-percentile UV anisotropy / stretch ratio (`1.0` = isometric).
    pub uv_stretch_p95: f32,
    /// Total triangle count across all parts.
    pub tri_count: usize,
    /// Overall model health score (`0..=100`).
    pub quality_score: u8,
    /// Human- and agent-readable diagnostic warnings.
    pub warnings: Vec<String>,
    /// Concrete parameter/coordinate adjustments an agent can apply directly.
    pub suggestions: Vec<String>,
    /// Area-weighted 3D center of mass `[cx, cy, cz]`.
    pub center_of_mass: [f32; 3],
    /// CCW 2D convex hull `[x, z]` of vertices touching the ground footprint.
    pub support_polygon: Vec<[f32; 2]>,
}

/// Analyze a [`Built`] model for physical grounding, static balance, connected
/// islands, mesh degeneracy, and UV distortion.
pub fn critique(built: &Built) -> CritiqueReport {
    let mut tri_count = 0usize;
    let mut degen_count = 0usize;
    let mut stretches: Vec<f32> = Vec::new();

    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut min_all = [f32::INFINITY; 3];
    let mut max_all = [f32::NEG_INFINITY; 3];

    let mut area_sum = 0.0f64;
    let mut com_acc = [0.0f64; 3];
    let mut vert_sum = [0.0f64; 3];
    let mut vert_total = 0usize;

    // Quantized position map -> global welded vertex id for topological island detection.
    let mut pos_to_id: HashMap<[i64; 3], usize> = HashMap::new();
    let mut comp_uf = DisjointSet::new(0);
    let mut id_pos: Vec<[f32; 3]> = Vec::new();

    for part in &built.parts {
        let m = &part.mesh;
        for &p in &m.positions {
            if !p[0].is_finite() || !p[1].is_finite() || !p[2].is_finite() {
                continue;
            }
            min_y = min_y.min(p[1]);
            max_y = max_y.max(p[1]);
            for c in 0..3 {
                min_all[c] = min_all[c].min(p[c]);
                max_all[c] = max_all[c].max(p[c]);
                vert_sum[c] += p[c] as f64;
            }
            vert_total += 1;
        }

        for tri in m.indices.chunks_exact(3) {
            let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
            if i0 >= m.positions.len() || i1 >= m.positions.len() || i2 >= m.positions.len() {
                continue;
            }
            tri_count += 1;
            let (p0, p1, p2) = (m.positions[i0], m.positions[i1], m.positions[i2]);
            let v0 = intern_vid(p0, &mut pos_to_id, &mut comp_uf, &mut id_pos);
            let v1 = intern_vid(p1, &mut pos_to_id, &mut comp_uf, &mut id_pos);
            let v2 = intern_vid(p2, &mut pos_to_id, &mut comp_uf, &mut id_pos);
            comp_uf.union(v0, v1);
            comp_uf.union(v1, v2);

            let e1 = sub3(p1, p0);
            let e2 = sub3(p2, p0);
            let e3 = sub3(p2, p1);
            let cr = cross3(e1, e2);
            let area2 = len3(cr);
            let area = 0.5 * area2;
            let max_edge = len3(e1).max(len3(e2)).max(len3(e3));

            if !area.is_finite() || area < 1e-9 || (max_edge > 1e-6 && area2 / max_edge < 1e-4 * max_edge) {
                degen_count += 1;
                continue;
            }

            let centroid = [
                (p0[0] + p1[0] + p2[0]) / 3.0,
                (p0[1] + p1[1] + p2[1]) / 3.0,
                (p0[2] + p1[2] + p2[2]) / 3.0,
            ];
            let w = area as f64;
            area_sum += w;
            for c in 0..3 {
                com_acc[c] += w * centroid[c] as f64;
            }

            // UV stretch from the singular values of the 3×2 surface-to-UV Jacobian.
            let uv0 = m.uvs.get(i0).copied().unwrap_or([0.0; 2]);
            let uv1 = m.uvs.get(i1).copied().unwrap_or([0.0; 2]);
            let uv2 = m.uvs.get(i2).copied().unwrap_or([0.0; 2]);
            let du1 = uv1[0] - uv0[0];
            let dv1 = uv1[1] - uv0[1];
            let du2 = uv2[0] - uv0[0];
            let dv2 = uv2[1] - uv0[1];
            let det_uv = du1 * dv2 - du2 * dv1;
            if det_uv.abs() < 1e-10 {
                stretches.push(25.0);
            } else {
                let inv = 1.0 / det_uv;
                let ju = [
                    (e1[0] * dv2 - e2[0] * dv1) * inv,
                    (e1[1] * dv2 - e2[1] * dv1) * inv,
                    (e1[2] * dv2 - e2[2] * dv1) * inv,
                ];
                let jv = [
                    (e2[0] * du1 - e1[0] * du2) * inv,
                    (e2[1] * du1 - e1[1] * du2) * inv,
                    (e2[2] * du1 - e1[2] * du2) * inv,
                ];
                let g11 = dot3(ju, ju);
                let g22 = dot3(jv, jv);
                let g12 = dot3(ju, jv);
                let trace = g11 + g22;
                let disc = ((g11 - g22).powi(2) + 4.0 * g12 * g12).sqrt();
                let lmax = 0.5 * (trace + disc);
                let lmin = (0.5 * (trace - disc)).max(1e-10);
                let ratio = (lmax / lmin).sqrt().clamp(1.0, 50.0);
                stretches.push(ratio);
            }
        }
    }

    if tri_count == 0 || vert_total == 0 || !min_y.is_finite() {
        return CritiqueReport {
            floating_islands: 0,
            grounded: false,
            stable: false,
            stability_margin: 0.0,
            degenerate_ratio: 1.0,
            uv_stretch_p95: 1.0,
            tri_count: 0,
            quality_score: 0,
            warnings: vec!["model produced zero triangles".into()],
            suggestions: vec!["Check that carving steps leave positive volume (cuts may have removed the entire seed).".into()],
            center_of_mass: [0.0; 3],
            support_polygon: Vec::new(),
        };
    }

    let center_of_mass = if area_sum > 1e-12 {
        [
            (com_acc[0] / area_sum) as f32,
            (com_acc[1] / area_sum) as f32,
            (com_acc[2] / area_sum) as f32,
        ]
    } else {
        [
            (vert_sum[0] / vert_total as f64) as f32,
            (vert_sum[1] / vert_total as f64) as f32,
            (vert_sum[2] / vert_total as f64) as f32,
        ]
    };

    let grounded = min_y.abs() <= 0.02;

    // Group welded vertices into topological components and compute each component's AABB.
    let mut root_to_box: HashMap<usize, ([f32; 3], [f32; 3])> = HashMap::new();
    for (vid, &p) in id_pos.iter().enumerate() {
        let r = comp_uf.find(vid);
        let entry = root_to_box
            .entry(r)
            .or_insert(([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]));
        for c in 0..3 {
            entry.0[c] = entry.0[c].min(p[c]);
            entry.1[c] = entry.1[c].max(p[c]);
        }
    }
    let boxes: Vec<([f32; 3], [f32; 3])> = root_to_box.into_values().collect();
    let n_comp = boxes.len();
    let mut aabb_uf = DisjointSet::new(n_comp);
    let touch_tol = 0.015f32;
    for i in 0..n_comp {
        for j in (i + 1)..n_comp {
            if aabb_overlap(boxes[i], boxes[j], touch_tol) {
                aabb_uf.union(i, j);
            }
        }
    }

    // Aggregate super-clusters connected via touching/overlapping AABBs.
    let mut cluster_boxes: HashMap<usize, ([f32; 3], [f32; 3])> = HashMap::new();
    for (i, &(bmin, bmax)) in boxes.iter().enumerate() {
        let r = aabb_uf.find(i);
        let entry = cluster_boxes
            .entry(r)
            .or_insert(([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]));
        for c in 0..3 {
            entry.0[c] = entry.0[c].min(bmin[c]);
            entry.1[c] = entry.1[c].max(bmax[c]);
        }
    }

    let mut floating_islands = 0usize;
    let mut highest_floating_y = 0.0f32;
    for (cmin, _cmax) in cluster_boxes.values() {
        // Hovering > 0.015 m above y = 0 (and not connected to any grounded cluster).
        if cmin[1] > 0.015 {
            floating_islands += 1;
            highest_floating_y = highest_floating_y.max(cmin[1]);
        }
    }

    // 2D support polygon from vertices near `min_y`.
    let height = (max_y - min_y).max(1e-3);
    let foot_tol = (height * 0.04).clamp(0.015, 0.06);
    let mut foot_pts: Vec<[f32; 2]> = Vec::new();
    for part in &built.parts {
        for &p in &part.mesh.positions {
            if p[1] <= min_y + foot_tol {
                foot_pts.push([p[0], p[2]]);
            }
        }
    }
    let support_polygon = convex_hull_2d(&foot_pts);
    let com_xz = [center_of_mass[0], center_of_mass[2]];
    let stability_margin = polygon_signed_margin(&support_polygon, com_xz);
    let stable = stability_margin >= 0.0;

    let degenerate_ratio = degen_count as f32 / tri_count.max(1) as f32;
    stretches.sort_by(|a, b| a.total_cmp(b));
    let uv_stretch_p95 = if stretches.is_empty() {
        1.0
    } else {
        let idx = ((stretches.len() - 1) * 95) / 100;
        stretches[idx]
    };

    // Synthesize score, warnings, and concrete suggestions.
    let mut score = 100i32;
    let mut warnings = Vec::new();
    let mut suggestions = Vec::new();

    if !grounded {
        score -= 18;
        warnings.push(format!(
            "model base sits at y = {min_y:.3} m instead of ground plane y = 0.000 m"
        ));
        suggestions.push(format!(
            "Offset node `y` positions by {:+.3} m so `min_y` rests on y = 0.",
            -min_y
        ));
    }

    if floating_islands > 0 {
        score -= (25 * floating_islands as i32).min(50);
        warnings.push(format!(
            "{floating_islands} disconnected floating island(s) hovering above ground (lowest gap {highest_floating_y:.3} m)"
        ));
        suggestions.push(format!(
            "Lower floating part(s) (around y >= {highest_floating_y:.2} m) or add a connecting strut/blend to a grounded base."
        ));
    }

    if !stable {
        score -= 25;
        warnings.push(format!(
            "static tip-over risk: CoM [{:.3}, {:.3}] overhangs support footprint by {:.3} m",
            com_xz[0],
            com_xz[1],
            -stability_margin
        ));
        let foot_center = polygon_centroid(&support_polygon);
        suggestions.push(format!(
            "Widen the base footprint by at least {:.2} m or recenter upper mass toward [{:.2}, {:.2}].",
            (-stability_margin + 0.04).max(0.05),
            foot_center[0],
            foot_center[1]
        ));
    } else if stability_margin < 0.02 * height.max(0.25) {
        score -= 8;
        warnings.push(format!(
            "narrow stability margin ({stability_margin:.3} m for {height:.2} m tall model)"
        ));
        suggestions.push(
            "Increase base plinth width/radius slightly to improve tipping resistance.".into(),
        );
    }

    if degenerate_ratio > 0.03 {
        score -= ((degenerate_ratio * 200.0).round() as i32).min(20);
        warnings.push(format!(
            "{:.1}% degenerate sliver triangles detected",
            degenerate_ratio * 100.0
        ));
        suggestions.push(
            "Avoid coplanar boolean cuts (extend cutter shapes slightly past faces) or raise part `resolution`.".into(),
        );
    }

    if uv_stretch_p95 > 3.5 {
        score -= 10;
        warnings.push(format!(
            "high 95th-percentile UV stretch ({uv_stretch_p95:.2}x)"
        ));
        suggestions.push(
            "Set material `\"uv\": \"box\"` or `\"triplanar\": 0.5` on heavily carved parts.".into(),
        );
    }

    CritiqueReport {
        floating_islands,
        grounded,
        stable,
        stability_margin,
        degenerate_ratio,
        uv_stretch_p95,
        tri_count,
        quality_score: score.clamp(0, 100) as u8,
        warnings,
        suggestions,
        center_of_mass,
        support_polygon,
    }
}

struct DisjointSet {
    parent: Vec<usize>,
}

fn intern_vid(
    p: [f32; 3],
    pos_to_id: &mut HashMap<[i64; 3], usize>,
    comp_uf: &mut DisjointSet,
    id_pos: &mut Vec<[f32; 3]>,
) -> usize {
    let key = [
        (p[0] * 2000.0).round() as i64,
        (p[1] * 2000.0).round() as i64,
        (p[2] * 2000.0).round() as i64,
    ];
    if let Some(&id) = pos_to_id.get(&key) {
        id
    } else {
        let id = comp_uf.push();
        pos_to_id.insert(key, id);
        id_pos.push(p);
        id
    }
}

impl DisjointSet {
    fn new(n: usize) -> Self {
        Self {
            parent: (0..n).collect(),
        }
    }
    fn push(&mut self) -> usize {
        let id = self.parent.len();
        self.parent.push(id);
        id
    }
    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            let gp = self.parent[self.parent[x]];
            self.parent[x] = gp;
            x = gp;
        }
        x
    }
    fn union(&mut self, a: usize, b: usize) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra != rb {
            self.parent[rb] = ra;
        }
    }
}

fn aabb_overlap(a: ([f32; 3], [f32; 3]), b: ([f32; 3], [f32; 3]), pad: f32) -> bool {
    for c in 0..3 {
        if a.1[c] + pad < b.0[c] || b.1[c] + pad < a.0[c] {
            return false;
        }
    }
    true
}

fn cross2(o: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

/// Andrew's monotone chain 2D convex hull (CCW in `(x, z)`).
fn convex_hull_2d(pts: &[[f32; 2]]) -> Vec<[f32; 2]> {
    if pts.is_empty() {
        return Vec::new();
    }
    let mut sorted: Vec<[f32; 2]> = pts.to_vec();
    sorted.sort_by(|a, b| a[0].total_cmp(&b[0]).then_with(|| a[1].total_cmp(&b[1])));
    sorted.dedup_by(|a, b| (a[0] - b[0]).abs() < 1e-5 && (a[1] - b[1]).abs() < 1e-5);
    if sorted.len() <= 2 {
        return sorted;
    }
    let mut lower: Vec<[f32; 2]> = Vec::new();
    for &p in &sorted {
        while lower.len() >= 2 && cross2(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 0.0 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper: Vec<[f32; 2]> = Vec::new();
    for &p in sorted.iter().rev() {
        while upper.len() >= 2 && cross2(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 0.0 {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

fn point_seg_dist(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let ab = [b[0] - a[0], b[1] - a[1]];
    let len2 = ab[0] * ab[0] + ab[1] * ab[1];
    if len2 < 1e-12 {
        return ((p[0] - a[0]).powi(2) + (p[1] - a[1]).powi(2)).sqrt();
    }
    let t = (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / len2).clamp(0.0, 1.0);
    let proj = [a[0] + ab[0] * t, a[1] + ab[1] * t];
    ((p[0] - proj[0]).powi(2) + (p[1] - proj[1]).powi(2)).sqrt()
}

fn polygon_signed_margin(hull: &[[f32; 2]], p: [f32; 2]) -> f32 {
    match hull.len() {
        0 => -1.0,
        1 => -(((p[0] - hull[0][0]).powi(2) + (p[1] - hull[0][1]).powi(2))
            .sqrt()
            .max(0.005)),
        2 => -(point_seg_dist(p, hull[0], hull[1]).max(0.005)),
        n => {
            // Check twice-area of hull so near-collinear degeneracies don't masquerade as polygons.
            let mut area2 = 0.0f32;
            for i in 0..n {
                let a = hull[i];
                let b = hull[(i + 1) % n];
                area2 += a[0] * b[1] - b[0] * a[1];
            }
            if area2.abs() < 1e-6 {
                let mut dmin = f32::INFINITY;
                for i in 0..n {
                    dmin = dmin.min(point_seg_dist(p, hull[i], hull[(i + 1) % n]));
                }
                return -dmin.max(0.005);
            }
            let mut inside = true;
            let mut min_inward = f32::INFINITY;
            let mut min_boundary = f32::INFINITY;
            for i in 0..n {
                let a = hull[i];
                let b = hull[(i + 1) % n];
                let edge_len = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt().max(1e-9);
                let signed = cross2(a, b, p) / edge_len;
                if signed < -1e-6 {
                    inside = false;
                }
                min_inward = min_inward.min(signed);
                min_boundary = min_boundary.min(point_seg_dist(p, a, b));
            }
            if inside {
                min_inward.max(0.0)
            } else {
                -min_boundary
            }
        }
    }
}

fn polygon_centroid(hull: &[[f32; 2]]) -> [f32; 2] {
    if hull.is_empty() {
        return [0.0, 0.0];
    }
    let mut s = [0.0f32; 2];
    for p in hull {
        s[0] += p[0];
        s[1] += p[1];
    }
    [s[0] / hull.len() as f32, s[1] / hull.len() as f32]
}

fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn len3(a: [f32; 3]) -> f32 {
    dot3(a, a).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;
    use infinite_manifest::model::Model;

    #[test]
    fn detects_grounded_stable_model_vs_floating_and_toppling() {
        let good: Model = serde_json::from_str(
            r#"{
                "name": "plinth",
                "nodes": [
                    { "prim": "box", "w": 1.0, "h": 0.6, "d": 1.0, "y": 0.3 }
                ]
            }"#,
        )
        .unwrap();
        let r_good = critique(&crate::model::build(&good).unwrap());
        assert!(r_good.grounded, "sits on y=0");
        assert_eq!(r_good.floating_islands, 0);
        assert!(r_good.stable && r_good.stability_margin > 0.4);
        assert!(r_good.quality_score >= 90);

        // Detached floating sphere hovering at y = 1.5 above a grounded base.
        let floating: Model = serde_json::from_str(
            r#"{
                "name": "floating_orb",
                "nodes": [
                    { "prim": "box", "w": 1.0, "h": 0.4, "d": 1.0, "y": 0.2 },
                    { "prim": "sphere", "part": 1, "r": 0.2, "y": 1.5 }
                ]
            }"#,
        )
        .unwrap();
        let r_float = critique(&crate::model::build(&floating).unwrap());
        assert!(r_float.grounded);
        assert_eq!(r_float.floating_islands, 1);
        assert!(!r_float.suggestions.is_empty());

        // Cantilevered heavy overhang that tips past its narrow foot.
        let topple: Model = serde_json::from_str(
            r#"{
                "name": "cantilever",
                "nodes": [
                    { "prim": "box", "w": 0.2, "h": 1.0, "d": 0.2, "y": 0.5 },
                    { "prim": "box", "w": 1.6, "h": 0.8, "d": 1.2, "x": 1.0, "y": 1.2 }
                ]
            }"#,
        )
        .unwrap();
        let r_topple = critique(&crate::model::build(&topple).unwrap());
        assert!(!r_topple.stable, "overhanging mass must fail stability");
        assert!(r_topple.stability_margin < 0.0);
        assert!(r_topple.quality_score < r_good.quality_score);
    }
}
