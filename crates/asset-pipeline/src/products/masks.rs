//! Painted instances: per-instance vertex masks (issue #372).

use std::collections::BTreeMap;

use trino_core::ModelId;

use super::decals::Burns;
use super::key::Fnv;
use super::{Edit, GenModel, Input, Kind, Problem, Products, gen_name, groups_for};

/// A receiver a burned decal colored (issue #373) draws its own copy of its
/// mesh. (Painted masks, issue #372, go into the same copy.)
pub(crate) fn run(input: &Input<'_, '_>, burns: &Burns, out: &mut Products) {
    // (Pieces of a run share a name.)
    let mut named: BTreeMap<&str, u32> = BTreeMap::new();
    for (&index, colors) in burns {
        let item = &input.resolved.items[index as usize];
        let Some(mesh) = input.world.mesh(index) else {
            continue;
        };
        let nth = named.entry(item.name.as_str()).or_default();
        let identity = match *nth {
            0 => item.name.clone(),
            n => format!("{}|{n}", item.name),
        };
        *nth += 1;
        let name = gen_name(input.req.scene, Kind::Paint, &identity);
        let mut mesh = mesh.clone();
        mesh.colors.clone_from(colors);
        let tmdl = match mesh.encode() {
            Ok(tmdl) => tmdl,
            Err(message) => {
                out.problems.push(Problem {
                    owner: item.owner.clone(),
                    message: format!("{}: {message}", item.name),
                });
                continue;
            }
        };
        let mut hash = Fnv::new();
        hash.bytes(&tmdl);
        out.edits.push((
            index,
            Edit::Model {
                model: out.models.len(),
                lod: item.lod.clone(),
            },
        ));
        out.models.push(GenModel {
            id: ModelId::from_path(&name),
            name,
            kind: Kind::Paint,
            hash: hash.0,
            groups: groups_for(
                input.req.manifest,
                &format!("scenes/{}", input.req.scene),
                &input.resolved.cell_groups,
                Some(item.cell),
            ),
            tris: (mesh.indices.len() / 3) as u32,
            tmdl,
            from: 1,
        });
    }
}
