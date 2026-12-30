//! Topology analysis of a baked TMDL mesh (issue #392).
//!
//! Runs after the bake on `trino_core::Mesh`, so it works on any glTF, GLB or
//! `.prim.ron` — authored in Blender or downloaded. Vertices are welded by
//! position first (hard edges and UV seams split vertices in glTF and would
//! otherwise look like holes), with an exact spatial grid that merges across
//! cell borders in O(n log n).

use std::collections::{BTreeMap, BTreeSet};

use trino_core::Mesh;

/// Validation profile for mesh topology (`--profile` / manifest `topology.profile`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Profile {
    /// PC/Web bending character: every check but the two-sided cards is an
    /// error, slivers too.
    Bends,
    /// N64/3DS rigid-part character: separate parts (islands) are fine, and so
    /// is an open border hidden inside another part. Slivers are warnings.
    Rigid,
    /// Anything that does not bend: holes, extra islands and doubled triangles
    /// are errors, the other checks warnings.
    Prop,
}

impl Profile {
    pub const ALL: [Profile; 3] = [Profile::Bends, Profile::Rigid, Profile::Prop];

    pub fn as_str(self) -> &'static str {
        match self {
            Profile::Bends => "bends",
            Profile::Rigid => "rigid",
            Profile::Prop => "prop",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "bends" => Some(Profile::Bends),
            "rigid" => Some(Profile::Rigid),
            "prop" => Some(Profile::Prop),
            _ => None,
        }
    }

    pub fn valid_list() -> &'static str {
        "bends, rigid, prop"
    }
}

/// Every topology check name accepted in `manifest.toml` `topology.allow` and
/// reported in `Finding::check`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Check {
    OpenBorders,
    NonManifoldEdges,
    Islands,
    Slivers,
    DoubledTriangles,
    TwoSidedTriangles,
    InconsistentOrientation,
}

impl Check {
    pub const ALL: [Check; 7] = [
        Check::OpenBorders,
        Check::NonManifoldEdges,
        Check::Islands,
        Check::Slivers,
        Check::DoubledTriangles,
        Check::TwoSidedTriangles,
        Check::InconsistentOrientation,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Check::OpenBorders => "open-borders",
            Check::NonManifoldEdges => "non-manifold-edges",
            Check::Islands => "islands",
            Check::Slivers => "slivers",
            Check::DoubledTriangles => "doubled-triangles",
            Check::TwoSidedTriangles => "two-sided-triangles",
            Check::InconsistentOrientation => "inconsistent-orientation",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "open-borders" => Some(Check::OpenBorders),
            "non-manifold-edges" => Some(Check::NonManifoldEdges),
            "islands" => Some(Check::Islands),
            "slivers" => Some(Check::Slivers),
            "doubled-triangles" => Some(Check::DoubledTriangles),
            "two-sided-triangles" => Some(Check::TwoSidedTriangles),
            "inconsistent-orientation" => Some(Check::InconsistentOrientation),
            _ => None,
        }
    }

    pub fn valid_list() -> &'static str {
        "open-borders, non-manifold-edges, islands, slivers, doubled-triangles, \
         two-sided-triangles, inconsistent-orientation"
    }
}

/// Severity of a topology finding under the active [`Profile`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// Violates the active profile (fails `--strict` unless allowed).
    Error,
    /// Softer finding (e.g. two-sided card, or sliver on `prop`/`rigid`).
    Warning,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
    }
}

/// Optional `[models.<name>] topology = { ... }` manifest table (read by
/// `model inspect` only; never changes baked bytes or the bake record).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TopologyDecl {
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub allow: Vec<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

/// Validated [`TopologyDecl`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TopologyConfig {
    pub profile: Option<Profile>,
    pub allow: Vec<Check>,
    pub reason: Option<String>,
}

impl TopologyDecl {
    /// Validate profile, check names and mandatory reason when `allow` is
    /// non-empty. Errors always name `model`.
    pub fn validate(&self, model: &str) -> Result<TopologyConfig, String> {
        let profile = match self.profile.as_deref() {
            None => None,
            Some(p) => Some(Profile::parse(p).ok_or_else(|| {
                format!(
                    "model `{model}`: unknown topology profile `{p}` (valid: {})",
                    Profile::valid_list()
                )
            })?),
        };
        let mut allow = Vec::with_capacity(self.allow.len());
        for name in &self.allow {
            let check = Check::parse(name).ok_or_else(|| {
                format!(
                    "model `{model}`: unknown topology check `{name}` (valid: {})",
                    Check::valid_list()
                )
            })?;
            if !allow.contains(&check) {
                allow.push(check);
            }
        }
        let reason = self
            .reason
            .as_deref()
            .map(str::trim)
            .filter(|r| !r.is_empty())
            .map(String::from);
        if !allow.is_empty() && reason.is_none() {
            return Err(format!(
                "model `{model}`: topology `allow` is non-empty, so `reason` is mandatory"
            ));
        }
        Ok(TopologyConfig {
            profile,
            allow,
            reason,
        })
    }
}

/// Wrapper for [`ModelDecl::topology`](crate::manifest::ModelDecl) whose
/// `Debug` output is constant so editing `topology` never alters the bake
/// record's settings hash (`docs/adr/0064-bake-record.md`).
///
/// Holds the raw table: [`config`](Self::config) reads it, so that a wrong key
/// or type is reported with the model's name, which a TOML error lacks.
#[derive(Clone, Default, PartialEq, serde::Deserialize)]
#[serde(transparent)]
pub struct InspectTopology(Option<toml::Value>);

impl InspectTopology {
    /// The validated table of `model`, the defaults when it has none.
    pub fn config(&self, model: &str) -> Result<TopologyConfig, String> {
        let Some(value) = &self.0 else {
            return Ok(TopologyConfig::default());
        };
        let decl: TopologyDecl = value
            .clone()
            .try_into()
            .map_err(|e| format!("model `{model}`: topology: {}", e.to_string().trim()))?;
        decl.validate(model)
    }
}

impl std::fmt::Debug for InspectTopology {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InspectTopology")
    }
}

/// One topology finding with region, position in metres and element count.
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub check: Check,
    pub severity: Severity,
    /// True when the manifest's `topology.allow` permits this check.
    pub allowed: bool,
    pub message: String,
    pub position: [f32; 3],
    pub joint: Option<String>,
    pub count: usize,
}

/// One connected boundary loop (or chain) of single-face edges.
#[derive(Clone, Debug, PartialEq)]
pub struct OpenBorder {
    pub edges: usize,
    pub length: f32,
    pub center: [f32; 3],
    pub joint: Option<String>,
    pub region: String,
    pub closed_loop: bool,
    /// True in `rigid` when the center and every vertex lie inside another
    /// island's volume (generalized winding number > 0.5).
    pub hidden: bool,
}

/// One connected component of the welded mesh.
#[derive(Clone, Debug, PartialEq)]
pub struct Island {
    pub triangles: usize,
    pub center: [f32; 3],
    pub joint: Option<String>,
    pub region: String,
}

/// Options for [`analyze`].
#[derive(Clone, Debug, Default)]
pub struct TopologyOptions<'a> {
    /// Active profile; `None` infers from the mesh ([`default_profile`]).
    pub profile: Option<Profile>,
    /// Checks allowed by the manifest's `topology.allow`.
    pub allow: &'a [Check],
    pub reason: Option<&'a str>,
    /// Weld tolerance in metres (`None`: `max(1e-5 * bounding_radius, 1e-6)`).
    pub weld_eps: Option<f32>,
    /// Joint names indexed by TMDL joint id (for region naming).
    pub joint_names: &'a [String],
    /// Submesh / material names indexed by TMDL submesh id (for region naming).
    pub submesh_names: &'a [String],
}

