//! The Scene view's marks over the items (colliders, pins, what is selected)
//! of a large scene, kept as a picture from frame to frame (issue #329). They
//! are tens of thousands of lines, the same ones until the camera moves: egui
//! would turn them into triangles again on every frame. What an edit moves
//! leaves the picture and is drawn over it, so a drag redraws only what is
//! dragged.

use std::collections::BTreeSet;
use std::ops::Range;

use eframe::egui::{self, Color32, Id, LayerId, Order, Painter, Pos2, Rect, TextureId, Vec2};
use eframe::egui_wgpu::{self, RenderState, ScreenDescriptor, wgpu};

use trino_scene::Target;

use crate::gizmo::Proj;
use crate::kept::Content;

/// Up to this many items everything is drawn every frame.
const LIVE: usize = 200;
/// More items than this out of the picture, and everything is drawn until
/// the scene is still again.
const MAX_LOOSE: usize = 256;

/// What every mark depends on.
#[derive(Clone, PartialEq)]
pub struct Frame {
    proj: Proj,
    clip: Rect,
    window: Vec2,
    pixels_per_point: f32,
    /// The size of the texture glyphs and discs are read from.
    atlas: [usize; 2],
    /// The baked assets' generation, the physics cells shown loaded or which
    /// selection it is, the platform the scene is resolved for.
    of: (u64, u64, Target),
}

impl Frame {
    pub fn new(painter: &Painter, proj: &Proj, of: (u64, u64, Target)) -> Frame {
        let ctx = painter.ctx();
        Frame {
            proj: *proj,
            clip: painter.clip_rect(),
            window: ctx.content_rect().max.to_vec2(),
            pixels_per_point: painter.pixels_per_point(),
            atlas: ctx.fonts(|f| f.font_image_size()),
            of,
        }
    }
}

/// The marks of the items that are not `loose`, on the GPU.
struct Picture<K> {
    content: Content,
    /// What each item's marks were made from; `None` has none.
    of: Vec<Option<K>>,
    /// The items whose marks are not in it.
    loose: BTreeSet<usize>,
}

/// One kind of marks; `K` is all of an item that they show.
pub struct Overlay<K> {
    /// The last frame, to tell a still view from a moving one.
    last: Option<(Frame, Content)>,
    picture: Option<Picture<K>>,
    canvas: Option<Canvas>,
    /// Up to this many items nothing is kept ([`LIVE`]; tests compare).
    pub live: usize,
    /// Items whose marks were made in the last frame.
    pub made: usize,
}

impl<K> Default for Overlay<K> {
    fn default() -> Self {
        Overlay {
            last: None,
            picture: None,
            canvas: None,
            live: LIVE,
            made: 0,
        }
    }
}

/// The items to mark, by their place in the scene: how many, which one looks
/// different for being selected, and which a drag would move.
pub struct Items<'a> {
    pub all: usize,
    pub selected: Option<usize>,
    pub held: &'a [Range<usize>],
}

/// Where marks are drawn to.
#[derive(Clone, Copy, PartialEq)]
pub enum Into {
    /// The frame, as they are in it.
    Frame,
    /// The picture, for many frames.
    Picture,
}

impl Items<'_> {
    /// The items to have out of the picture before they change: painting it
    /// again is for the click, not for the first frame of the drag.
    fn apart(&self) -> impl Iterator<Item = usize> {
        let held: usize = self.held.iter().map(|r| r.len()).sum();
        let held = (held <= MAX_LOOSE / 2).then(|| self.held.iter().cloned().flatten());
        self.selected.into_iter().chain(held.into_iter().flatten())
    }
}

impl<K: PartialEq> Overlay<K> {
    /// Mark `items` with `draw`; `key` is what it shows of one. What it is
    /// told to draw for the picture must show nothing of this frame alone,
    /// as what the pointer is over.
    pub fn show(
        &mut self,
        (painter, gpu): (&Painter, &RenderState),
        (frame, content): (Frame, Content),
        items: Items,
        key: impl Fn(usize) -> Option<K>,
        draw: impl Fn(&Painter, Range<usize>, Into),
    ) {
        let all = items.all;
        self.made = all;
        if all <= self.live {
            (self.picture, self.canvas, self.last) = (None, None, None);
            return draw(painter, 0..all, Into::Frame);
        }
        let last = self.last.replace((frame.clone(), content));
        let still = last.as_ref().is_some_and(|(f, _)| *f == frame);
        if !still {
            self.picture = None;
        }
        let mut stale = false;
        if let Some(p) = &mut self.picture {
            stale = !p.update(content, all, &key);
            for i in items.apart() {
                stale |= p.loosen(i);
            }
            if p.of.len() != all || p.loose.len() > MAX_LOOSE {
                self.picture = None;
            }
        }
        if self.picture.is_none() {
            if last != Some((frame.clone(), content)) {
                // It moves: a picture would last for one frame.
                painter.ctx().request_repaint();
                return draw(painter, 0..all, Into::Frame);
            }
            self.picture = Some(Picture {
                content,
                of: (0..all).map(&key).collect(),
                loose: items.apart().collect(),
            });
            stale = true;
        }
        let Some(p) = &self.picture else { return };
        self.made = p.loose.len();
        let canvas = self.canvas.get_or_insert_with(|| Canvas::new(gpu));
        if stale {
            self.made = all;
            let still = |painter: &Painter| {
                for run in runs(&p.loose, all) {
                    draw(painter, run, Into::Picture);
                }
            };
            canvas.paint(gpu, painter, frame.window, still);
        }
        canvas.show(painter);
        for &i in &p.loose {
            draw(painter, i..i + 1, Into::Frame);
        }
    }

