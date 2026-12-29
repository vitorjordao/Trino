//! Layout audit for the UI tests: no widget may run off the window
//! sideways, and no two widgets may sit on top of each other. Runs over the
//! accessibility tree egui_kittest exposes, so it sees every label, button,
//! check box, combo and field a user would — in any panel, at any window
//! size the test picks.
//!
//! What it catches: text that does not fit a narrow inspector and pushes a
//! button out of view, a row whose widgets overlap after a label grew, a
//! menu that opens past the window's edge. What it cannot see: text egui
//! truncates on purpose (with "…"), and painter-only overlays (no node).

use eframe::egui::{self, accesskit::Role};
use egui_kittest::kittest::{NodeT, Queryable};

/// Roles of the widgets the audit checks (leaves a user reads or clicks).
fn audited(role: Role) -> bool {
    matches!(
        role,
        Role::Label
            | Role::Button
            | Role::CheckBox
            | Role::RadioButton
            | Role::ComboBox
            | Role::TextInput
            | Role::MultilineTextInput
            | Role::SpinButton
            | Role::Slider
            | Role::Link
            | Role::Tab
            | Role::MenuItem
    )
}

#[derive(Clone, Debug)]
pub struct Widget {
    pub role: Role,
    pub label: String,
    /// Where it is laid out (may run past its panel: that is a bug).
    pub rect: egui::Rect,
    /// The part its clip region shows (overlaps are judged on this).
    pub visible: egui::Rect,
    /// On a layer drawn over everything (a toast, a tooltip): it covers
    /// what is under it by design, so it never counts as an overlap.
    pub floating: bool,
    /// On a layer above the panels (a window, a menu, a dialog): it covers
    /// the panels by design, so it only overlaps other front widgets.
    pub front: bool,
}

/// A widget's rect as egui keeps it, the part its clip region shows,
/// [`Widget::floating`] and [`Widget::front`].
type Clipped = (egui::Rect, egui::Rect, bool, bool);

/// A text that wraps in the middle of a row is one node over a rect of its
/// own per row, one after the other: the ones that fill `rect` together.
fn rows_of(rect: egui::Rect, clipped: &[Clipped]) -> Option<Vec<Clipped>> {
    let inside = rect.expand(0.5);
    let fills =
        |r: egui::Rect| (r.min - rect.min).length() < 0.5 && (r.max - rect.max).length() < 0.5;
    // (A rect as large as the text is its row's, or itself. From the end:
    // what stands before the text in its first row is not part of it.)
    let row = |c: &&Clipped| inside.contains_rect(c.0) && !fills(c.0);
    (0..clipped.len()).rev().find_map(|i| {
        let mut whole = egui::Rect::NOTHING;
        let end = clipped[i..].iter().take_while(row).position(|c| {
            whole = whole.union(c.0);
            fills(whole)
        })?;
        Some(clipped[i..=i + end].to_vec())
    })
}

/// Every audited widget on screen (with a non-empty rect; a text that wraps
/// in the middle of a row is one for each of its rows). With `ctx`,
/// widgets a scroll area or a panel clips away entirely are left out, and
/// `visible` is the part that shows (accessibility rects are unclipped).
pub fn widgets<'t, Q, N>(q: &'t Q, ctx: Option<&egui::Context>) -> Vec<Widget>
where
    Q: Queryable<'t, 't, N>,
    N: NodeT<'t> + 't,
{
    // egui's own widget rects carry the clipped `interact_rect` and the
    // layer; match them to accessibility nodes by their (unclipped) rect.
    let mut clipped: Vec<Clipped> = Vec::new();
    if let Some(ctx) = ctx {
        ctx.viewport(|v| {
            for pass in [&v.prev_pass, &v.this_pass] {
                for (layer, rects) in pass.widgets.layers() {
                    let floating = layer.order >= egui::Order::Tooltip;
                    let front = layer.order > egui::Order::Background;
                    for w in rects {
                        clipped.push((w.rect, w.interact_rect, floating, front));
                    }
                }
            }
        });
    }
    q.query_all_by(|n| audited(n.role()) && n.children().next().is_none())
        .filter_map(|n| {
            let ak = n.accesskit_node();
            let b = ak.bounding_box()?;
            let rect = egui::Rect::from_min_max(
                egui::pos2(b.x0 as f32, b.y0 as f32),
                egui::pos2(b.x1 as f32, b.y1 as f32),
            );
            let same = |a: egui::Rect| {
                (a.min - rect.min).length() < 0.5 && (a.max - rect.max).length() < 0.5
            };
            let text = ak.role() == Role::Label;
            let rows = text.then(|| rows_of(rect, &clipped)).flatten();
            let rows = rows.unwrap_or_else(|| {
                let found = clipped.iter().find(|(r, ..)| same(*r)).copied();
                vec![found.unwrap_or((rect, rect, false, false))]
            });
            // A label's text is its accessible value.
            let label = ak.label().or_else(|| ak.value()).unwrap_or_default();
            let role = ak.role();
            Some(
                rows.into_iter()
                    .map(move |(rect, shows, floating, front)| Widget {
                        role,
                        label: label.clone(),
                        rect,
                        visible: rect.intersect(shows),
                        floating,
                        front,
                    }),
            )
        })
        .flatten()
        .filter(|w| {
            let shows = |r: egui::Rect| r.width() > 0.5 && r.height() > 0.5;
            shows(w.rect) && shows(w.visible)
        })
        .collect()
}

