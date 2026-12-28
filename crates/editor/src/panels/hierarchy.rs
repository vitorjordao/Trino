//! Hierarchy: the scene's entity tree (Blender outliner / Unity hierarchy).
//! Drag rows onto each other to parent, onto the empty area to unparent;
//! double-click or F2 renames; right-click for everything else.

use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use trino_asset_pipeline::{Primitive, Shape};
use trino_scene::{Entity, PrefabInstance};

use crate::app::{App, Cmd};
use crate::dialogs::Dialog;
use crate::theme::{self, c, icon};
use crate::viewport::AssetPayload;

/// Payload for dragging hierarchy rows.
#[derive(Clone, Debug)]
pub struct RowDrag(pub Vec<usize>);

struct Row {
    path: Vec<usize>,
    depth: usize,
    name: String,
    glyph: &'static str,
    color: Color32,
    has_children: bool,
    visible: bool,
    prefab: Option<String>,
    /// Display-only rows: parts inside a prefab instance.
    ghost: bool,
}

pub fn entity_glyph(e: &Entity) -> (&'static str, Color32) {
    if e.prefab.is_some() {
        (icon::PACKAGE, c::PREFAB)
    } else if e.model.is_some() {
        (icon::CUBE, c::MODEL)
    } else if e.sprite.is_some() {
        (icon::IMAGE, c::SPRITE)
    } else if e.camera.is_some() {
        (icon::VIDEO_CAMERA, c::CAMERA)
    } else if e.particles.is_some() {
        (icon::SPARKLE, c::TRIGGER)
    } else if !e.children.is_empty() {
        (icon::FOLDER, c::TEXT_WEAK)
    } else {
        (icon::MAP_PIN, c::TEXT_WEAK)
    }
}

/// A scene with more entities than this has only the rows in sight, and a
/// panel's height around them, laid out: ten thousand cost the panel tens of
/// milliseconds a frame.
const ALL_ROWS: usize = 300;

/// The rows a frame lays out, each with its place in the list.
struct Rows {
    laid: Vec<(usize, Row)>,
    /// How many the list has.
    all: usize,
}

/// The tree as the panel lists it: every row there is, laid out or not. It is
/// made again when the tree, the library, the groups open or the search
/// change, and not on every frame.
#[derive(Default)]
pub struct Outline {
    of: Option<Of>,
    /// In the order of the tree: by path, an instance's parts after it.
    lines: Vec<Line>,
}

/// What an [`Outline`] was made from: the revisions of the tree, the library,
/// the groups closed and the instances opened, and the search.
type Of = ([u64; 4], String);

struct Line {
    /// The entity's, or for a part its instance's.
    path: Vec<usize>,
    depth: usize,
    part: Option<Part>,
}

/// A row that is no entity of the document: a part of a prefab instance, shown
/// and not edited here.
struct Part {
    name: String,
    glyph: &'static str,
    visible: bool,
}

impl Outline {
    /// Bring it up to `app` with the search `filter`.
    fn follow(&mut self, app: &mut App, filter: &str) {
        app.doc.sync();
        let revs = [
            app.doc.tree_rev(),
            app.lib.rev(),
            app.collapsed.rev(),
            app.expanded.rev(),
        ];
        let same = |(r, f): &Of| *r == revs && f == filter;
        if self.of.as_ref().is_some_and(same) {
            return;
        }
        self.of = Some((revs, filter.into()));
        self.lines.clear();
        let needle = filter.to_lowercase();
        self.list(app, &app.doc.scene.entities, &mut Vec::new(), &needle);
    }