/// Complete topology report for a baked mesh.
#[derive(Clone, Debug)]
pub struct TopologyReport {
    pub profile: Profile,
    pub welded_vertices: usize,
    pub weld_eps: f32,
    pub islands: Vec<Island>,
    pub open_borders: Vec<OpenBorder>,
    pub non_manifold_edges: usize,
    pub slivers: usize,
    pub doubled_triangles: usize,
    pub two_sided_triangles: usize,
    pub inconsistent_orientation: usize,
    pub allowed: Vec<Check>,
    pub reason: Option<String>,
    pub findings: Vec<Finding>,
}

impl TopologyReport {
    /// Visible (non-hidden) open border loops.
    pub fn visible_open_borders(&self) -> usize {
        self.open_borders.iter().filter(|b| !b.hidden).count()
    }

    /// Open border loops hidden inside another island (only set in `rigid`).
    pub fn hidden_open_borders(&self) -> usize {
        self.open_borders.iter().filter(|b| b.hidden).count()
    }

    /// True when no non-allowed finding violates the active profile.
    pub fn passes(&self) -> bool {
        !self
            .findings
            .iter()
            .any(|f| !f.allowed && f.severity == Severity::Error)
    }

    /// True when there are any non-allowed findings (error or warning).
    pub fn has_active_findings(&self) -> bool {
        self.findings.iter().any(|f| !f.allowed)
    }

    /// One-line summary for `cargo xtask model inspect`.
    /// When `hint_flag` is true and there are findings, appends
    /// `(--topology lists them)`.
    pub fn summary_line(&self, hint_flag: bool) -> String {
        let mut parts: Vec<String> = Vec::new();
        let vis = self.visible_open_borders();
        let hid = self.hidden_open_borders();
        if vis == 0 {
            if hid > 0 {
                parts.push(format!(
                    "closed ({hid} hidden {})",
                    plural(hid, "border", "borders")
                ));
            } else {
                parts.push("closed".into());
            }
        } else {
            parts.push(format!("{vis} open {}", plural(vis, "border", "borders")));
        }
        let n_isl = self.islands.len();
        parts.push(format!("{n_isl} {}", plural(n_isl, "island", "islands")));
        if self.non_manifold_edges > 0 {
            parts.push(format!(
                "{} non-manifold {}",
                self.non_manifold_edges,
                plural(self.non_manifold_edges, "edge", "edges")
            ));
        }
        if self.slivers > 0 {
            parts.push(format!(
                "{} {}",
                self.slivers,
                plural(self.slivers, "sliver", "slivers")
            ));
        }
        if self.doubled_triangles > 0 {
            parts.push(format!(
                "{} doubled {}",
                self.doubled_triangles,
                plural(self.doubled_triangles, "triangle", "triangles")
            ));
        }
        if self.two_sided_triangles > 0 {
            parts.push(format!(
                "{} two-sided {}",
                self.two_sided_triangles,
                plural(self.two_sided_triangles, "triangle", "triangles")
            ));
        }
        if self.inconsistent_orientation > 0 {
            parts.push(format!(
                "{} inconsistent {}",
                self.inconsistent_orientation,
                plural(self.inconsistent_orientation, "edge", "edges")
            ));
        }
        let mut line = parts.join(", ");
        if hint_flag && !self.findings.is_empty() {
            line.push_str(" (--topology lists them)");
        }
        line
    }
}

fn plural<'a>(n: usize, one: &'a str, many: &'a str) -> &'a str {
    if n == 1 { one } else { many }
}

/// Infer the default profile from a baked mesh's skeleton and skinning.
pub fn default_profile(mesh: &Mesh<'_>) -> Profile {
    if mesh.joint_count() == 0 {
        return Profile::Prop;
    }
    if mesh.has_wide_skin() || (0..mesh.vertex_count).any(|i| mesh.blend_of(i).is_some()) {
        Profile::Bends
    } else {
        Profile::Rigid
    }
}

/// Parse `blob` as TMDL and run [`analyze`].
pub fn analyze_tmdl(blob: &[u8], opts: &TopologyOptions<'_>) -> Result<TopologyReport, String> {
    let mesh = Mesh::from_tmdl(blob).map_err(|e| format!("baked blob invalid: {e:?}"))?;
    Ok(analyze(&mesh, opts))
}

