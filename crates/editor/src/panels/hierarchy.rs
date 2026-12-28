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
struct RowDrag(Vec<usize>);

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
    /// One of the level's files (issue #337), over its roots: 0 is its own,
    /// `i` its part `i - 1`.
    file: Option<usize>,
}

/// What `App::collapsed` calls the row of one of the level's files. (No
/// entity has such an index.)
pub fn file_row(whose: usize) -> Vec<usize> {
    vec![usize::MAX - whose]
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
    in_sight: std::ops::Range<usize>,
    /// Entities whose row is laid out wherever it is: the one to scroll to,
    /// the one being renamed or dragged.
    always: Vec<Vec<usize>>,
}

impl Rows {
    /// The next row of the list, made if it is one to lay out.
    fn push(&mut self, path: &[usize], ghost: bool, row: impl FnOnce() -> Row) {
        if self.in_sight.contains(&self.all) || !ghost && self.always.iter().any(|p| p == path) {
            self.laid.push((self.all, row()));
        }
        self.all += 1;
    }
}

fn collect(
    app: &App,
    filter: &str,
    in_sight: std::ops::Range<usize>,
    always: Vec<Vec<usize>>,
) -> Rows {
    let mut rows = Rows {
        laid: Vec::new(),
        all: 0,
        in_sight,
        always,
    };
    let needle = filter.to_lowercase();
    fn matches(e: &Entity, needle: &str) -> bool {
        e.name.to_lowercase().contains(needle) || e.children.iter().any(|c| matches(c, needle))
    }
    fn rec<'a>(
        app: &App,
        list: impl Iterator<Item = (usize, &'a Entity)>,
        path: &mut Vec<usize>,
        depth: usize,
        needle: &str,
        rows: &mut Rows,
    ) {
        for (i, e) in list {
            if !needle.is_empty() && !matches(e, needle) {
                continue;
            }
            path.push(i);
            // Prefab instances start collapsed (their parts are read-only).
            let expanded = if e.prefab.is_some() {
                app.expanded.contains(path)
            } else {
                !app.collapsed.contains(path) || !needle.is_empty()
            };
            rows.push(path, false, || {
                let (glyph, color) = entity_glyph(e);
                Row {
                    path: path.clone(),
                    depth,
                    name: e.name.clone(),
                    glyph,
                    color,
                    has_children: !e.children.is_empty() || e.prefab.is_some(),
                    visible: e.visible,
                    prefab: e.prefab.as_ref().map(|p| p.path.clone()),
                    ghost: false,
                    file: None,
                }
            });
            if expanded {
                // Prefab contents (read-only preview).
                if let Some(inst) = &e.prefab
                    && let Ok((root, _)) = app.lib.expand(inst)
                {
                    for part in &root.children {
                        ghost_rows(part, path, depth + 1, rows);
                    }
                }
                // (Boxed: a list in a list has one type.)
                let below: Box<dyn Iterator<Item = _>> = Box::new(e.children.iter().enumerate());
                rec(app, below, path, depth + 1, needle, rows);
            }
            path.pop();
        }
    }
    fn ghost_rows(e: &Entity, owner: &[usize], depth: usize, rows: &mut Rows) {
        rows.push(owner, true, || Row {
            path: owner.to_vec(),
            depth,
            name: e.name.clone(),
            glyph: entity_glyph(e).0,
            color: c::PREFAB.gamma_multiply(0.7),
            has_children: false,
            visible: e.visible,
            prefab: None,
            ghost: true,
            file: None,
        });
        for child in &e.children {
            ghost_rows(child, owner, depth + 1, rows);
        }
    }
    let scene = &app.doc.scene;
    let roots = scene.entities.iter().enumerate();
    if scene.parts.is_empty() {
        rec(app, roots, &mut Vec::new(), 0, &needle, &mut rows);
        return rows;
    }
    // The level's files, each over its roots.
    let mut files: Vec<Vec<(usize, &Entity)>> = vec![Vec::new(); scene.parts.len() + 1];
    for (i, e) in roots {
        files[usize::from(e.part)].push((i, e));
    }
    let put_away = app.doc.away();
    for (whose, roots) in files.into_iter().enumerate() {
        let part = whose.checked_sub(1);
        if !needle.is_empty() && !roots.iter().any(|(_, e)| matches(e, &needle)) {
            continue;
        }
        let away = put_away.contains(&(whose as u16));
        let row = file_row(whose);
        let open = !away && (!app.collapsed.contains(&row) || !needle.is_empty());
        rows.push(&row, true, || Row {
            path: row.clone(),
            depth: 0,
            name: part.map_or(&scene.name, |i| &scene.parts[i]).clone(),
            glyph: icon::FILE,
            color: c::TEXT_WEAK,
            has_children: !roots.is_empty() && !away,
            visible: !away,
            prefab: None,
            ghost: false,
            file: Some(whose),
        });
        if open {
            rec(
                app,
                roots.into_iter(),
                &mut Vec::new(),
                1,
                &needle,
                &mut rows,
            );
        }
    }
    rows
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
        .selected
        .clone()
        .filter(|s| app.hierarchy_revealed.as_ref() != Some(s));
    if let Some(sel) = &reveal {
        app.open_ancestors(sel);
    }
    // One try per selection, whether or not its row is drawn (the search
    // may hide it): a second one would reopen, on every frame, a group the
    // person closes.
    app.hierarchy_revealed = app.doc.selected.clone();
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
    let always = always.into_iter().flatten().collect();
    let rows = collect(app, &filter, in_sight, always);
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
    let selected = app.doc.selected.clone();
    // The rows laid out that are selected. (The selection can be as long as
    // the list.)
    let laid: std::collections::HashSet<&[usize]> =
        rows.laid.iter().map(|(_, r)| r.path.as_slice()).collect();
    let extra: std::collections::HashSet<&[usize]> = app
        .doc
        .extra
        .iter()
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
        if let Some(whose) = row.file {
            file_header(app, ui, row, whose, rect);
            continue;
        }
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
        if let Some(e) = app.doc.scene.get_mut(&p) {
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
        && let Some(e) = app.doc.scene.get_mut(&p)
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
    if !app.doc.scene.parts.is_empty() {
        ui.menu_button(format!("{}  Move to file", icon::FILE), |ui| {
            let here = app.doc.whose(path);
            for whose in 0..=app.doc.scene.parts.len() {
                let name = file_name(app, whose);
                let other = whose != here || path.len() > 1;
                if ui.add_enabled(other, egui::Button::new(name)).clicked() {
                    app.cmds.push(Cmd::MoveToFile(moved_with(app, path), whose));
                }
            }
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

/// What a level's file is called in it.
fn file_name(app: &App, whose: usize) -> String {
    let scene = &app.doc.scene;
    let part = whose.checked_sub(1).and_then(|i| scene.parts.get(i));
    part.unwrap_or(&scene.name).clone()
}

/// What goes along when the row at `path` goes to a file: the selection it is
/// in, or it alone.
fn moved_with(app: &App, path: &[usize]) -> Vec<Vec<usize>> {
    let selected = app.doc.selection();
    match selected.iter().any(|p| p == path) {
        true => selected,
        false => vec![path.to_vec()],
    }
}

/// The row of one of the level's files (issue #337).
fn file_header(app: &mut App, ui: &mut egui::Ui, row: &Row, whose: usize, rect: Rect) {
    let part = whose.checked_sub(1);
    let active = usize::from(app.doc.active_part()) == whose;
    let broken = part.and_then(|i| app.doc.part_out(i));
    // (Beside its eye, which is a button of its own.)
    let eye = part.filter(|_| broken.is_none());
    let mut head = rect;
    head.max.x -= if eye.is_some() { 26.0 } else { 0.0 };
    let id = ui.id().with(("file", whose));
    let resp = ui.interact(head, id, Sense::click_and_drag());
    let label = format!("File {}", row.name);
    resp.widget_info(|| {
        let kind = egui::WidgetType::SelectableLabel;
        egui::WidgetInfo::selected(kind, true, active, &label)
    });
    let painter = ui.painter().clone();
    let bg = if resp.hovered() { c::BG3 } else { c::BG2 };
    painter.rect_filled(rect, CornerRadius::same(5), bg);
    let over = resp.dnd_hover_payload::<RowDrag>().is_some();
    if over {
        painter.rect_stroke(
            rect,
            CornerRadius::same(5),
            Stroke::new(1.5, c::ACCENT),
            egui::StrokeKind::Inside,
        );
    }
    let cy = rect.center().y;
    let text = |x: f32, s: &str, size: f32, color| {
        let font = egui::FontId::proportional(size);
        painter.text(Pos2::new(x, cy), egui::Align2::LEFT_CENTER, s, font, color)
    };
    let x0 = rect.min.x + 6.0;
    if row.has_children {
        let caret = Rect::from_center_size(Pos2::new(x0 + 6.0, cy), Vec2::splat(16.0));
        let r = ui.interact(caret, id.with("caret"), Sense::click());
        let open = !app.collapsed.contains(&row.path) || !app.hierarchy_filter.is_empty();
        let glyph = if open {
            icon::CARET_DOWN
        } else {
            icon::CARET_RIGHT
        };
        text(x0, glyph, 11.0, c::TEXT_FAINT);
        if r.clicked() && !app.collapsed.remove(&row.path) {
            app.collapsed.insert(row.path.clone());
        }
    }
    let (glyph, color) = match (&broken, active) {
        (Some(_), _) => (icon::WARNING, c::ERROR),
        (None, true) => (icon::FILE_PLUS, c::ACCENT),
        (None, false) => (icon::FILE, c::TEXT_WEAK),
    };
    text(x0 + 20.0, glyph, 14.0, color);
    let color = match row.visible {
        true if active => Color32::WHITE,
        true => c::TEXT,
        false => c::TEXT_FAINT,
    };
    let clip = Rect::from_min_max(rect.min, Pos2::new(rect.max.x - 30.0, rect.max.y));
    let font = egui::FontId::new(13.5, theme::bold());
    painter.with_clip_rect(clip).text(
        Pos2::new(x0 + 40.0, cy),
        egui::Align2::LEFT_CENTER,
        &row.name,
        font,
        color,
    );
    if let Some(i) = eye {
        let eye = Rect::from_center_size(Pos2::new(rect.max.x - 14.0, cy), Vec2::splat(18.0));
        let r = ui.interact(eye, id.with("eye"), Sense::click());
        let (glyph, verb) = match row.visible {
            true => (icon::EYE, "Put away"),
            false => (icon::EYE_SLASH, "Bring back"),
        };
        r.widget_info(|| {
            let name = format!("{verb} {}", row.name);
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name)
        });
        let color = if r.hovered() {
            Color32::WHITE
        } else {
            c::TEXT_FAINT
        };
        text(eye.min.x + 2.0, glyph, 13.0, color);
        if r.clicked() {
            app.cmds.push(Cmd::PutAway(i, row.visible));
        }
        r.on_hover_text(
            "Hides it while you work on another part. It stays in memory, and is saved, played \
             and exported with the others",
        );
    }
    if let Some(p) = theme::dropped::<RowDrag>(&resp) {
        app.cmds.push(Cmd::MoveToFile(moved_with(app, &p.0), whose));
    }
    if resp.clicked() && broken.is_none() && row.visible {
        app.cmds.push(Cmd::ActiveFile(whose));
    }
    let file = match part {
        Some(i) => app.doc.part_file(i),
        None => Some(app.doc.path.clone()),
    };
    let file = file.unwrap_or_default();
    resp.context_menu(|ui| {
        ui.set_min_width(220.0);
        let mut item = |on: bool, glyph: &str, text: &str, cmd: Cmd| {
            let button = egui::Button::new(format!("{glyph}  {text}"));
            if ui.add_enabled(on, button).clicked() {
                app.cmds.push(cmd);
            }
        };
        let add = Cmd::Open(Dialog::new_part());
        let here = !active && broken.is_none() && row.visible;
        item(
            here,
            icon::FILE_PLUS,
            "New entities go here",
            Cmd::ActiveFile(whose),
        );
        if let Some(i) = part {
            let (glyph, text) = match row.visible {
                true => (icon::EYE_SLASH, "Put away"),
                false => (icon::EYE, "Bring back"),
            };
            item(broken.is_none(), glyph, text, Cmd::PutAway(i, row.visible));
            // (Once it has been saved.)
            item(
                file.is_file(),
                icon::FOLDER_OPEN,
                "Open by itself",
                Cmd::OpenScene(file.clone()),
            );
        }
        item(true, icon::PLUS, "Add a file to the level…", add);
        if let Some(i) = part {
            let text = "Remove from the level (its file stays)";
            item(true, icon::LINK_BREAK, text, Cmd::RemovePart(i));
        }
    });
    let hover = match &broken {
        Some(why) => why.clone(),
        None if active => format!("{}\nNew entities go in this file", file.display()),
        None => format!("{}\nClick: new entities go in this file", file.display()),
    };
    resp.clone().on_hover_text(hover);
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
    let mut e = Entity::new(name).at(at);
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
    if parent.is_none() && !app.doc.is_prefab() {
        let r = ui.button(format!("{}  Another file of the level…", icon::FILE_PLUS));
        let r = r.on_hover_text("A level can be several scene files, edited together");
        if r.clicked() {
            app.cmds.push(Cmd::Open(Dialog::new_part()));
        }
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