    /// Add the rows of `list`, under `path`; whether there are any.
    fn list(&mut self, app: &App, list: &[Entity], path: &mut Vec<usize>, needle: &str) -> bool {
        fn found(e: &Entity, needle: &str) -> bool {
            e.name.to_lowercase().contains(needle) || e.children.iter().any(|c| found(c, needle))
        }
        let from = self.lines.len();
        for (i, e) in list.iter().enumerate() {
            trino_scene::tally::visit();
            path.push(i);
            let at = self.lines.len();
            self.lines.push(Line {
                path: path.clone(),
                depth: path.len() - 1,
                part: None,
            });
            // Prefab instances start collapsed (their parts are read-only).
            let open = if e.prefab.is_some() {
                app.expanded.contains(path)
            } else {
                !app.collapsed.contains(path) || !needle.is_empty()
            };
            let mut below = false;
            if open {
                // Prefab contents (read-only preview).
                if let Some(inst) = &e.prefab
                    && let Ok((root, _)) = app.lib.expand(inst)
                {
                    self.parts(&root.children, path, path.len());
                }
                below = self.list(app, &e.children, path, needle);
            }
            let shown = needle.is_empty() || below || {
                let under = if open { &[] } else { &e.children[..] };
                e.name.to_lowercase().contains(needle) || under.iter().any(|c| found(c, needle))
            };
            if !shown {
                self.lines.truncate(at);
            }
            path.pop();
        }
        self.lines.len() > from
    }

    fn parts(&mut self, list: &[Entity], owner: &[usize], depth: usize) {
        for e in list {
            self.lines.push(Line {
                path: owner.to_vec(),
                depth,
                part: Some(Part {
                    name: e.name.clone(),
                    glyph: entity_glyph(e).0,
                    visible: e.visible,
                }),
            });
            self.parts(&e.children, owner, depth + 1);
        }
    }

    /// Which row is the entity's at `path`.
    fn row_of(&self, path: &[usize]) -> Option<usize> {
        let at = self.lines.partition_point(|l| l.path.as_slice() < path);
        self.lines.get(at).filter(|l| l.path == path).map(|_| at)
    }

    /// The rows `in_sight`, and those of the entities in `always` wherever
    /// they are: the one to scroll to, the one being renamed or dragged.
    fn rows(&self, app: &App, in_sight: std::ops::Range<usize>, always: &[Vec<usize>]) -> Rows {
        let all = self.lines.len();
        let mut lay: Vec<usize> = (in_sight.start.min(all)..in_sight.end.min(all)).collect();
        lay.extend(always.iter().filter_map(|p| self.row_of(p)));
        lay.sort_unstable();
        lay.dedup();
        let row = |at: usize| {
            let line = &self.lines[at];
            let path = line.path.clone();
            if let Some(part) = &line.part {
                return Some(Row {
                    path,
                    depth: line.depth,
                    name: part.name.clone(),
                    glyph: part.glyph,
                    color: c::PREFAB.gamma_multiply(0.7),
                    has_children: false,
                    visible: part.visible,
                    prefab: None,
                    ghost: true,
                });
            }
            let e = app.doc.scene.get(&path)?;
            let (glyph, color) = entity_glyph(e);
            Some(Row {
                path,
                depth: line.depth,
                name: e.name.clone(),
                glyph,
                color,
                has_children: !e.children.is_empty() || e.prefab.is_some(),
                visible: e.visible,
                prefab: e.prefab.as_ref().map(|p| p.path.clone()),
                ghost: false,
            })
        };
        let laid = lay.into_iter().filter_map(|at| Some((at, row(at)?)));
        Rows {
            laid: laid.collect(),
            all,
        }
    }
}