/// Analyze the welded topology of a baked `Mesh`. O(n log n), deterministic.
pub fn analyze(mesh: &Mesh<'_>, opts: &TopologyOptions<'_>) -> TopologyReport {
    let profile = opts.profile.unwrap_or_else(|| default_profile(mesh));
    let allowed_set: BTreeSet<Check> = opts.allow.iter().copied().collect();

    let vcount = mesh.vertex_count;
    let tcount = mesh.index_count / 3;

    // 1. Read vertex positions & bounding radius.
    let mut raw_pos = Vec::with_capacity(vcount);
    let mut bmin = [f32::INFINITY; 3];
    let mut bmax = [f32::NEG_INFINITY; 3];
    for i in 0..vcount {
        let p = mesh.position(i);
        let arr = [canon_zero(p.x), canon_zero(p.y), canon_zero(p.z)];
        for k in 0..3 {
            bmin[k] = bmin[k].min(arr[k]);
            bmax[k] = bmax[k].max(arr[k]);
        }
        raw_pos.push(arr);
    }
    let radius = mesh
        .bounds()
        .map(|(_, r)| r)
        .filter(|&r| r.is_finite() && r > 0.0)
        .unwrap_or_else(|| {
            if vcount == 0 {
                0.0
            } else {
                let d = sub3(bmax, bmin);
                0.5 * len3(d)
            }
        });
    let weld_eps = opts
        .weld_eps
        .unwrap_or_else(|| (1e-5 * radius).max(1e-6))
        .max(1e-9);

    // 2. Weld vertices by position (exact duplicates first, then spatial grid
    //    checking 27 neighbor cells so pairs across a cell border merge).
    let (v_to_w, w_pos) = weld_positions(&raw_pos, weld_eps);
    let wcount = w_pos.len();

    // 3. Per-triangle submesh & joint attribution.
    let mut tri_submesh: Vec<Option<usize>> = vec![None; tcount];
    for s in 0..mesh.submesh_count() {
        if let Some(sub) = mesh.submesh(s) {
            let first = sub.first_index as usize / 3;
            let count = sub.index_count as usize / 3;
            for slot in tri_submesh.iter_mut().skip(first).take(count) {
                *slot = Some(s);
            }
        }
    }
    let has_joints = mesh.joint_count() > 0;
    let has_submeshes = mesh.submesh_count() > 0;

    let mut tris: Vec<[usize; 3]> = Vec::with_capacity(tcount);
    let mut tri_joint: Vec<Option<usize>> = Vec::with_capacity(tcount);
    for t in 0..tcount {
        let i0 = mesh.index(t * 3) as usize;
        let i1 = mesh.index(t * 3 + 1) as usize;
        let i2 = mesh.index(t * 3 + 2) as usize;
        tris.push([v_to_w[i0], v_to_w[i1], v_to_w[i2]]);
        if has_joints {
            let j0 = mesh.joint_of_vertex(i0);
            let j1 = mesh.joint_of_vertex(i1);
            let j2 = mesh.joint_of_vertex(i2);
            let j = if j0 == j1 || j0 == j2 {
                j0
            } else if j1 == j2 {
                j1
            } else {
                j0.min(j1).min(j2)
            };
            tri_joint.push(Some(j));
        } else {
            tri_joint.push(None);
        }
    }

    let region_of = |tri_indices: &[usize]| -> (Option<String>, String) {
        if has_joints {
            let mut counts: BTreeMap<usize, usize> = BTreeMap::new();
            for &t in tri_indices {
                if let Some(j) = tri_joint[t] {
                    *counts.entry(j).or_insert(0) += 1;
                }
            }
            if let Some((&best_j, _)) = counts
                .iter()
                .max_by(|(ja, ca), (jb, cb)| ca.cmp(cb).then_with(|| jb.cmp(ja)))
            {
                let name = opts
                    .joint_names
                    .get(best_j)
                    .filter(|n| !n.is_empty())
                    .cloned()
                    .unwrap_or_else(|| format!("joint_{best_j}"));
                return (Some(name.clone()), name);
            }
        }
        if has_submeshes {
            let mut counts: BTreeMap<usize, usize> = BTreeMap::new();
            for &t in tri_indices {
                if let Some(s) = tri_submesh[t] {
                    *counts.entry(s).or_insert(0) += 1;
                }
            }
            if let Some((&best_s, _)) = counts
                .iter()
                .max_by(|(sa, ca), (sb, cb)| ca.cmp(cb).then_with(|| sb.cmp(sa)))
            {
                let name = opts
                    .submesh_names
                    .get(best_s)
                    .filter(|n| !n.is_empty())
                    .cloned()
                    .unwrap_or_else(|| format!("submesh_{best_s}"));
                return (None, name);
            }
        }
        (None, "model".to_string())
    };

    // 4. Sliver & degenerate triangle check + doubled / two-sided triangles.
    let sliver_rad = 1.0_f32.to_radians();
    let mut collapsed = vec![false; tcount];
    // (tri_idx, min_angle_deg)
    let mut sliver_tris: Vec<(usize, f32)> = Vec::new();
    // sorted triple -> (same-order tris, opposite-order tris)
    let mut tri_groups: BTreeMap<[usize; 3], (Vec<usize>, Vec<usize>)> = BTreeMap::new();

    for (t, &[a, b, c]) in tris.iter().enumerate() {
        if a == b || b == c || c == a {
            collapsed[t] = true;
            sliver_tris.push((t, 0.0));
            continue;
        }
        let pa = w_pos[a];
        let pb = w_pos[b];
        let pc = w_pos[c];
        let min_ang = min_triangle_angle(pa, pb, pc);
        let area2 = len3(cross3(sub3(pb, pa), sub3(pc, pa)));
        if area2 <= 1e-12 || !min_ang.is_finite() || min_ang < sliver_rad {
            let deg = if min_ang.is_finite() {
                min_ang.to_degrees()
            } else {
                0.0
            };
            sliver_tris.push((t, deg));
        }

        let (key, even) = canonical_tri([a, b, c]);
        let entry = tri_groups.entry(key).or_default();
        if even {
            entry.0.push(t);
        } else {
            entry.1.push(t);
        }
    }

    // Exact same-winding duplicates are excluded from the edge manifold table so
    // a doubled triangle defect does not also fire non-manifold / orientation.
    let mut skip_edges = vec![false; tcount];
    let mut doubled_tris: Vec<usize> = Vec::new();
    let mut two_sided_tris: Vec<usize> = Vec::new();
    for (pos, neg) in tri_groups.values() {
        if pos.len() > 1 {
            for &t in &pos[1..] {
                skip_edges[t] = true;
                doubled_tris.push(t);
            }
        }
        if neg.len() > 1 {
            for &t in &neg[1..] {
                skip_edges[t] = true;
                doubled_tris.push(t);
            }
        }
        if !pos.is_empty() && !neg.is_empty() {
            // One representative per opposite-winding pair.
            two_sided_tris.push(pos[0]);
        }
    }

    // 5. Connected components (islands) over welded vertices.
    let mut isl_dsu = Dsu::new(wcount);
    for (t, &[a, b, c]) in tris.iter().enumerate() {
        if collapsed[t] {
            continue;
        }
        isl_dsu.union(a, b);
        isl_dsu.union(b, c);
    }
    let mut comp_tris: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (t, &[a, _, _]) in tris.iter().enumerate() {
        if wcount == 0 {
            continue;
        }
        let r = isl_dsu.find(a);
        comp_tris.entry(r).or_default().push(t);
    }
    struct IslandData {
        tris: Vec<usize>,
        center: [f32; 3],
        aabb_min: [f32; 3],
        aabb_max: [f32; 3],
        joint: Option<String>,
        region: String,
    }
    let mut island_data: Vec<IslandData> = comp_tris
        .into_values()
        .map(|itris| {
            let mut sum = [0.0f64; 3];
            let mut lo = [f32::INFINITY; 3];
            let mut hi = [f32::NEG_INFINITY; 3];
            for &t in &itris {
                let [a, b, c] = tris[t];
                for p in [w_pos[a], w_pos[b], w_pos[c]] {
                    for k in 0..3 {
                        lo[k] = lo[k].min(p[k]);
                        hi[k] = hi[k].max(p[k]);
                    }
                }
                let ctr = tri_center(w_pos[a], w_pos[b], w_pos[c]);
                for k in 0..3 {
                    sum[k] += ctr[k] as f64;
                }
            }
            let n = itris.len().max(1) as f64;
            let center = [
                (sum[0] / n) as f32,
                (sum[1] / n) as f32,
                (sum[2] / n) as f32,
            ];
            let (joint, region) = region_of(&itris);
            IslandData {
                tris: itris,
                center,
                aabb_min: lo,
                aabb_max: hi,
                joint,
                region,
            }
        })
        .collect();
    // Deterministic order: largest island first, tie-broken by center.
    island_data.sort_by(|a, b| {
        b.tris
            .len()
            .cmp(&a.tris.len())
            .then_with(|| cmp_pos(a.center, b.center))
    });
    let mut tri_island = vec![0usize; tcount];
    for (idx, isl) in island_data.iter().enumerate() {
        for &t in &isl.tris {
            tri_island[t] = idx;
        }
    }
    let islands: Vec<Island> = island_data
        .iter()
        .map(|d| Island {
            triangles: d.tris.len(),
            center: d.center,
            joint: d.joint.clone(),
            region: d.region.clone(),
        })
        .collect();

    // 6. Undirected edge table over active (non-collapsed, non-duplicate) tris.
    // edge (min, max) -> list of (tri_idx, forward: u < v)
    let mut edges: BTreeMap<(usize, usize), Vec<(usize, bool)>> = BTreeMap::new();
    for (t, &[a, b, c]) in tris.iter().enumerate() {
        if collapsed[t] || skip_edges[t] {
            continue;
        }
        for (u, v) in [(a, b), (b, c), (c, a)] {
            let (key, fwd) = if u < v {
                ((u, v), true)
            } else {
                ((v, u), false)
            };
            edges.entry(key).or_default().push((t, fwd));
        }
    }

    // Boundary edges: (from_w, to_w, tri_idx)
    let mut boundary_edges: Vec<(usize, usize, usize)> = Vec::new();
    // Non-manifold edges: (u, v, face_count, sample_tri)
    let mut non_manifold: Vec<(usize, usize, usize, usize)> = Vec::new();
    // Inconsistent orientation edges: (u, v, t0, t1)
    let mut inconsistent: Vec<(usize, usize, usize, usize)> = Vec::new();

    for (&(u, v), faces) in &edges {
        match faces.len() {
            1 => {
                let (t, fwd) = faces[0];
                let (from, to) = if fwd { (u, v) } else { (v, u) };
                boundary_edges.push((from, to, t));
            }
            2 => {
                if faces[0].1 == faces[1].1 {
                    inconsistent.push((u, v, faces[0].0, faces[1].0));
                }
            }
            3.. => {
                // Only flag as non-manifold when 3+ *distinct* geometric
                // triangles meet here; an interior edge of a two-sided sheet
                // has 2 geometric triangles doubled with opposite-winding twins
                // (already reported under `two-sided-triangles`).
                let mut distinct: Vec<[usize; 3]> = faces
                    .iter()
                    .map(|&(t, _)| canonical_tri(tris[t]).0)
                    .collect();
                distinct.sort_unstable();
                distinct.dedup();
                if distinct.len() >= 3 {
                    non_manifold.push((u, v, distinct.len(), faces[0].0));
                }
            }
            _ => {}
        }
    }

    // 7. Group boundary edges into loops (or open chains).
    let island_views: Vec<IslandDataForWinding<'_>> = island_data
        .iter()
        .map(|d| IslandDataForWinding {
            tris: &d.tris,
            aabb_min: d.aabb_min,
            aabb_max: d.aabb_max,
        })
        .collect();
    let mut open_borders = build_open_borders(
        &boundary_edges,
        &w_pos,
        &region_of,
        &tri_island,
        &island_views,
        &tris,
        &collapsed,
        profile,
        weld_eps,
    );
    open_borders.sort_by(|a, b| {
        a.region
            .cmp(&b.region)
            .then_with(|| cmp_pos(a.center, b.center))
            .then_with(|| b.edges.cmp(&a.edges))
    });

    // 8. Build findings with profile severities and allow flags.
    let mut findings: Vec<Finding> = Vec::new();
    let severity_of = |check: Check| -> Severity {
        match check {
            Check::TwoSidedTriangles => Severity::Warning,
            Check::Slivers => match profile {
                Profile::Bends => Severity::Error,
                Profile::Prop | Profile::Rigid => Severity::Warning,
            },
            Check::NonManifoldEdges | Check::InconsistentOrientation => match profile {
                Profile::Prop => Severity::Warning,
                Profile::Bends | Profile::Rigid => Severity::Error,
            },
            Check::OpenBorders | Check::Islands | Check::DoubledTriangles => Severity::Error,
        }
    };

    // 8a. Open borders (in rigid, hidden borders inside another island are allowed).
    for b in &open_borders {
        if b.hidden {
            continue;
        }
        let kind = if b.closed_loop { "loop" } else { "chain" };
        let msg = format!(
            "{}: open border {kind} of {} {} ({:.3} m) at ({:.3}, {:.3}, {:.3}) m",
            b.region,
            b.edges,
            plural(b.edges, "edge", "edges"),
            b.length,
            b.center[0],
            b.center[1],
            b.center[2]
        );
        findings.push(Finding {
            check: Check::OpenBorders,
            severity: severity_of(Check::OpenBorders),
            allowed: allowed_set.contains(&Check::OpenBorders),
            message: msg,
            position: b.center,
            joint: b.joint.clone(),
            count: b.edges,
        });
    }

    // 8b. Non-manifold edges (grouped by connected component of vertices).
    if !non_manifold.is_empty() {
        for comp in group_edges_by_vertex(&non_manifold, |(u, v, _, _)| (*u, *v)) {
            let mut sum = [0.0f64; 3];
            let mut max_faces = 0usize;
            let mut ctris = Vec::with_capacity(comp.len());
            for &(u, v, faces, t) in &comp {
                let m = mid3(w_pos[u], w_pos[v]);
                for k in 0..3 {
                    sum[k] += m[k] as f64;
                }
                max_faces = max_faces.max(faces);
                ctris.push(t);
            }
            let n = comp.len();
            let pos = [
                (sum[0] / n as f64) as f32,
                (sum[1] / n as f64) as f32,
                (sum[2] / n as f64) as f32,
            ];
            let (joint, region) = region_of(&ctris);
            findings.push(Finding {
                check: Check::NonManifoldEdges,
                severity: severity_of(Check::NonManifoldEdges),
                allowed: allowed_set.contains(&Check::NonManifoldEdges),
                message: format!(
                    "{region}: {n} non-manifold {} (up to {max_faces} faces) at ({:.3}, {:.3}, {:.3}) m",
                    plural(n, "edge", "edges"),
                    pos[0],
                    pos[1],
                    pos[2]
                ),
                position: pos,
                joint,
                count: n,
            });
        }
    }

    // 8c. Extra islands (prop and bends require 1 island; rigid allows multi-part).
    if profile != Profile::Rigid && islands.len() > 1 {
        let total = islands.len();
        for (idx, isl) in islands.iter().enumerate().skip(1) {
            findings.push(Finding {
                check: Check::Islands,
                severity: severity_of(Check::Islands),
                allowed: allowed_set.contains(&Check::Islands),
                message: format!(
                    "{}: loose island {} of {total} ({} {}) at ({:.3}, {:.3}, {:.3}) m",
                    isl.region,
                    idx + 1,
                    isl.triangles,
                    plural(isl.triangles, "triangle", "triangles"),
                    isl.center[0],
                    isl.center[1],
                    isl.center[2]
                ),
                position: isl.center,
                joint: isl.joint.clone(),
                count: isl.triangles,
            });
        }
    }

    // 8d. Slivers (grouped by connected component of vertices).
    if !sliver_tris.is_empty() {
        for comp in group_tris_by_vertex(&sliver_tris, |(t, _)| tris[*t]) {
            let mut sum = [0.0f64; 3];
            let mut worst_deg = f32::INFINITY;
            let mut ctris = Vec::with_capacity(comp.len());
            for &(t, deg) in &comp {
                let [a, b, c] = tris[t];
                let ctr = tri_center(w_pos[a], w_pos[b], w_pos[c]);
                for k in 0..3 {
                    sum[k] += ctr[k] as f64;
                }
                worst_deg = worst_deg.min(deg);
                ctris.push(t);
            }
            let n = comp.len();
            let pos = [
                (sum[0] / n as f64) as f32,
                (sum[1] / n as f64) as f32,
                (sum[2] / n as f64) as f32,
            ];
            let (joint, region) = region_of(&ctris);
            findings.push(Finding {
                check: Check::Slivers,
                severity: severity_of(Check::Slivers),
                allowed: allowed_set.contains(&Check::Slivers),
                message: format!(
                    "{region}: {n} sliver {} (min angle {worst_deg:.2} deg) at ({:.3}, {:.3}, {:.3}) m",
                    plural(n, "triangle", "triangles"),
                    pos[0],
                    pos[1],
                    pos[2]
                ),
                position: pos,
                joint,
                count: n,
            });
        }
    }

    // 8e. Doubled triangles (same winding).
    if !doubled_tris.is_empty() {
        for comp in group_tris_by_vertex(&doubled_tris, |&t| tris[t]) {
            let (pos, joint, region) = tri_group_summary(&comp, &tris, &w_pos, &region_of);
            let n = comp.len();
            findings.push(Finding {
                check: Check::DoubledTriangles,
                severity: severity_of(Check::DoubledTriangles),
                allowed: allowed_set.contains(&Check::DoubledTriangles),
                message: format!(
                    "{region}: {n} doubled {} (same winding) at ({:.3}, {:.3}, {:.3}) m",
                    plural(n, "triangle", "triangles"),
                    pos[0],
                    pos[1],
                    pos[2]
                ),
                position: pos,
                joint,
                count: n,
            });
        }
    }

    // 8f. Two-sided triangles (opposite winding — softer finding).
    if !two_sided_tris.is_empty() {
        for comp in group_tris_by_vertex(&two_sided_tris, |&t| tris[t]) {
            let (pos, joint, region) = tri_group_summary(&comp, &tris, &w_pos, &region_of);
            let n = comp.len();
            findings.push(Finding {
                check: Check::TwoSidedTriangles,
                severity: severity_of(Check::TwoSidedTriangles),
                allowed: allowed_set.contains(&Check::TwoSidedTriangles),
                message: format!(
                    "{region}: {n} two-sided {} (opposite winding) at ({:.3}, {:.3}, {:.3}) m",
                    plural(n, "triangle", "triangles"),
                    pos[0],
                    pos[1],
                    pos[2]
                ),
                position: pos,
                joint,
                count: n,
            });
        }
    }

    // 8g. Inconsistent orientation between neighbours.
    if !inconsistent.is_empty() {
        for comp in group_edges_by_vertex(&inconsistent, |(u, v, _, _)| (*u, *v)) {
            let mut sum = [0.0f64; 3];
            let mut ctris = Vec::with_capacity(comp.len() * 2);
            for &(u, v, t0, t1) in &comp {
                let m = mid3(w_pos[u], w_pos[v]);
                for k in 0..3 {
                    sum[k] += m[k] as f64;
                }
                ctris.push(t0);
                ctris.push(t1);
            }
            let n = comp.len();
            let pos = [
                (sum[0] / n as f64) as f32,
                (sum[1] / n as f64) as f32,
                (sum[2] / n as f64) as f32,
            ];
            let (joint, region) = region_of(&ctris);
            findings.push(Finding {
                check: Check::InconsistentOrientation,
                severity: severity_of(Check::InconsistentOrientation),
                allowed: allowed_set.contains(&Check::InconsistentOrientation),
                message: format!(
                    "{region}: {n} {} with inconsistent neighbour orientation at ({:.3}, {:.3}, {:.3}) m",
                    plural(n, "edge", "edges"),
                    pos[0],
                    pos[1],
                    pos[2]
                ),
                position: pos,
                joint,
                count: n,
            });
        }
    }

    // Deterministic order across all findings.
    findings.sort_by(|a, b| {
        a.check
            .cmp(&b.check)
            .then_with(|| a.joint.cmp(&b.joint))
            .then_with(|| cmp_pos(a.position, b.position))
            .then_with(|| b.count.cmp(&a.count))
            .then_with(|| a.message.cmp(&b.message))
    });

    TopologyReport {
        profile,
        welded_vertices: wcount,
        weld_eps,
        islands,
        open_borders,
        non_manifold_edges: non_manifold.len(),
        slivers: sliver_tris.len(),
        doubled_triangles: doubled_tris.len(),
        two_sided_triangles: two_sided_tris.len(),
        inconsistent_orientation: inconsistent.len(),
        allowed: allowed_set.into_iter().collect(),
        reason: opts.reason.map(String::from),
        findings,
    }
}

