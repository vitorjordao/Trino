//! The meshes a game made while it runs and asked to be kept
//! (`DynamicMesh::kept`, ADR 0095): which ones there are, and what a draw of
//! each is decided by. Their streams are the GPU T&L's
//! (`GpuTnl::keep_dynamic`), marked with the writing they hold, so whatever
//! drops a stream (a device without room, another renderer) only makes the
//! next draw send it again.

use std::collections::HashMap;

use trino_core::render3d::MeshLayout;
use trino_core::{DynamicMesh, ModelId, SpriteId};

use super::PcRenderer;

/// Frames without a draw after which a mesh is let go of.
const IDLE: u64 = 600;
/// Frames between two looks for idle ones.
const TIDY: u64 = 64;
/// How many are held; past them a mesh is sent every frame, as one that isn't
/// kept.
const MOST: usize = 16_384;

/// What the version doesn't have to tell.
type Shape = (usize, usize, bool, Option<SpriteId>);

fn shape(m: &DynamicMesh<'_>) -> Shape {
    (m.vertices.len(), m.indices.len(), m.uvs, m.texture)
}

struct Entry {
    /// Its key in the renderer's tables. (No stream of it is under slot 0, so
    /// `MemoryPolicy::release_meshes` never takes its blob: no host has another.)
    key: u32,
    version: u64,
    shape: Shape,
    layout: MeshLayout,
    /// The writing it is at: no two contents have the same.
    rev: u64,
    /// The frame of its last draw.
    drawn: u64,
    doomed: bool,
}

/// A kept mesh as a draw needs it.
#[derive(Clone, Copy)]
pub(super) struct Held {
    pub key: u32,
    pub rev: u64,
    pub layout: MeshLayout,
}

#[derive(Default)]
pub(super) struct KeptMeshes {
    held: HashMap<u64, Entry>,
    /// Keys nobody uses, and how many there are in all.
    free: Vec<u32>,
    made: u32,
    frame: u64,
    doomed: bool,
}

impl KeptMeshes {
    /// Whether `mesh` is the one held: it was checked then.
    pub fn knows(&self, mesh: &DynamicMesh<'_>) -> bool {
        let entry = mesh.keep.and_then(|k| Some((k, self.held.get(&k.id)?)));
        entry.is_some_and(|(k, e)| (e.version, e.shape) == (k.version, shape(mesh)))
    }

    /// The game drew `id` empty.
    pub fn release(&mut self, id: u64) {
        if let Some(e) = self.held.get_mut(&id) {
            e.doomed = true;
            self.doomed = true;
        }
    }

    /// The keys in use.
    pub fn keys(&self) -> impl Iterator<Item = u32> {
        self.held.values().map(|e| e.key)
    }
}

impl PcRenderer {
    /// How many meshes `DynamicMesh::kept` has the renderer hold.
    pub fn kept_meshes(&self) -> usize {
        self.kept.held.len()
    }

    /// The checked `mesh` as it is held, for a draw of it now. `None`: draw it
    /// as any dynamic mesh. It isn't to be kept, or too many are, or this
    /// frame drew its `id` with other content, which the GPU has yet to read.
    pub(super) fn keep_mesh(&mut self, mesh: &DynamicMesh<'_>) -> Option<Held> {
        let id = mesh.keep?;
        let known = self.kept.knows(mesh);
        let kept = &mut self.kept;
        let frame = kept.frame;
        if known {
            let e = kept.held.get_mut(&id.id)?;
            (e.drawn, e.doomed) = (frame, false);
            return Some(Held {
                key: e.key,
                rev: e.rev,
                layout: e.layout,
            });
        }
        let key = match kept.held.get(&id.id) {
            Some(e) if e.drawn == frame => return None,
            Some(e) => e.key,
            None if kept.held.len() >= MOST => return None,
            None => kept.free.pop().unwrap_or_else(|| {
                kept.made += 1;
                ModelId::from_path(&format!("trino/kept-mesh/{}", kept.made)).0
            }),
        };
        self.draw_report.name(key, &format!("kept mesh {}", id.id));
        // Blob and shadows were the old content's.
        self.meshes.remove(&key);
        self.mesh_written(key);
        let held = Held {
            key,
            rev: self.mesh_rev,
            layout: MeshLayout::without_vertices(mesh),
        };
        let entry = Entry {
            key,
            version: id.version,
            shape: shape(mesh),
            layout: held.layout,
            rev: held.rev,
            drawn: frame,
            doomed: false,
        };
        self.kept.held.insert(id.id, entry);
        Some(held)
    }

    /// Let go of the ones the game released, and now and then of those it no
    /// longer draws: the frame that may have used them is with the GPU.
    pub(super) fn age_kept_meshes(&mut self) {
        let kept = &mut self.kept;
        kept.frame += 1;
        let now = kept.frame;
        if !std::mem::take(&mut kept.doomed) && !now.is_multiple_of(TIDY) {
            return;
        }
        let mut gone = Vec::new();
        kept.held.retain(|_, e| {
            let stays = !e.doomed && now - e.drawn <= IDLE;
            if !stays {
                gone.push(e.key);
            }
            stays
        });
        for &key in &gone {
            self.meshes.remove(&key);
            self.mesh_revs.remove(&key);
            if let Some(gpu) = &mut self.gpu {
                gpu.forget_mesh(key);
            }
        }
        self.kept.free.extend(gone);
    }
}