pub fn ui(app: &mut App, ui: &mut egui::Ui) {
    // A search belongs to the document it was typed in. Kept across a
    // prefab's opening, "tree" hid the tree prefab's own parts: its root
    // had an arrow that opened onto nothing.
    if app.hierarchy_filter_doc != app.doc.path {
        app.hierarchy_filter_doc = app.doc.path.clone();
        app.hierarchy_filter.clear();
        app.hierarchy_revealed = None;
    }
    // The selection is shown wherever it was made (a click in a view, the
    // palette, a budget's reason): the groups above it open and its row
    // scrolls into view, as Unity's Hierarchy follows the Scene view. Once
    // per selection: a group closed by hand afterwards stays closed.
    let reveal = app
        .doc
        .sel
        .active()
        .cloned()
        .filter(|s| app.hierarchy_revealed.as_ref() != Some(s));
    if let Some(sel) = &reveal {
        app.open_ancestors(sel);
    }
    // One try per selection, whether or not its row is drawn (the search
    // may hide it): a second one would reopen, on every frame, a group the
    // person closes.
    app.hierarchy_revealed = app.doc.sel.active().cloned();
    ui.horizontal(|ui| {
        let w = ui.available_width() - 34.0;
        ui.allocate_ui(Vec2::new(w, 26.0), |ui| {
            theme::search_box(ui, &mut app.hierarchy_filter, "Search entities…");
        });
        ui.menu_button(RichText::new(icon::PLUS).size(16.0), |ui| {
            create_menu(app, ui, None);
        })
        .response
        .on_hover_text("Create");
    });
    ui.add_space(6.0);

    let filter = app.hierarchy_filter.clone();
    let row_h = 24.0;
    let gap = ui.spacing().item_spacing.y;
    let in_sight = if app.doc.entities() <= ALL_ROWS {
        0..usize::MAX
    } else {
        let (top, clip) = (ui.cursor().min.y, ui.clip_rect());
        let row = |y: f32| ((y - top) / (row_h + gap)).max(0.0) as usize;
        row(clip.min.y - clip.height())..row(clip.max.y + clip.height()) + 1
    };
    let always = [
        reveal.clone(),
        app.renaming.as_ref().map(|(p, _)| p.clone()),
        egui::DragAndDrop::payload::<RowDrag>(ui.ctx()).map(|d| d.0.clone()),
    ];
    let always: Vec<_> = always.into_iter().flatten().collect();
    let mut outline = std::mem::take(&mut app.outline);
    outline.follow(app, &filter);
    let rows = outline.rows(app, in_sight, &always);
    app.outline = outline;
    #[cfg(test)]
    {
        app.tally.rows = rows.laid.len();
    }
    if rows.all == 0 {
        if app.doc.scene.entities.is_empty() {
            theme::empty_state(
                ui,
                icon::TREE_STRUCTURE,
                "Empty scene",
                "Create something with + or Shift+A",
            );
            // A game that builds its world in code opens here with nothing
            // to show: say where the game and the other scenes are.
            if !app.doc.is_prefab() {
                let open = app.doc.path.clone();
                let others = crate::scenes::list_cached(&app.project.root)
                    .into_iter()
                    .filter(|s| *s != open)
                    .count();
                ui.vertical_centered(|ui| {
                    // (Only while it is true: the Play menu can pick the
                    // scene instead.)
                    if app.has_game && !app.play_runs_scene() {
                        ui.add_space(10.0);
                        ui.label(
                            RichText::new(
                                "Play runs this project's game, not this scene: \
                                 a game can build its world in code.",
                            )
                            .size(12.0)
                            .color(c::TEXT_FAINT),
                        );
                    }
                    if others > 0 {
                        ui.add_space(8.0);
                        if ui
                            .button(format!(
                                "{}  Open Scene... ({others} in this project)",
                                icon::FOLDER_OPEN
                            ))
                            .clicked()
                        {
                            app.cmds.push(Cmd::PickScene);
                        }
                    }
                });
            }
        } else {
            theme::empty_state(ui, icon::MAGNIFYING_GLASS, "No matches", "Try another name");
        }
    }

    let mut toggles: Vec<Vec<usize>> = Vec::new();
    let mut expand_toggle: Option<(Vec<usize>, bool)> = None;
    let mut rename_commit: Option<(Vec<usize>, String)> = None;
    let selected = app.doc.sel.active().cloned();
    // The rows laid out that are selected. (The selection can be as long as
    // the list.)
    let laid: std::collections::HashSet<&[usize]> =
        rows.laid.iter().map(|(_, r)| r.path.as_slice()).collect();
    let others = app.doc.sel.others().iter();
    let extra: std::collections::HashSet<&[usize]> = others
        .filter_map(|p| laid.get(p.as_slice()).copied())
        .collect();
    // A rename whose row is not drawn (filtered out by the search) has no
    // field to end it: it is dropped below, or the field would appear and
    // take the keyboard whenever the row came back.
    let was_renaming = app.renaming.is_some();
    let mut rename_shown = false;
    // The room of `n` rows that are not laid out. (Each takes a widget id all
    // the same: a row keeps its own as the list scrolls.)
    let skip = |ui: &mut egui::Ui, n: usize| {
        if n > 0 {
            let h = n as f32 * (row_h + gap) - gap;
            ui.allocate_space(Vec2::new(ui.available_width(), h));
            ui.skip_ahead_auto_ids(n - 1);
        }
    };
    let mut next = 0;
    for (at, row) in &rows.laid {
        skip(ui, at - next);
        next = at + 1;
        let (rect, resp) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), row_h),
            Sense::click_and_drag(),
        );
        let is_sel = !row.ghost
            && (selected.as_ref() == Some(&row.path) || extra.contains(row.path.as_slice()));
        if !row.ghost && reveal.as_ref() == Some(&row.path) {
            ui.scroll_to_rect(rect, None);
        }
        // Painted by hand below: tell accessibility (screen readers, the
        // kittest UI tests) what the row is.
        resp.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, is_sel, &row.name)
        });
        let id = ui.id().with(("row", &row.path, row.ghost, &row.name));
        let t_sel = ui
            .ctx()
            .animate_bool_with_time(id.with("sel"), is_sel, 0.15);
        let t_hov = ui
            .ctx()
            .animate_bool_with_time(id.with("hov"), resp.hovered(), 0.1);
        let painter = ui.painter().clone();
        if t_sel > 0.0 || t_hov > 0.0 {
            let bg = theme::mix(c::BG3.gamma_multiply(t_hov), c::ACCENT_SOFT, t_sel);
            painter.rect_filled(rect, CornerRadius::same(5), bg);
        }
        if t_sel > 0.0 {
            painter.rect_filled(
                Rect::from_min_size(
                    rect.min + Vec2::new(0.0, 4.0),
                    Vec2::new(3.0, rect.height() - 8.0),
                ),
                CornerRadius::same(2),
                c::ACCENT.gamma_multiply(t_sel),
            );
        }
        // Drop target highlight: a material goes on a model, the others on
        // any row.
        let over = resp.dnd_hover_payload::<RowDrag>().is_some()
            || (resp.dnd_hover_payload::<AssetPayload>()).is_some_and(|p| match *p {
                AssetPayload::Material(_) => {
                    let platform = app.scene_view.target();
                    let on = crate::dress::Target::row(&app.doc.scene, &row.path, platform);
                    crate::dress::check(&app.doc.scene, &app.lib, &on).is_ok()
                }
                _ => true,
            });
        if !row.ghost && over {
            painter.rect_stroke(
                rect,
                CornerRadius::same(5),
                Stroke::new(1.5, c::ACCENT),
                egui::StrokeKind::Inside,
            );
        }

        let x0 = rect.min.x + 6.0 + row.depth as f32 * 14.0;
        let cy = rect.center().y;
        // Expander caret.
        if row.has_children && !row.ghost {
            let open = if row.prefab.is_some() {
                app.expanded.contains(&row.path)
            } else {
                !app.collapsed.contains(&row.path) || !filter.is_empty()
            };
            let caret = Rect::from_center_size(Pos2::new(x0 + 6.0, cy), Vec2::splat(16.0));
            let cresp = ui.interact(caret, id.with("caret"), Sense::click());
            painter.text(
                caret.center(),
                egui::Align2::CENTER_CENTER,
                if open {
                    icon::CARET_DOWN
                } else {
                    icon::CARET_RIGHT
                },
                egui::FontId::proportional(11.0),
                if cresp.hovered() {
                    Color32::WHITE
                } else {
                    c::TEXT_FAINT
                },
            );
            if cresp.clicked() {
                expand_toggle = Some((row.path.clone(), row.prefab.is_some()));
            }
        }
        let alpha = if row.visible { 1.0 } else { 0.4 };
        painter.text(
            Pos2::new(x0 + 20.0, cy),
            egui::Align2::LEFT_CENTER,
            row.glyph,
            egui::FontId::proportional(14.0),
            row.color.gamma_multiply(alpha),
        );

        let renaming = app
            .renaming
            .as_ref()
            .filter(|(p, _)| *p == row.path && !row.ghost)
            .is_some();
        let text_x = x0 + 40.0;
        if renaming {
            rename_shown = true;
            let edit_rect = Rect::from_min_max(
                Pos2::new(text_x - 4.0, rect.min.y + 2.0),
                Pos2::new(rect.max.x - 30.0, rect.max.y - 2.0),
            );
            let (_, buf) = app.renaming.as_mut().unwrap();
            let r = ui.put(
                edit_rect,
                egui::TextEdit::singleline(buf).margin(Vec2::new(4.0, 1.0)),
            );
            // Enter, Esc and a click elsewhere end the rename by dropping
            // the field's focus. (Asked for on every frame, the focus came
            // back before `lost_focus` read it: the rename never ended.)
            if r.lost_focus() {
                // The key that ended it is the field's: Esc must not go on
                // to deselect the entity being renamed.
                let cancel = ui.input_mut(|i| {
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                });
                if !cancel {
                    rename_commit = Some((row.path.clone(), buf.clone()));
                }
                app.renaming = None;
            } else if !r.has_focus() {
                // The field's first frame: the keyboard is its own, with
                // the whole name selected, as Unity's rename starts.
                r.request_focus();
                if let Some(mut state) = egui::text_edit::TextEditState::load(ui.ctx(), r.id) {
                    use egui::text::{CCursor, CCursorRange};
                    let all = CCursorRange::two(CCursor::new(0), CCursor::new(buf.chars().count()));
                    state.cursor.set_char_range(Some(all));
                    state.store(ui.ctx(), r.id);
                }
            }
        } else {
            let color = if row.ghost {
                c::PREFAB.gamma_multiply(0.75)
            } else if is_sel {
                Color32::WHITE
            } else {
                c::TEXT.gamma_multiply(alpha)
            };
            let clip = Rect::from_min_max(
                Pos2::new(text_x, rect.min.y),
                Pos2::new(rect.max.x - 46.0, rect.max.y),
            );
            let font = if row.ghost {
                egui::FontId::proportional(12.5)
            } else {
                egui::FontId::proportional(13.5)
            };
            painter.with_clip_rect(clip).text(
                Pos2::new(text_x, cy),
                egui::Align2::LEFT_CENTER,
                &row.name,
                font,
                color,
            );
        }

        // Right side: prefab badge + visibility eye.
        if !row.ghost {
            let eye = Rect::from_center_size(Pos2::new(rect.max.x - 14.0, cy), Vec2::splat(18.0));
            let show_eye = resp.hovered() || !row.visible || ui.rect_contains_pointer(eye);
            if show_eye {
                let er = ui.interact(eye, id.with("eye"), Sense::click());
                painter.text(
                    eye.center(),
                    egui::Align2::CENTER_CENTER,
                    if row.visible {
                        icon::EYE
                    } else {
                        icon::EYE_SLASH
                    },
                    egui::FontId::proportional(13.0),
                    if er.hovered() {
                        Color32::WHITE
                    } else {
                        c::TEXT_FAINT
                    },
                );
                if er.clicked() {
                    toggles.push(row.path.clone());
                }
            }
            if row.prefab.is_some() {
                painter.text(
                    Pos2::new(rect.max.x - 34.0, cy),
                    egui::Align2::CENTER_CENTER,
                    icon::LINK,
                    egui::FontId::proportional(12.0),
                    c::PREFAB.gamma_multiply(0.8),
                );
            }
        }

        if row.ghost {
            if resp.clicked() {
                app.cmds.push(Cmd::Select(Some(row.path.clone())));
            }
            continue;
        }
        if resp.clicked() {
            let additive = ui.input(|i| i.modifiers.shift || i.modifiers.command);
            app.cmds.push(if additive {
                Cmd::ToggleSelect(row.path.clone())
            } else {
                Cmd::Select(Some(row.path.clone()))
            });
        }
        if resp.double_clicked() {
            app.renaming = Some((row.path.clone(), row.name.clone()));
        }
        if resp.drag_started() {
            resp.dnd_set_drag_payload(RowDrag(row.path.clone()));
        }
        if let Some(p) = crate::theme::dropped::<RowDrag>(&resp)
            && p.0 != row.path
        {
            app.cmds.push(Cmd::Reparent {
                from: p.0.clone(),
                to: Some(row.path.clone()),
            });
        }
        if let Some(p) = crate::theme::dropped::<AssetPayload>(&resp) {
            // Asset dropped on a row: create it as a child.
            app.cmds
                .push(Cmd::AddAssetUnder((*p).clone(), row.path.clone()));
        }
        let path = row.path.clone();
        let prefab = row.prefab.clone();
        resp.context_menu(|ui| {
            context_menu(app, ui, &path, prefab.as_deref());
        });
    }

    skip(ui, rows.all - next);

    // Empty area: drop to unparent, click to deselect.
    let rest = ui.available_rect_before_wrap();
    let rest = Rect::from_min_size(rest.min, Vec2::new(rest.width(), rest.height().max(40.0)));
    let resp = ui.interact(rest, ui.id().with("hier-empty"), Sense::click());
    if resp.dnd_hover_payload::<RowDrag>().is_some() {
        ui.painter().rect_stroke(
            rest.shrink(2.0),
            CornerRadius::same(6),
            Stroke::new(1.0, c::ACCENT.gamma_multiply(0.6)),
            egui::StrokeKind::Inside,
        );
        ui.painter().text(
            rest.center_top() + Vec2::new(0.0, 14.0),
            egui::Align2::CENTER_CENTER,
            "Drop here to move to the root",
            egui::FontId::proportional(12.0),
            c::TEXT_WEAK,
        );
    }
    if let Some(p) = crate::theme::dropped::<RowDrag>(&resp) {
        app.cmds.push(Cmd::Reparent {
            from: p.0.clone(),
            to: None,
        });
    }
    if resp.clicked() {
        app.cmds.push(Cmd::Select(None));
    }
    resp.context_menu(|ui| create_menu(app, ui, None));

    for p in toggles {
        if let Some(mut e) = app.doc.scene.own(&p) {
            e.visible = !e.visible;
        }
    }
    match expand_toggle {
        Some((p, true)) if !app.expanded.remove(&p) => {
            app.expanded.insert(p);
        }
        Some((p, false)) if !app.collapsed.remove(&p) => {
            app.collapsed.insert(p);
        }
        _ => {}
    }
    if was_renaming && !rename_shown {
        app.renaming = None;
    }
    if let Some((p, name)) = rename_commit
        && let Some(mut e) = app.doc.scene.own(&p)
        && !name.trim().is_empty()
    {
        e.name = name.trim().to_string();
    }
}