/// Problems with `widgets` inside a window of `size` (logical points):
/// widgets past the left/right edge (or the bottom, unless `scrolls`), and
/// pairs overlapping by more than a sliver. Empty = clean.
pub fn problems(widgets: &[Widget], size: egui::Vec2, scrolls: bool) -> Vec<String> {
    const SLACK: f32 = 1.0;
    let mut out = Vec::new();
    for w in widgets {
        let r = w.rect;
        if r.min.x < -SLACK || r.max.x > size.x + SLACK {
            out.push(format!(
                "{:?} `{}` runs off the window sideways: x {:.0}..{:.0} of {:.0} (y {:.0})",
                w.role, w.label, r.min.x, r.max.x, size.x, r.min.y
            ));
        }
        if !scrolls && (r.min.y < -SLACK || r.max.y > size.y + SLACK) {
            out.push(format!(
                "{:?} `{}` runs off the window vertically: y {:.0}..{:.0} of {:.0}",
                w.role, w.label, r.min.y, r.max.y, size.y
            ));
        }
    }
    for (i, a) in widgets.iter().enumerate().filter(|(_, w)| !w.floating) {
        for b in widgets[i + 1..]
            .iter()
            .filter(|w| !w.floating && w.front == a.front)
        {
            let o = a.visible.intersect(b.visible);
            // Touching edges and 1-2 px antialias overlaps are fine.
            if o.width() > 2.0 && o.height() > 2.0 {
                out.push(format!(
                    "{:?} `{}` {:?} overlaps {:?} `{}` {:?}",
                    a.role, a.label, a.visible, b.role, b.label, b.visible
                ));
            }
        }
    }
    out
}

/// Frames [`settle`] runs at most before auditing anyway.
pub const SETTLE_FRAMES: usize = 20;

/// Run frames until two in a row lay the audited widgets out the same
/// (roles and rects; texts may tick), at most [`SETTLE_FRAMES`]; returns
/// the frames run. A background result (a file reload, a worker's
/// measurement, a rebake) can land in any frame, and egui sizes some
/// layouts (grids, right-aligned rows) from the frame before, so the frame
/// it lands in can show one layout over another for a frame (GitHub #72).
/// A user sees the next frame, which egui repaints at once; the audit
/// judges that one. A layout that is wrong for good stays wrong here too.
pub fn settle<S>(h: &mut egui_kittest::Harness<'_, S>) -> usize {
    let shape = |h: &egui_kittest::Harness<'_, S>| -> Vec<(Role, [i32; 4])> {
        widgets(h, Some(&h.ctx))
            .iter()
            .map(|w| {
                let r = w.visible;
                let q = |v: f32| v.round() as i32;
                (w.role, [q(r.min.x), q(r.min.y), q(r.max.x), q(r.max.y)])
            })
            .collect()
    };
    let mut last = shape(h);
    for n in 1..=SETTLE_FRAMES {
        h.step();
        let now = shape(h);
        if now == last {
            return n;
        }
        last = now;
    }
    SETTLE_FRAMES
}