/// Exact-grid vertex weld with 27-neighbor search so vertices separated by
/// `<= eps` across a cell border still merge. O(n log n), deterministic.
fn weld_positions(raw: &[[f32; 3]], eps: f32) -> (Vec<usize>, Vec<[f32; 3]>) {
    let n = raw.len();
    if n == 0 {
        return (Vec::new(), Vec::new());
    }
    let mut dsu = Dsu::new(n);

    // Phase 1: exact-bit deduplication so coincident vertices (hard edges, UV
    // seams) collapse before grid neighbor checks.
    let mut exact: BTreeMap<[u32; 3], usize> = BTreeMap::new();
    let mut unique: Vec<usize> = Vec::new();
    for (i, p) in raw.iter().enumerate() {
        let key = [p[0].to_bits(), p[1].to_bits(), p[2].to_bits()];
        match exact.entry(key) {
            std::collections::btree_map::Entry::Vacant(v) => {
                v.insert(i);
                unique.push(i);
            }
            std::collections::btree_map::Entry::Occupied(o) => {
                dsu.union(*o.get(), i);
            }
        }
    }

    // Phase 2: spatial hash grid over unique positions, checking all 27
    // neighboring cells so pairs straddling a cell boundary still weld.
    let inv = 1.0f64 / eps as f64;
    let eps2 = (eps as f64) * (eps as f64);
    let mut grid: BTreeMap<(i64, i64, i64), Vec<usize>> = BTreeMap::new();
    for &i in &unique {
        let p = raw[i];
        if !(p[0].is_finite() && p[1].is_finite() && p[2].is_finite()) {
            continue;
        }
        let cx = (p[0] as f64 * inv).floor() as i64;
        let cy = (p[1] as f64 * inv).floor() as i64;
        let cz = (p[2] as f64 * inv).floor() as i64;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    if let Some(bucket) = grid.get(&(cx + dx, cy + dy, cz + dz)) {
                        for &j in bucket {
                            if dist2_f64(p, raw[j]) <= eps2 {
                                dsu.union(j, i);
                            }
                        }
                    }
                }
            }
        }
        grid.entry((cx, cy, cz)).or_default().push(i);
    }

    // Assign compact welded IDs in first-appearance order.
    let mut root_to_w: Vec<usize> = vec![usize::MAX; n];
    let mut v_to_w: Vec<usize> = vec![0; n];
    let mut w_pos: Vec<[f32; 3]> = Vec::new();
    for i in 0..n {
        let r = dsu.find(i);
        let w = if root_to_w[r] == usize::MAX {
            let id = w_pos.len();
            root_to_w[r] = id;
            w_pos.push(raw[i]);
            id
        } else {
            root_to_w[r]
        };
        v_to_w[i] = w;
    }
    (v_to_w, w_pos)
}