fn context_menu(app: &mut App, ui: &mut egui::Ui, path: &[usize], prefab: Option<&str>) {
    ui.set_min_width(200.0);
    if ui
        .button(format!("{}  Rename", icon::PENCIL_SIMPLE))
        .clicked()
    {
        let name = app
            .doc
            .scene
            .get(path)
            .map(|e| e.name.clone())
            .unwrap_or_default();
        app.renaming = Some((path.to_vec(), name));
    }
    if ui.button(format!("{}  Duplicate", icon::COPY)).clicked() {
        app.cmds.push(Cmd::Duplicate(path.to_vec()));
    }
    if ui
        .button(format!("{}  Frame in view", icon::CROSSHAIR))
        .clicked()
    {
        app.cmds.push(Cmd::Focus(path.to_vec()));
    }
    if ui.button(format!("{}  Copy as RON", icon::CODE)).clicked() {
        app.cmds.push(Cmd::Copy(path.to_vec()));
    }
    ui.menu_button(format!("{}  Create child", icon::PLUS), |ui| {
        create_menu(app, ui, Some(path.to_vec()));
    });
    ui.separator();
    match prefab {
        Some(p) => {
            if ui
                .button(format!("{}  Edit prefab", icon::PENCIL_SIMPLE))
                .clicked()
            {
                app.cmds.push(Cmd::EditPrefab(p.to_string()));
            }
            if ui
                .button(format!("{}  Unpack (make real)", icon::LINK_BREAK))
                .clicked()
            {
                app.cmds.push(Cmd::Unpack(path.to_vec()));
            }
        }
        None => {
            if ui
                .button(format!("{}  Create prefab from this…", icon::PACKAGE))
                .clicked()
            {
                let name = app
                    .doc
                    .scene
                    .get(path)
                    .map(|e| e.name.clone())
                    .unwrap_or_default();
                app.cmds
                    .push(Cmd::Open(Dialog::make_prefab(path.to_vec(), &name)));
            }
        }
    }
    if path.len() > 1
        && ui
            .button(format!("{}  Move to root", icon::ARROW_U_UP_LEFT))
            .clicked()
    {
        app.cmds.push(Cmd::Reparent {
            from: path.to_vec(),
            to: None,
        });
    }
    ui.separator();
    if ui
        .button(RichText::new(format!("{}  Delete", icon::TRASH)).color(c::ERROR))
        .clicked()
    {
        app.cmds.push(Cmd::Delete(path.to_vec()));
    }
}