    /// Did the last frame show the mark of item `i` in the picture?
    pub fn pictures(&self, i: usize) -> bool {
        self.picture.as_ref().is_some_and(|p| !p.loose.contains(&i))
    }
}

impl<K: PartialEq> Picture<K> {
    /// Take the items that changed since out of it. False when it has to be
    /// painted again without them.
    fn update(&mut self, content: Content, all: usize, key: impl Fn(usize) -> Option<K>) -> bool {
        if std::mem::replace(&mut self.content, content) == content {
            return true;
        }
        let mut good = true;
        for i in 0..all.min(self.of.len()) {
            if self.of[i] != key(i) {
                good &= !self.loosen(i);
            }
        }
        good
    }

    /// Take an item out of it. True when marks of it were in.
    fn loosen(&mut self, i: usize) -> bool {
        self.loose.insert(i) && self.of.get(i).is_some_and(Option::is_some)
    }
}

/// `0..len` without `out`.
fn runs(out: &BTreeSet<usize>, len: usize) -> Vec<Range<usize>> {
    let mut runs = Vec::with_capacity(out.len() + 1);
    let mut from = 0;
    for &i in out.iter().filter(|i| **i < len) {
        runs.push(from..i);
        from = i + 1;
    }
    runs.push(from..len);
    runs
}

/// A transparent picture of the window's size that egui paints into.
struct Canvas {
    renderer: egui_wgpu::Renderer,
    view: Option<(wgpu::TextureView, [u32; 2])>,
    id: Option<TextureId>,
    /// Where it goes: the window.
    rect: Rect,
    main: RenderState,
}

impl Canvas {
    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    fn new(gpu: &RenderState) -> Canvas {
        let options = egui_wgpu::RendererOptions {
            dithering: false,
            ..Default::default()
        };
        Canvas {
            renderer: egui_wgpu::Renderer::new(&gpu.device, Self::FORMAT, options),
            view: None,
            id: None,
            rect: Rect::NOTHING,
            main: gpu.clone(),
        }
    }

    /// What egui would show of `draw`, over nothing.
    fn paint(
        &mut self,
        gpu: &RenderState,
        painter: &Painter,
        window: Vec2,
        draw: impl FnOnce(&Painter),
    ) {
        let ctx = painter.ctx();
        let (device, queue) = (&gpu.device, &gpu.queue);
        let pixels_per_point = painter.pixels_per_point();
        // A layer of its own, emptied right after: nothing of it is shown.
        let layer = LayerId::new(Order::Background, Id::new("overlay-picture"));
        draw(&Painter::new(ctx.clone(), layer, painter.clip_rect()));
        let shapes = ctx.graphics_mut(|g| std::mem::take(g.entry(layer)));
        let shapes = shapes.all_entries().cloned().collect();
        let jobs = ctx.tessellate(shapes, pixels_per_point);

        let size = window * pixels_per_point;
        let size = [size.x, size.y].map(|v| (v.round() as u32).max(1));
        self.rect = Rect::from_min_size(
            Pos2::ZERO,
            Vec2::new(size[0] as f32, size[1] as f32) / pixels_per_point,
        );
        if self.view.as_ref().map(|v| v.1) != Some(size) {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("overlay picture"),
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: Self::FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&Default::default());
            let mut main = gpu.renderer.write();
            if let Some(id) = self.id.take() {
                main.free_texture(&id);
            }
            let nearest = wgpu::FilterMode::Nearest;
            self.id = Some(main.register_native_texture(device, &view, nearest));
            self.view = Some((view, size));
        }
        let Some((view, _)) = &self.view else { return };
        let atlas = ctx.fonts(|f| f.image());
        let atlas = egui::epaint::ImageDelta::full(atlas, egui::TextureOptions::LINEAR);
        self.renderer
            .update_texture(device, queue, TextureId::default(), &atlas);
        let screen = ScreenDescriptor {
            size_in_pixels: size,
            pixels_per_point,
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        let more = self
            .renderer
            .update_buffers(device, queue, &mut encoder, &jobs, &screen);
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("overlay picture"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            self.renderer
                .render(&mut pass.forget_lifetime(), &jobs, &screen);
        }
        queue.submit(more.into_iter().chain([encoder.finish()]));
    }

    fn show(&self, painter: &Painter) {
        if let Some(id) = self.id {
            let all = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
            painter.image(id, self.rect, all, Color32::WHITE);
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        if let Some(id) = self.id.take() {
            self.main.renderer.write().free_texture(&id);
        }
    }
}

/// A glyph laid out once for many places; its colour is given where it is
/// drawn.
pub fn glyph(painter: &Painter, text: &str, size: f32) -> std::sync::Arc<egui::Galley> {
    let font = egui::FontId::proportional(size);
    painter.layout_no_wrap(text.to_string(), font, Color32::PLACEHOLDER)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_runs_leave_out_what_is_loose() {
        let runs = |out: &[usize]| runs(&out.iter().copied().collect(), 5);
        assert_eq!(runs(&[]), std::slice::from_ref(&(0..5)));
        assert_eq!(runs(&[0, 3]), [0..0, 1..3, 4..5]);
        assert_eq!(runs(&[4, 9]), [0..4, 5..5]);
    }
}