#[allow(clippy::too_many_arguments)]
fn build_open_borders<F>(
    boundary_edges: &[(usize, usize, usize)],
    w_pos: &[[f32; 3]],
    region_of: &F,
    tri_island: &[usize],
    islands: &[IslandDataForWinding<'_>],
    tris: &[[usize; 3]],
    collapsed: &[bool],
    profile: Profile,
    weld_eps: f32,
) -> Vec<OpenBorder>
where
    F: Fn(&[usize]) -> (Option<String>, String),
{
    if boundary_edges.is_empty() {
        return Vec::new();
    }
    // Map each vertex to its incident boundary edge indices (deterministic order).
    let mut outgoing: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut incident: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (ei, &(u, v, _)) in boundary_edges.iter().enumerate() {
        outgoing.entry(u).or_default().push(ei);
        incident.entry(u).or_default().push(ei);
        incident.entry(v).or_default().push(ei);
    }

    let mut visited = vec![false; boundary_edges.len()];
    let mut out = Vec::new();

    for start_ei in 0..boundary_edges.len() {
        if visited[start_ei] {
            continue;
        }
        // Walk a directed loop when vertices have degree 1 out; if a pinch
        // vertex or open chain is encountered, gather its connected component
        // of boundary edges cleanly.
        let mut loop_edges = Vec::new();
        visited[start_ei] = true;
        loop_edges.push(start_ei);
        let start_v = boundary_edges[start_ei].0;
        let mut cur_v = boundary_edges[start_ei].1;
        let mut closed = false;

        loop {
            if cur_v == start_v {
                closed = true;
                break;
            }
            let next = outgoing
                .get(&cur_v)
                .and_then(|list| list.iter().copied().find(|&e| !visited[e]));
            let Some(ne) = next else {
                break;
            };
            visited[ne] = true;
            loop_edges.push(ne);
            cur_v = boundary_edges[ne].1;
        }

        // If not a clean closed loop (e.g. an open chain walked from the middle),
        // absorb any still-unvisited boundary edges attached to its vertices.
        if !closed {
            let mut stack: Vec<usize> = loop_edges
                .iter()
                .flat_map(|&e| [boundary_edges[e].0, boundary_edges[e].1])
                .collect();
            while let Some(v) = stack.pop() {
                if let Some(list) = incident.get(&v) {
                    for &e in list {
                        if !visited[e] {
                            visited[e] = true;
                            loop_edges.push(e);
                            stack.push(boundary_edges[e].0);
                            stack.push(boundary_edges[e].1);
                        }
                    }
                }
            }
        }

        let mut length = 0.0f64;
        let mut verts: BTreeSet<usize> = BTreeSet::new();
        let mut ctris: Vec<usize> = Vec::with_capacity(loop_edges.len());
        for &ei in &loop_edges {
            let (u, v, t) = boundary_edges[ei];
            length += len3(sub3(w_pos[v], w_pos[u])) as f64;
            verts.insert(u);
            verts.insert(v);
            ctris.push(t);
        }
        let mut sum = [0.0f64; 3];
        for &v in &verts {
            for k in 0..3 {
                sum[k] += w_pos[v][k] as f64;
            }
        }
        let n = verts.len().max(1) as f64;
        let center = [
            (sum[0] / n) as f32,
            (sum[1] / n) as f32,
            (sum[2] / n) as f32,
        ];
        let (joint, region) = region_of(&ctris);

        let hidden = if profile == Profile::Rigid && islands.len() > 1 {
            let own_island = tri_island[ctris[0]];
            let points_inside = |p: [f32; 3]| -> bool {
                islands.iter().enumerate().any(|(j, isl)| {
                    if j == own_island || isl.tris.len() < 4 {
                        return false;
                    }
                    if !point_in_aabb(p, isl.aabb_min, isl.aabb_max, weld_eps) {
                        return false;
                    }
                    winding_number(p, isl.tris, tris, collapsed, w_pos).abs() > 0.5
                })
            };
            points_inside(center) && verts.iter().all(|&v| points_inside(w_pos[v]))
        } else {
            false
        };

        out.push(OpenBorder {
            edges: loop_edges.len(),
            length: length as f32,
            center,
            joint,
            region,
            closed_loop: closed,
            hidden,
        });
    }
    out
}

/// Borrowed view of an island for the winding-number hidden-border check.
struct IslandDataForWinding<'a> {
    tris: &'a [usize],
    aabb_min: [f32; 3],
    aabb_max: [f32; 3],
}