/// Asserts a clean layout of a harness, listing every problem, once its
/// layout has [`settle`]d.
pub fn assert_clean<S>(
    h: &mut egui_kittest::Harness<'_, S>,
    size: egui::Vec2,
    scrolls: bool,
    what: &str,
) {
    settle(h);
    let w = widgets(h, Some(&h.ctx));
    assert!(!w.is_empty(), "{what}: no widgets found");
    let p = problems(&w, size, scrolls);
    if !p.is_empty() && std::env::var("TRINO_LAYOUT_DUMP").is_ok() {
        for x in &w {
            eprintln!("{:?} `{}` {:?}", x.role, x.label, x.rect);
        }
    }
    assert!(p.is_empty(), "{what}: layout problems:\n{}", p.join("\n"));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(label: &str, x0: f32, x1: f32) -> Widget {
        let rect = egui::Rect::from_min_max(egui::pos2(x0, 0.0), egui::pos2(x1, 20.0));
        Widget {
            role: Role::Button,
            label: label.into(),
            rect,
            visible: rect,
            floating: false,
            front: false,
        }
    }

    #[test]
    fn flags_overflow_and_overlap_only() {
        let size = egui::vec2(100.0, 50.0);
        assert!(problems(&[w("a", 0.0, 40.0), w("b", 41.0, 99.0)], size, false).is_empty());
        let p = problems(&[w("a", 0.0, 60.0), w("b", 50.0, 120.0)], size, false);
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(p[0].contains("`b` runs off") && p[1].contains("overlaps"));
    }

    /// A long line of the Console that wraps, scrolled out from under the
    /// tools above it: what the scroll area hides overlaps nothing, and the
    /// rows it shows still count.
    #[test]
    fn a_wrapped_text_is_judged_by_the_rows_that_show() {
        let size = egui::vec2(200.0, 160.0);
        let long = "a line long enough to take three rows of a narrow panel, no fewer";
        let shown = |offset: f32| {
            let mut h = egui_kittest::Harness::builder()
                .with_size(size)
                .build_ui(move |ui| {
                    // As in the editor's theme.
                    ui.style_mut().interaction.selectable_labels = false;
                    let _ = ui.button("tool");
                    ui.add_space(40.0);
                    egui::ScrollArea::vertical()
                        .max_height(60.0)
                        .vertical_scroll_offset(offset)
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label("1");
                                ui.label(long);
                            });
                            ui.add_space(300.0);
                        });
                });
            h.run_steps(2);
            let all = widgets(&h, Some(&h.ctx));
            assert_eq!(problems(&all, size, true), Vec::<String>::new());
            let rows = all.iter().filter(|w| w.label == long);
            rows.map(|w| (w.rect.height(), w.visible.height()))
                .collect::<Vec<_>>()
        };
        let cut = |rows: &[(f32, f32)]| rows.iter().any(|(all, seen)| seen < &(all - 1.0));
        let whole = shown(0.0);
        assert!(whole.len() >= 3 && !cut(&whole), "{whole:?}");
        let part = shown(22.0);
        assert!(part.len() == whole.len() - 1 && cut(&part), "{part:?}");
        assert_eq!(shown(120.0), [], "scrolled away");
    }

    /// A window, a menu or a dialog covers the panels under it by design:
    /// it overlaps only what is on the front layers with it.
    #[test]
    fn front_layers_only_overlap_each_other() {
        let size = egui::vec2(100.0, 50.0);
        let front = |label, x0, x1| Widget {
            front: true,
            ..w(label, x0, x1)
        };
        assert!(
            problems(
                &[w("panel", 0.0, 60.0), front("menu", 20.0, 90.0)],
                size,
                false
            )
            .is_empty()
        );
        let p = problems(
            &[front("a", 0.0, 60.0), front("b", 50.0, 99.0)],
            size,
            false,
        );
        assert_eq!(p.len(), 1, "{p:?}");
        // Off the window is flagged on any layer.
        assert_eq!(
            problems(&[front("wide", 10.0, 130.0)], size, false).len(),
            1
        );
    }

    /// A toast or a tooltip covers the panel under it by design (GitHub
    /// #72: a rebake's error toasts over the Game view's toolbar failed
    /// the audit whenever the background bake finished in time).
    #[test]
    fn floating_layers_never_overlap() {
        let size = egui::vec2(100.0, 50.0);
        let toast = Widget {
            floating: true,
            front: true,
            ..w("toast", 10.0, 90.0)
        };
        assert!(problems(&[w("a", 0.0, 40.0), toast.clone()], size, false).is_empty());
        // Still flagged when it runs off the window.
        let wide = Widget {
            rect: egui::Rect::from_min_max(egui::pos2(10.0, 0.0), egui::pos2(130.0, 20.0)),
            ..toast
        };
        assert_eq!(problems(&[wide], size, false).len(), 1);
    }
}