/// Palette of pleasant placeholder colors, cycled per new fake object.
pub const PROXY_COLORS: [[u8; 4]; 6] = [
    [228, 120, 92, 255],
    [96, 176, 236, 255],
    [130, 210, 120, 255],
    [240, 196, 90, 255],
    [180, 136, 236, 255],
    [220, 222, 228, 255],
];

/// A new light 2.5 m above `floor`; a spot looks down.
pub fn new_light(spot: bool, floor: [f32; 3]) -> Entity {
    let up = [floor[0], floor[1] + 2.5, floor[2]];
    let mut e = Entity::new(if spot { "spot light" } else { "point light" }).at(up);
    e.light = Some(if spot {
        e.transform.rot = [90.0, 0.0, 0.0];
        trino_scene::LightComponent::spot()
    } else {
        trino_scene::LightComponent::default()
    });
    e
}

/// An entity that plays the effect `particles/<name>` (issue #339).
pub fn new_effect(name: &str, at: [f32; 3]) -> Entity {
    // (Its folder is the effect's: a `/` in a name is a level of the tree.)
    let mut e = Entity::new(name.rsplit('/').next().unwrap_or(name)).at(at);
    e.particles = Some(trino_scene::ParticlesComponent::new(format!(
        "particles/{name}"
    )));
    e
}