/// Generalized winding number of `island_tris` at `p` (Van Oosterom & Strackee
/// 1983 solid angle sum divided by 4π). Inside a closed mesh ≈ ±1, outside ≈ 0.
fn winding_number(
    p: [f32; 3],
    island_tris: &[usize],
    tris: &[[usize; 3]],
    collapsed: &[bool],
    w_pos: &[[f32; 3]],
) -> f64 {
    let mut solid_angle = 0.0f64;
    for &t in island_tris {
        if collapsed[t] {
            continue;
        }
        let [ia, ib, ic] = tris[t];
        let a = sub3_f64(w_pos[ia], p);
        let b = sub3_f64(w_pos[ib], p);
        let c = sub3_f64(w_pos[ic], p);
        let la = len3_f64(a);
        let lb = len3_f64(b);
        let lc = len3_f64(c);
        if la == 0.0 || lb == 0.0 || lc == 0.0 {
            continue;
        }
        let num = det3_f64(a, b, c);
        let den = la * lb * lc + dot3_f64(a, b) * lc + dot3_f64(b, c) * la + dot3_f64(c, a) * lb;
        solid_angle += 2.0 * num.atan2(den);
    }
    solid_angle / (4.0 * std::f64::consts::PI)
}

fn point_in_aabb(p: [f32; 3], lo: [f32; 3], hi: [f32; 3], pad: f32) -> bool {
    (0..3).all(|k| p[k] >= lo[k] - pad && p[k] <= hi[k] + pad)
}

fn tri_group_summary<F>(
    group: &[usize],
    tris: &[[usize; 3]],
    w_pos: &[[f32; 3]],
    region_of: &F,
) -> ([f32; 3], Option<String>, String)
where
    F: Fn(&[usize]) -> (Option<String>, String),
{
    let mut sum = [0.0f64; 3];
    for &t in group {
        let [a, b, c] = tris[t];
        let ctr = tri_center(w_pos[a], w_pos[b], w_pos[c]);
        for k in 0..3 {
            sum[k] += ctr[k] as f64;
        }
    }
    let n = group.len().max(1) as f64;
    let pos = [
        (sum[0] / n) as f32,
        (sum[1] / n) as f32,
        (sum[2] / n) as f32,
    ];
    let (joint, region) = region_of(group);
    (pos, joint, region)
}

