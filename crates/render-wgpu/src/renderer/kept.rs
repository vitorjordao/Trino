//! The meshes a game made while it runs and asked to be kept
//! (`DynamicMesh::kept`, ADR 0095): which ones there are, and what a draw of
//! each is decided by. Their streams are the GPU T&L's
//! (`GpuTnl::keep_dynamic`), marked with the writing they hold, so whatever
//! drops a stream (a device without room, another renderer) only makes the
//! next draw send it again.

//!
//! Data handed over under a known version isn't looked at until something has
//! to be written from it, a stream or a blob the mesh doesn't have (yet, or any
//! more); it is checked then, like any other.

use std::collections::HashMap;

use trino_core::render3d::MeshLayout;
use trino_core::{DynamicMesh, Mat34, ModelId, ModelParams, ShadowCast, SpriteId, StateHasher};

use super::{PcRenderer, gpu_tnl};
use trino_core::dynamic_mesh::DropReason;
use trino_core::shadow::ShadowTier;

/// Frames without a draw after which a mesh is let go of.
const IDLE: u64 = 600;
/// Frames between two looks for idle ones.
const TIDY: u64 = 64;
/// How many are held; past them, or past `MemoryPolicy::kept_meshes` bytes, a
/// mesh is sent every frame, as one that isn't kept.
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
    /// The game let go of it: it goes with the frame, and stands for nothing
    /// drawn from then on.
    doomed: bool,
    /// What its blob takes.
    blob: u64,
    /// Strict mode: a digest of the data it was made from. `None` once it was
    /// said to differ.
    digest: Option<u64>,
}

/// Every bit of `mesh` that a draw may read.
fn digest(mesh: &DynamicMesh<'_>) -> u64 {
    let mut h = StateHasher::new();
    for v in mesh.vertices {
        let (p, n) = (v.position, v.normal);
        for f in [p.x, p.y, p.z, n.x, n.y, n.z, v.uv.x, v.uv.y] {
            h.u32(f.to_bits());
        }
        h.u32(u32::from_le_bytes([
            v.color.r, v.color.g, v.color.b, v.color.a,
        ]));
    }
    for &i in mesh.indices {
        h.u32(i as u32);
    }
    h.value()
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
    /// The keys that got other content this frame: the streams not written
    /// again go with it.
    changed_keys: Vec<u32>,
    /// The sum of their [`Entry::blob`].
    blobs: u64,
    /// The most they may take since the GPU had no room.
    cut: Option<u64>,
    /// How many were said to have changed under their version.
    changed: u32,
}

impl KeptMeshes {
    /// Whether `mesh` is the one held, by its name and its sizes: the data
    /// that came with it then was checked, not the one that comes now.
    pub fn knows(&self, mesh: &DynamicMesh<'_>) -> bool {
        let entry = mesh.keep.and_then(|k| Some((k, self.held.get(&k.id)?)));
        entry.is_some_and(|(k, e)| !e.doomed && (e.version, e.shape) == (k.version, shape(mesh)))
    }

