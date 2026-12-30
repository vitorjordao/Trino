//! What a glTF says of itself before the bake drops or snaps it: its images
//! and its skin weights. `cargo xtask model intake` (issue #403) reports them.

use std::path::Path;

/// The file as its author left it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Source {
    /// Width and height of every image.
    pub images: Vec<(u32, u32)>,
    pub skin: Option<Skin>,
}

/// The largest skin of the file and the weights of all its vertices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Skin {
    pub joints: usize,
    /// Most joints one vertex follows (up to 8 are read).
    pub most_weights: usize,
    /// Vertices that follow no joint: they stay behind when it moves.
    pub unweighted: usize,
}

/// Open a `.glb`/`.gltf` with its images and buffers.
pub fn read(path: &Path) -> Result<Source, String> {
    let (doc, buffers, images) = gltf::import(path).map_err(|e| e.to_string())?;
    let mut skin = doc.skins().map(|s| s.joints().count()).max().map(|j| Skin {
        joints: j,
        ..Skin::default()
    });
    if let Some(skin) = &mut skin {
        // Only the meshes a skinned node draws: a sword beside the body has
        // no weights and needs none.
        let skinned = doc.nodes().filter(|n| n.skin().is_some());
        for p in skinned
            .filter_map(|n| n.mesh())
            .flat_map(|m| m.primitives())
        {
            let reader = p.reader(|b| buffers.get(b.index()).map(|d| &d.0[..]));
            let sets: Vec<Vec<[f32; 4]>> = (0..2)
                .filter_map(|s| reader.read_weights(s).map(|w| w.into_f32().collect()))
                .collect();
            for v in 0..reader.read_positions().map_or(0, |p| p.count()) {
                let n = sets
                    .iter()
                    .filter_map(|s| s.get(v))
                    .flatten()
                    .filter(|&&w| w > 0.0)
                    .count();
                skin.most_weights = skin.most_weights.max(n);
                skin.unweighted += usize::from(n == 0);
            }
        }
    }
    Ok(Source {
        images: images.iter().map(|i| (i.width, i.height)).collect(),
        skin,
    })
}