/// A camera at a person's eye height over `floor` (issue #339).
pub fn new_camera(floor: [f32; 3]) -> Entity {
    let mut e = Entity::new("camera").at([floor[0], floor[1] + 1.6, floor[2]]);
    e.camera = Some(trino_scene::CameraComponent::default());
    e
}

/// The Create menu (main menu, hierarchy "+", context menus).
pub fn create_menu(app: &mut App, ui: &mut egui::Ui, parent: Option<Vec<usize>>) {
    ui.set_min_width(210.0);
    if ui.button(format!("{}  Empty", icon::MAP_PIN)).clicked() {
        app.cmds.push(Cmd::Create {
            parent: parent.clone(),
            entity: Box::new(Entity::new("empty").at(at(app))),
        });
    }
    if ui
        .button(format!("{}  Spawn point", icon::PERSON))
        .clicked()
    {
        let mut e = Entity::new("spawn").at(at(app));
        e.tags.push("spawn".into());
        app.cmds.push(Cmd::Create {
            parent: parent.clone(),
            entity: Box::new(e),
        });
    }
    ui.menu_button(format!("{}  Light", icon::LIGHTBULB), |ui| {
        for (name, spot) in [("Point light", false), ("Spot light", true)] {
            if ui.button(name).clicked() {
                app.cmds.push(Cmd::Create {
                    parent: parent.clone(),
                    entity: Box::new(new_light(spot, at(app))),
                });
            }
        }
    });
    if ui
        .button(format!("{}  Camera", icon::VIDEO_CAMERA))
        .on_hover_text("Another view of the scene, for the game to look through")
        .clicked()
    {
        app.cmds.push(Cmd::Create {
            parent: parent.clone(),
            entity: Box::new(new_camera(at(app))),
        });
    }
    ui.menu_button(format!("{}  Particle effect", icon::SPARKLE), |ui| {
        if app.particles.is_empty() {
            ui.label(
                RichText::new("None yet: Assets › Particles › +")
                    .size(11.5)
                    .color(c::TEXT_FAINT),
            );
        }
        egui::ScrollArea::vertical()
            .max_height(320.0)
            .show(ui, |ui| {
                for name in app.particles.keys() {
                    if ui.button(name).clicked() {
                        app.cmds.push(Cmd::Create {
                            parent: parent.clone(),
                            entity: Box::new(new_effect(name, at(app))),
                        });
                    }
                }
            });
    });
    ui.separator();
    ui.menu_button(format!("{}  Fake object", icon::GHOST), |ui| {
        ui.label(
            RichText::new("Placeholder meshes — swap for real art later")
                .size(11.5)
                .color(c::TEXT_FAINT),
        );
        for (i, shape) in Shape::all_defaults().into_iter().enumerate() {
            let glyph = shape_glyph(&shape);
            if ui
                .button(format!("{glyph}  {}", capitalize(shape.kind())))
                .clicked()
            {
                let name = app.project.unique_model_name(shape.kind());
                let prim = Primitive {
                    color: PROXY_COLORS[(app.project.models.len() + i) % PROXY_COLORS.len()],
                    shape,
                    ..Primitive::default()
                };
                app.cmds.push(Cmd::CreateProxy(name, prim, true));
            }
        }
        ui.separator();
        if ui
            .button(format!("{}  Custom…  (Shift+A)", icon::SLIDERS_HORIZONTAL))
            .clicked()
        {
            app.cmds.push(Cmd::Open(Dialog::fake_object(&app.project)));
        }
    });
    ui.menu_button(format!("{}  Model", icon::CUBE), |ui| {
        egui::ScrollArea::vertical()
            .max_height(320.0)
            .show(ui, |ui| {
                for m in app.project.models.values() {
                    let glyph = if m.is_proxy() {
                        icon::GHOST
                    } else {
                        icon::CUBE
                    };
                    if ui.button(format!("{glyph}  {}", m.name)).clicked() {
                        let mut e = Entity::new(m.name.clone())
                            .with_model(trino_scene::ModelComponent::new(m.logical.clone()));
                        e.transform.pos = at(app);
                        app.cmds.push(Cmd::Create {
                            parent: parent.clone(),
                            entity: Box::new(e),
                        });
                    }
                }
            });
    });
    ui.menu_button(format!("{}  Prefab", icon::PACKAGE), |ui| {
        if app.lib.prefabs.is_empty() {
            ui.label(
                RichText::new("No prefabs yet — right-click an entity › Create prefab")
                    .color(c::TEXT_FAINT),
            );
        }
        for l in app.lib.prefabs.keys() {
            if ui.button(format!("{}  {l}", icon::PACKAGE)).clicked() {
                let mut e = Entity::new(l.rsplit('/').next().unwrap_or("prefab")).at(at(app));
                e.prefab = Some(PrefabInstance::new(l.clone()));
                app.cmds.push(Cmd::Create {
                    parent: parent.clone(),
                    entity: Box::new(e),
                });
            }
        }
    });
    ui.menu_button(format!("{}  Sprite (2D)", icon::IMAGE), |ui| {
        for s in app.project.sprites.values() {
            if ui
                .button(format!("{}  {}", icon::IMAGE, s.logical))
                .clicked()
            {
                let mut e = Entity::new(s.logical.rsplit('/').next().unwrap_or("sprite"));
                e.sprite = Some(trino_scene::SpriteComponent::new(s.logical.clone()));
                e.transform.pos = [144.0, 104.0, 0.0];
                app.cmds.push(Cmd::Create {
                    parent: parent.clone(),
                    entity: Box::new(e),
                });
            }
        }
    });
    ui.separator();
    if ui.button(format!("{}  Material…", icon::PALETTE)).clicked() {
        app.cmds.push(Cmd::Open(Dialog::new_material("")));
    }
}

fn at(app: &App) -> [f32; 3] {
    let t = app.scene_view.cam.target;
    [(t.x * 2.0).round() / 2.0, 0.0, (t.z * 2.0).round() / 2.0]
}

pub fn shape_glyph(shape: &Shape) -> &'static str {
    match shape {
        Shape::Box { .. } => icon::CUBE,
        Shape::Sphere { .. } => icon::SPHERE,
        Shape::Cylinder { .. } => icon::CYLINDER,
        Shape::Cone { .. } => icon::TRIANGLE,
        Shape::Capsule { .. } => icon::PILL,
        Shape::Plane { .. } => icon::SQUARE,
        Shape::Ramp { .. } => icon::STAIRS,
        Shape::Torus { .. } => icon::CIRCLE,
    }
}

pub fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}