/// Group items with two welded vertex endpoints into connected components.
fn group_edges_by_vertex<T: Copy>(
    items: &[T],
    verts: impl Fn(&T) -> (usize, usize),
) -> Vec<Vec<T>> {
    let mut dsu = Dsu::new(items.len());
    let mut first_at_v: BTreeMap<usize, usize> = BTreeMap::new();
    for (idx, item) in items.iter().enumerate() {
        let (u, v) = verts(item);
        for w in [u, v] {
            if let Some(&prev) = first_at_v.get(&w) {
                dsu.union(prev, idx);
            } else {
                first_at_v.insert(w, idx);
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<T>> = BTreeMap::new();
    for (idx, &item) in items.iter().enumerate() {
        groups.entry(dsu.find(idx)).or_default().push(item);
    }
    groups.into_values().collect()
}

/// Group triangle items into connected components by shared welded vertex.
fn group_tris_by_vertex<T: Copy>(items: &[T], verts: impl Fn(&T) -> [usize; 3]) -> Vec<Vec<T>> {
    let mut dsu = Dsu::new(items.len());
    let mut first_at_v: BTreeMap<usize, usize> = BTreeMap::new();
    for (idx, item) in items.iter().enumerate() {
        for w in verts(item) {
            if let Some(&prev) = first_at_v.get(&w) {
                dsu.union(prev, idx);
            } else {
                first_at_v.insert(w, idx);
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<T>> = BTreeMap::new();
    for (idx, &item) in items.iter().enumerate() {
        groups.entry(dsu.find(idx)).or_default().push(item);
    }
    groups.into_values().collect()
}

/// Sort three distinct indices and return `(sorted, is_even_permutation)`.
fn canonical_tri(t: [usize; 3]) -> ([usize; 3], bool) {
    let mut a = t;
    let mut swaps = 0u8;
    if a[0] > a[1] {
        a.swap(0, 1);
        swaps += 1;
    }
    if a[1] > a[2] {
        a.swap(1, 2);
        swaps += 1;
    }
    if a[0] > a[1] {
        a.swap(0, 1);
        swaps += 1;
    }
    (a, swaps.is_multiple_of(2))
}

fn min_triangle_angle(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> f32 {
    let angle = |u: [f32; 3], v: [f32; 3]| -> f32 {
        let cr = len3(cross3(u, v));
        let dt = dot3(u, v);
        cr.atan2(dt)
    };
    let ang_a = angle(sub3(b, a), sub3(c, a));
    let ang_b = angle(sub3(c, b), sub3(a, b));
    let ang_c = angle(sub3(a, c), sub3(b, c));
    ang_a.min(ang_b).min(ang_c)
}

#[inline]
fn canon_zero(v: f32) -> f32 {
    if v == 0.0 { 0.0 } else { v }
}

fn cmp_pos(a: [f32; 3], b: [f32; 3]) -> std::cmp::Ordering {
    for k in 0..3 {
        let o = a[k].total_cmp(&b[k]);
        if o != std::cmp::Ordering::Equal {
            return o;
        }
    }
    std::cmp::Ordering::Equal
}

fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn mid3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        0.5 * (a[0] + b[0]),
        0.5 * (a[1] + b[1]),
        0.5 * (a[2] + b[2]),
    ]
}

fn tri_center(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> [f32; 3] {
    [
        (a[0] + b[0] + c[0]) / 3.0,
        (a[1] + b[1] + c[1]) / 3.0,
        (a[2] + b[2] + c[2]) / 3.0,
    ]
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn len3(a: [f32; 3]) -> f32 {
    dot3(a, a).sqrt()
}

fn dist2_f64(a: [f32; 3], b: [f32; 3]) -> f64 {
    let dx = a[0] as f64 - b[0] as f64;
    let dy = a[1] as f64 - b[1] as f64;
    let dz = a[2] as f64 - b[2] as f64;
    dx * dx + dy * dy + dz * dz
}

fn sub3_f64(a: [f32; 3], p: [f32; 3]) -> [f64; 3] {
    [
        a[0] as f64 - p[0] as f64,
        a[1] as f64 - p[1] as f64,
        a[2] as f64 - p[2] as f64,
    ]
}

fn dot3_f64(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn len3_f64(a: [f64; 3]) -> f64 {
    dot3_f64(a, a).sqrt()
}

fn det3_f64(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> f64 {
    a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
        + a[2] * (b[0] * c[1] - b[1] * c[0])
}

struct Dsu {
    parent: Vec<usize>,
    rank: Vec<u8>,
}

impl Dsu {
    fn new(n: usize) -> Self {
        Dsu {
            parent: (0..n).collect(),
            rank: vec![0; n],
        }
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            self.parent[x] = self.parent[self.parent[x]];
            x = self.parent[x];
        }
        x
    }

    fn union(&mut self, a: usize, b: usize) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra == rb {
            return;
        }
        if self.rank[ra] < self.rank[rb] {
            self.parent[ra] = rb;
        } else if self.rank[ra] > self.rank[rb] {
            self.parent[rb] = ra;
        } else {
            self.parent[rb] = ra;
            self.rank[ra] += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{JointData, MeshData, SkeletonData, Trs};

    /// Closed unit box centered at `(cx, cy, cz)` with split per-face vertices
    /// (24 vertices, 12 triangles — like hard-edged glTF exports).
    fn box_mesh(cx: f32, cy: f32, cz: f32, hx: f32, hy: f32, hz: f32) -> MeshData {
        let mut m = MeshData::default();
        let faces: [([f32; 3], [[f32; 3]; 4]); 6] = [
            // +Z
            (
                [0.0, 0.0, 1.0],
                [[-hx, -hy, hz], [hx, -hy, hz], [hx, hy, hz], [-hx, hy, hz]],
            ),
            // -Z
            (
                [0.0, 0.0, -1.0],
                [
                    [hx, -hy, -hz],
                    [-hx, -hy, -hz],
                    [-hx, hy, -hz],
                    [hx, hy, -hz],
                ],
            ),
            // +X
            (
                [1.0, 0.0, 0.0],
                [[hx, -hy, hz], [hx, -hy, -hz], [hx, hy, -hz], [hx, hy, hz]],
            ),
            // -X
            (
                [-1.0, 0.0, 0.0],
                [
                    [-hx, -hy, -hz],
                    [-hx, -hy, hz],
                    [-hx, hy, hz],
                    [-hx, hy, -hz],
                ],
            ),
            // +Y
            (
                [0.0, 1.0, 0.0],
                [[-hx, hy, hz], [hx, hy, hz], [hx, hy, -hz], [-hx, hy, -hz]],
            ),
            // -Y
            (
                [0.0, -1.0, 0.0],
                [
                    [-hx, -hy, -hz],
                    [hx, -hy, -hz],
                    [hx, -hy, hz],
                    [-hx, -hy, hz],
                ],
            ),
        ];
        for (n, quad) in faces {
            let base = m.positions.len() as u32;
            for p in quad {
                m.positions.push([p[0] + cx, p[1] + cy, p[2] + cz]);
                m.normals.push(n);
                m.colors.push([200, 200, 200, 255]);
            }
            m.indices
                .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
        m
    }

    fn append(dst: &mut MeshData, src: &MeshData) {
        let base = dst.positions.len() as u32;
        dst.positions.extend_from_slice(&src.positions);
        dst.normals.extend_from_slice(&src.normals);
        dst.colors.extend_from_slice(&src.colors);
        dst.indices.extend(src.indices.iter().map(|i| i + base));
    }

    fn run(data: &MeshData, profile: Profile) -> TopologyReport {
        let blob = data.encode().expect("encode tmdl");
        analyze_tmdl(
            &blob,
            &TopologyOptions {
                profile: Some(profile),
                ..Default::default()
            },
        )
        .unwrap()
    }

    #[test]
    fn clean_hard_edged_box_welds_to_8_verts_and_has_zero_findings() {
        let m = box_mesh(0.0, 0.5, 0.0, 0.5, 0.5, 0.5);
        assert_eq!(m.positions.len(), 24, "hard edges split vertices");
        for profile in Profile::ALL {
            let r = run(&m, profile);
            assert_eq!(r.welded_vertices, 8);
            assert_eq!(r.islands.len(), 1);
            assert!(r.findings.is_empty(), "{profile:?}: {:?}", r.findings);
            assert!(r.passes());
        }
    }

    #[test]
    fn weld_merges_across_cell_border() {
        // Put two copies of a vertex on opposite sides of cell boundary 0.0
        // separated by 0.4 * eps (each in a different cell: -1 vs 0).
        let mut m = box_mesh(0.0, 0.0, 0.0, 0.5, 0.5, 0.5);
        // Nudge one corner copy across x = 0.5 by 1e-6 while eps is 1e-5.
        let eps = 1e-5_f32;
        // Shift mesh so a face lies right on x = 0.0 (cell boundary).
        for p in &mut m.positions {
            p[0] += 0.5;
        }
        // Perturb one vertex at x == 0.0 to -0.25 * eps and another to +0.25 * eps.
        let mut nudged = 0;
        for p in &mut m.positions {
            if p[0] == 0.0 && p[1] == -0.5 && p[2] == -0.5 {
                p[0] = if nudged == 0 { -0.25 * eps } else { 0.25 * eps };
                nudged += 1;
            }
        }
        assert!(nudged >= 2);
        let blob = m.encode().unwrap();
        let r = analyze_tmdl(
            &blob,
            &TopologyOptions {
                profile: Some(Profile::Prop),
                weld_eps: Some(eps),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(r.welded_vertices, 8);
        assert!(r.findings.is_empty(), "{:?}", r.findings);
    }

    #[test]
    fn fixture_open_border_only() {
        let mut m = box_mesh(0.0, 0.5, 0.0, 0.5, 0.5, 0.5);
        // Remove the last triangle -> 1 open loop of 3 edges.
        m.indices.truncate(m.indices.len() - 3);
        let r = run(&m, Profile::Prop);
        let checks: Vec<Check> = r.findings.iter().map(|f| f.check).collect();
        assert_eq!(checks, vec![Check::OpenBorders], "{:?}", r.findings);
        assert_eq!(r.open_borders.len(), 1);
        assert_eq!(r.open_borders[0].edges, 3);
        assert!(r.open_borders[0].closed_loop);
        assert!(!r.passes());
    }

    #[test]
    fn fixture_non_manifold_edge_only() {
        // Two closed boxes touching along a single shared edge (4 faces on that
        // edge, 0 open borders, 1 vertex-connected island, consistent winding).
        let mut m = box_mesh(-0.5, 0.5, -0.5, 0.5, 0.5, 0.5);
        append(&mut m, &box_mesh(0.5, 0.5, 0.5, 0.5, 0.5, 0.5));
        let r = run(&m, Profile::Prop);
        let checks: Vec<Check> = r.findings.iter().map(|f| f.check).collect();
        assert_eq!(checks, vec![Check::NonManifoldEdges], "{:?}", r.findings);
        assert_eq!(r.non_manifold_edges, 1);
        assert!(r.passes(), "a warning on prop");
        for profile in [Profile::Bends, Profile::Rigid] {
            let r = run(&m, profile);
            assert_eq!(r.findings.len(), 1, "{:?}", r.findings);
            assert!(!r.passes(), "an error on {profile:?}");
        }
    }

    #[test]
    fn fixture_islands_only() {
        let mut m = box_mesh(-2.0, 0.5, 0.0, 0.5, 0.5, 0.5);
        append(&mut m, &box_mesh(2.0, 0.5, 0.0, 0.5, 0.5, 0.5));
        let r = run(&m, Profile::Prop);
        let checks: Vec<Check> = r.findings.iter().map(|f| f.check).collect();
        assert_eq!(checks, vec![Check::Islands], "{:?}", r.findings);
        assert_eq!(r.islands.len(), 2);
        assert!(!r.passes());
    }

    #[test]
    fn fixture_sliver_only_and_profile_difference() {
        // Closed box whose +Z face is split into 4 triangles with an interior
        // vertex 0.002 m from the bottom edge -> 1 sliver triangle (< 1 deg)
        // while staying completely watertight and consistently oriented.
        let mut m = box_mesh(0.0, 0.5, 0.0, 0.5, 0.5, 0.5);
        // Replace the +Z face (first 6 indices, vertices 0..4).
        let mid_v = m.positions.len() as u32;
        m.positions.push([0.0, 0.002, 0.5]);
        m.normals.push([0.0, 0.0, 1.0]);
        m.colors.push([200, 200, 200, 255]);
        let mut new_indices = vec![
            0, 1, mid_v, // very thin triangle along bottom edge (~0.23 deg)
            1, 2, mid_v, 2, 3, mid_v, 3, 0, mid_v,
        ];
        new_indices.extend_from_slice(&m.indices[6..]);
        m.indices = new_indices;

        let prop = run(&m, Profile::Prop);
        assert_eq!(
            prop.findings.iter().map(|f| f.check).collect::<Vec<_>>(),
            vec![Check::Slivers],
            "{:?}",
            prop.findings
        );
        assert_eq!(prop.findings[0].severity, Severity::Warning);
        assert!(prop.passes(), "slivers are soft warnings on prop");

        let bends = run(&m, Profile::Bends);
        assert_eq!(
            bends.findings.iter().map(|f| f.check).collect::<Vec<_>>(),
            vec![Check::Slivers]
        );
        assert_eq!(bends.findings[0].severity, Severity::Error);
        assert!(!bends.passes(), "slivers are errors on bends");

        // Zero-area collapsed triangle on an otherwise closed box -> slivers only.
        let mut deg = box_mesh(0.0, 0.5, 0.0, 0.5, 0.5, 0.5);
        deg.indices.extend_from_slice(&[0, 1, 0]);
        let r_deg = run(&deg, Profile::Bends);
        assert_eq!(
            r_deg.findings.iter().map(|f| f.check).collect::<Vec<_>>(),
            vec![Check::Slivers],
            "{:?}",
            r_deg.findings
        );
        assert!(!r_deg.passes());
    }

    #[test]
    fn fixture_doubled_triangle_same_winding_only() {
        let mut m = box_mesh(0.0, 0.5, 0.0, 0.5, 0.5, 0.5);
        let dup = [m.indices[0], m.indices[1], m.indices[2]];
        m.indices.extend_from_slice(&dup);
        let r = run(&m, Profile::Prop);
        let checks: Vec<Check> = r.findings.iter().map(|f| f.check).collect();
        assert_eq!(checks, vec![Check::DoubledTriangles], "{:?}", r.findings);
        assert_eq!(r.findings[0].severity, Severity::Error);
        assert_eq!(r.doubled_triangles, 1);
        assert_eq!(r.two_sided_triangles, 0);
        assert!(!r.passes());
    }

    #[test]
    fn fixture_two_sided_card_opposite_winding_only() {
        let mut m = MeshData::default();
        for (p, n) in [
            ([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
            ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
            ([1.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
            ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
        ] {
            m.positions.push(p);
            m.normals.push(n);
            m.colors.push([255; 4]);
        }
        // Front quad + back quad (opposite winding).
        m.indices
            .extend_from_slice(&[0, 1, 2, 0, 2, 3, 0, 2, 1, 0, 3, 2]);
        let r = run(&m, Profile::Prop);
        let checks: Vec<Check> = r.findings.iter().map(|f| f.check).collect();
        assert_eq!(checks, vec![Check::TwoSidedTriangles], "{:?}", r.findings);
        assert_eq!(r.findings[0].severity, Severity::Warning);
        assert_eq!(r.two_sided_triangles, 2);
        assert_eq!(r.doubled_triangles, 0);
        assert!(r.passes(), "two-sided card is a softer warning");
    }

    #[test]
    fn fixture_inconsistent_orientation_only() {
        let mut m = box_mesh(0.0, 0.5, 0.0, 0.5, 0.5, 0.5);
        // Flip winding of the first triangle.
        m.indices.swap(1, 2);
        let r = run(&m, Profile::Prop);
        let checks: Vec<Check> = r.findings.iter().map(|f| f.check).collect();
        assert_eq!(
            checks,
            vec![Check::InconsistentOrientation],
            "{:?}",
            r.findings
        );
        assert_eq!(r.inconsistent_orientation, 3);
        assert!(r.passes(), "a warning on prop");
        for profile in [Profile::Bends, Profile::Rigid] {
            let r = run(&m, profile);
            assert_eq!(r.findings.len(), 1, "{:?}", r.findings);
            assert!(!r.passes(), "an error on {profile:?}");
        }
    }

    #[test]
    fn rigid_allows_hidden_open_end_inside_torso_and_rejects_visible_one() {
        // Torso box covering x in [-0.5, 0.5], y in [0, 1], z in [-0.5, 0.5].
        let torso = box_mesh(0.0, 0.5, 0.0, 0.5, 0.5, 0.5);
        // Arm box extending to +X, tucked inside torso at x = 0.25 .. 1.25.
        let mut arm = box_mesh(0.75, 0.5, 0.0, 0.5, 0.2, 0.2);
        // Remove the -X cap (face index 3 -> indices 18..24) which lies at x = 0.25,
        // strictly inside the torso!
        arm.indices.drain(18..24);

        let mut hidden_model = torso.clone();
        append(&mut hidden_model, &arm);
        let r_hidden = run(&hidden_model, Profile::Rigid);
        assert!(r_hidden.findings.is_empty(), "{:?}", r_hidden.findings);
        assert_eq!(r_hidden.hidden_open_borders(), 1);
        assert_eq!(r_hidden.visible_open_borders(), 0);
        assert!(r_hidden.passes());

        // Same model on `prop`: hidden border is NOT exempted.
        let r_prop = run(&hidden_model, Profile::Prop);
        assert!(
            r_prop
                .findings
                .iter()
                .any(|f| f.check == Check::OpenBorders)
        );
        assert!(!r_prop.passes());

        // Now remove the +X cap (outer end at x = 1.25, outside the torso) instead.
        let mut arm_vis = box_mesh(0.75, 0.5, 0.0, 0.5, 0.2, 0.2);
        arm_vis.indices.drain(12..18); // +X face
        let mut visible_model = torso;
        append(&mut visible_model, &arm_vis);
        let r_vis = run(&visible_model, Profile::Rigid);
        assert_eq!(r_vis.visible_open_borders(), 1);
        assert_eq!(r_vis.hidden_open_borders(), 0);
        assert!(!r_vis.passes());
    }

    #[test]
    fn findings_report_joint_name_and_position_in_metres() {
        let mut m = box_mesh(0.0, 0.5, 0.0, 0.5, 0.5, 0.5);
        m.indices.truncate(m.indices.len() - 3);
        let nv = m.positions.len();
        m.skeleton = Some(SkeletonData {
            joint_of_vertex: vec![0; nv],
            joints: vec![JointData {
                parent: -1,
                inverse_bind: [
                    [1.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0],
                ],
                rest: Trs::IDENTITY,
            }],
            clips: Vec::new(),
        });
        let blob = m.encode().unwrap();
        let joint_names = vec!["elbow_l".to_string()];
        let r = analyze_tmdl(
            &blob,
            &TopologyOptions {
                profile: Some(Profile::Prop),
                joint_names: &joint_names,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(r.findings.len(), 1);
        assert_eq!(r.findings[0].joint.as_deref(), Some("elbow_l"));
        assert!(
            r.findings[0].message.contains("elbow_l"),
            "{}",
            r.findings[0].message
        );
        assert!(
            r.findings[0].message.contains(" m"),
            "{}",
            r.findings[0].message
        );
    }

    #[test]
    fn topology_decl_validation_checks_names_and_reason() {
        let ok = TopologyDecl {
            profile: Some("rigid".into()),
            allow: vec!["open-borders".into()],
            reason: Some("terrain sheet".into()),
        };
        assert!(ok.validate("hill").is_ok());

        let missing_reason = TopologyDecl {
            profile: None,
            allow: vec!["open-borders".into()],
            reason: None,
        };
        let e = missing_reason.validate("hill").unwrap_err();
        assert!(e.contains("hill") && e.contains("reason"), "{e}");

        let bad_check = TopologyDecl {
            profile: None,
            allow: vec!["bogus".into()],
            reason: Some("x".into()),
        };
        let e = bad_check.validate("hill").unwrap_err();
        assert!(
            e.contains("hill") && e.contains("bogus") && e.contains("open-borders"),
            "{e}"
        );

        let bad_profile = TopologyDecl {
            profile: Some("bendy".into()),
            allow: Vec::new(),
            reason: None,
        };
        let e = bad_profile.validate("hill").unwrap_err();
        assert!(
            e.contains("hill") && e.contains("bends, rigid, prop"),
            "{e}"
        );
    }
}