    /// The blob of `id` takes `bytes` now.
    fn blob(&mut self, id: u64, bytes: u64) {
        if let Some(e) = self.held.get_mut(&id) {
            self.blobs = self.blobs - e.blob + bytes;
            e.blob = bytes;
        }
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

    /// What they take, on the GPU and beside it: up to
    /// [`MemoryPolicy::kept_meshes`](super::MemoryPolicy::kept_meshes), and
    /// less after [`forget_gpu_meshes`](Self::forget_gpu_meshes).
    pub fn kept_mesh_bytes(&self) -> u64 {
        self.kept.blobs + self.gpu.as_ref().map_or(0, |g| g.kept_bytes())
    }

    /// How many times the renderer walked its whole table of GPU streams to
    /// drop some: for tests, as letting go of kept meshes must not.
    #[doc(hidden)]
    pub fn mesh_table_sweeps(&self) -> u64 {
        self.gpu.as_ref().map_or(0, |g| g.sweeps())
    }

    /// How many meshes strict mode found with other data under an old version
    /// (each said once on stderr). It reads every kept mesh it draws, which
    /// nothing else does.
    pub fn kept_meshes_changed(&self) -> u32 {
        self.kept.changed
    }

    fn kept_room(&self) -> u64 {
        let most = self.memory.policy.kept_meshes;
        let most = self.kept.cut.map_or(most, |cut| cut.min(most));
        most.saturating_sub(self.kept_mesh_bytes())
    }

    /// The GPU had no room: from the first such time that finds meshes held,
    /// they may take half of what they took then, and never more again in this
    /// renderer. Not less than a 32nd of the policy, though: little may be held
    /// when the refusal comes, and that is not what there was no room for.
    /// Their blobs go too, so that what is held fits under that.
    pub(super) fn cut_kept_room(&mut self) {
        let held = self.kept_mesh_bytes();
        if held == 0 || self.kept.cut.is_some() {
            return;
        }
        self.kept.cut = Some((held / 2).max(self.memory.policy.kept_meshes / 32));
        for e in self.kept.held.values_mut() {
            self.meshes.remove(&e.key);
            e.blob = 0;
        }
        self.kept.blobs = 0;
    }

    /// The `mesh` as it is held, for a draw of it now. `None`: draw it
    /// as any dynamic mesh. It isn't to be kept, or too many are, or this
    /// frame drew its `id` with other content, which the GPU has yet to read.
    pub(super) fn keep_mesh(&mut self, mesh: &DynamicMesh<'_>) -> Option<Held> {
        let id = mesh.keep?;
        let known = self.kept.knows(mesh);
        let digest = self.strict.then(|| digest(mesh));
        let kept = &mut self.kept;
        let frame = kept.frame;
        if known {
            let e = kept.held.get_mut(&id.id)?;
            e.drawn = frame;
            if let (Some(was), Some(is)) = (e.digest, digest)
                && was != is
            {
                e.digest = None;
                kept.changed += 1;
                eprintln!(
                    "strict mode: the kept mesh {} has other data under its version {}: what is \
                     held of the old one is drawn, and this data only where nothing is (past \
                     MemoryPolicy::kept_meshes, or a copy let go of). Give other data another \
                     version, also after a level starts over (DynamicMesh::kept).",
                    id.id, id.version
                );
            }
            return Some(Held {
                key: e.key,
                rev: e.rev,
                layout: e.layout,
            });
        }
        let key = match kept.held.get(&id.id) {
            Some(e) if e.drawn == frame => return None,
            Some(e) => {
                // (The old streams' room is the new content's from here on.)
                if let Some(gpu) = &mut self.gpu {
                    gpu.unwrite_kept(e.key);
                }
                kept.changed_keys.push(e.key);
                e.key
            }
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
            blob: 0,
            digest,
        };
        self.kept.blob(id.id, 0);
        self.kept.held.insert(id.id, entry);
        Some(held)
    }

    /// `draw_mesh` of a mesh held since an earlier call, or from this one on.
    /// What it casts is a model's shadow, read from its blob, so the maps can
    /// tell that it stood still. `known`: its data wasn't checked. `false`:
    /// nothing was drawn, for want of room; it is a mesh like any other.
    pub(super) fn draw_kept(
        &mut self,
        (held, known): (Held, bool),
        call: u32,
        mesh: &DynamicMesh<'_>,
        matrix: &Mat34,
        params: &ModelParams,
    ) -> bool {
        let (key, id) = (held.key, mesh.keep.map_or(0, |k| k.id));
        let max = self.caps.max_dynamic_vertices as usize;
        let good = || !known || mesh.check(max).is_ok();
        // As for a slot, but what the CPU once read stays for the next frame.
        // (A blob shadow is made from the sphere alone.)
        let shape = matches!(params.shadow, ShadowCast::Mesh | ShadowCast::Auto { .. });
        let cast = self.shadows.tier() >= ShadowTier::Planar || !self.lamp_marks.is_empty();
        let read = shape && cast || !self.gpu_tnl_active() || self.texture_blends(mesh, params);
        let mut whole = self.meshes.contains_key(&key);
        if !whole && read {
            whole = good();
            if whole && !self.blob_fits(mesh) {
                return false;
            }
            whole = whole && self.write_kept_blob(key, id, mesh);
            if !whole {
                self.drop_mesh(call, mesh, DropReason::Invalid);
                return true;
            }
        } else if !whole {
            self.meshes.insert(key, (Vec::new(), held.layout));
        }
        if params.shadow.casts() {
            self.cast_shadow(ModelId(key), matrix, params);
        }
        let stats = self.frame_stats;
        self.dyn_kept += 1;
        self.frame_stats.dynamic_meshes += 1;
        let (params, on_gpu, on_cpu) = self.draw_as_model(key, matrix, params);
        let mut drawn = true;
        let room = self.kept_room();
        if on_gpu && let Some(gpu) = &mut self.gpu {
            let (at, data) = ((key, held.rev), (mesh, good));
            match gpu.keep_dynamic(&self.device, &self.queue, at, data, &params, room) {
                gpu_tnl::Kept::Sent(bytes) => self.times.dynamic_bytes += bytes as u32,
                gpu_tnl::Kept::Invalid => drawn = false,
                gpu_tnl::Kept::Full => {
                    let (k, slot) = self.dynamic_slot();
                    self.retire_dynamic(k);
                    self.dyn_kept -= 1;
                    let [from, at] = [key, slot].map(|k| gpu_tnl::mesh_key(k, 0));
                    if let Some(gpu) = &mut self.gpu {
                        gpu.rekey(from, at);
                        let bytes = gpu.write_dynamic(&self.device, &self.queue, at, mesh, &params);
                        self.times.dynamic_bytes += bytes as u32;
                    }
                }
            }
        }
        if !whole {
            // (No mesh without vertices outlives the call.)
            self.meshes.remove(&key);
            if let Some(jobs) = on_cpu {
                if !good() {
                    drawn = false;
                } else if self.blob_fits(mesh) {
                    drawn = self.write_kept_blob(key, id, mesh);
                } else {
                    let (k, slot) = self.dynamic_slot();
                    self.dyn_kept -= 1;
                    drawn = self.write_dynamic_blob(k, mesh);
                    self.cpu_jobs[jobs..]
                        .iter_mut()
                        .for_each(|j| j.model = slot);
                }
            }
        }
        if !drawn {
            self.undo_jobs(on_cpu.unwrap_or(self.cpu_jobs.len()));
            self.dyn_kept -= 1;
            self.frame_stats = stats;
            self.drop_mesh(call, mesh, DropReason::Invalid);
        }
        true
    }

    fn blob_fits(&self, mesh: &DynamicMesh<'_>) -> bool {
        // (One with no length is refused where it is written.)
        mesh.tmdl_len()
            .is_none_or(|len| len as u64 <= self.kept_room())
    }

    fn write_kept_blob(&mut self, key: u32, id: u64, mesh: &DynamicMesh<'_>) -> bool {
        let written = self.write_blob(key, Vec::new(), mesh);
        if written {
            let len = self.meshes.get(&key).map_or(0, |(b, _)| b.len());
            self.kept.blob(id, len as u64);
        }
        written
    }

    /// Let go of the ones the game released, and now and then of those it no
    /// longer draws: the frame that may have used them is with the GPU.
    pub(super) fn age_kept_meshes(&mut self) {
        let kept = &mut self.kept;
        kept.frame += 1;
        let now = kept.frame;
        for key in kept.changed_keys.drain(..) {
            if let Some(gpu) = &mut self.gpu {
                gpu.drop_unwritten(key);
            }
        }
        if !std::mem::take(&mut kept.doomed) && !now.is_multiple_of(TIDY) {
            return;
        }
        let mut gone = Vec::new();
        kept.held.retain(|_, e| {
            let stays = !e.doomed && now - e.drawn <= IDLE;
            if !stays {
                gone.push(e.key);
                kept.blobs -= e.blob;
            }
            stays
        });
        for &key in &gone {
            self.meshes.remove(&key);
            self.mesh_revs.remove(&key);
            self.shapes.forget(gpu_tnl::mesh_key(key, 0));
            if let Some(gpu) = &mut self.gpu {
                gpu.forget_kept(key);
            }
        }
        self.kept.free.extend(gone);
    }
}
