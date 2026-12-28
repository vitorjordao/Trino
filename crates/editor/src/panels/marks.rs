//! What a row of the Inspector says beside its value (issue #330): that the
//! entities selected have more than one, that it is not the default. The
//! label carries it, so no row grows, and clicking a marked label opens what
//! can be done about it.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use eframe::egui::{self, RichText};
use trino_scene::Entity;
use trino_scene::schema::PropsSchema;

use crate::app::Cmd;
use crate::multi::clip::Part;
use crate::multi::{self, At, Each, Mixed};
use crate::theme::{self, c, icon, several};

/// The marks of the entity shown, and what the person asked of them.
#[derive(Default)]
pub struct Marks {
    mixed: Rc<Mixed>,
    changed: HashSet<At>,
    /// The fields of the blocks that have a default (with others selected:
    /// theirs may be another value where this one's is that).
    defaults: HashSet<At>,
    /// Fields somebody chose a value for, whatever they had before.
    said: RefCell<Vec<At>>,
    reset: RefCell<Vec<At>>,
    each: RefCell<Vec<Each>>,
    cmds: RefCell<Vec<Cmd>>,
}

/// What was asked in the rows, for after they are drawn.
pub struct Asked {
    pub said: Vec<At>,
    pub reset: Vec<At>,
    /// Done to every entity selected, with its own values.
    pub each: Vec<Each>,
    pub cmds: Vec<Cmd>,
}

impl Marks {
    /// No marks: what is shown is not of the entities selected (a part of a
    /// prefab, an override).
    pub fn none() -> Marks {
        Marks::default()
    }

    pub fn new(e: &Entity, schema: Option<&PropsSchema>, mixed: Rc<Mixed>) -> Marks {
        let mut defaults = HashSet::new();
        if let (Some(schema), true) = (schema, mixed.others > 0) {
            multi::blocks::resets(e, schema, &mut |at| _ = defaults.insert(at));
        }
        Marks {
            mixed,
            changed: multi::changed(e, schema),
            defaults,
            ..Marks::default()
        }
    }

    /// How many entities are selected beside the one shown.
    pub fn others(&self) -> usize {
        self.mixed.others
    }

    /// The row of the field at `path` (`light.radius`).
    pub fn row<'a>(&'a self, path: &'a str) -> Row<'a> {
        Row {
            marks: self,
            at: At::of(path),
            path,
            of_block: false,
        }
    }

    /// The row of the block of props at `at`, called `path`.
    pub fn block<'a>(&'a self, at: At, path: &'a str) -> Row<'a> {
        Row {
            marks: self,
            at,
            path,
            of_block: true,
        }
    }

    /// Do `what` to every entity selected, whatever each has.
    pub fn each(&self, what: impl Fn(&mut Entity) + 'static) {
        self.each.borrow_mut().push(Box::new(what));
    }

    pub fn ask(&self, cmd: Cmd) {
        self.cmds.borrow_mut().push(cmd);
    }

    pub fn asked(self) -> Asked {
        Asked {
            said: self.said.into_inner(),
            reset: self.reset.into_inner(),
            each: self.each.into_inner(),
            cmds: self.cmds.into_inner(),
        }
    }

    fn state(&self, at: At) -> (usize, bool) {
        (self.mixed.count(at), self.changed.contains(&at))
    }
}

/// One field: where it is, and its marks.
#[derive(Clone, Copy)]
pub struct Row<'a> {
    marks: &'a Marks,
    at: At,
    /// Its name, for who does not see the marks.
    path: &'a str,
    /// It is of a block of props: its default is the schema's.
    of_block: bool,
}

impl<'a> Row<'a> {
    /// The field `key` of what this row is of, called `path`.
    pub fn field<'b>(&self, key: &str, path: &'b str) -> Row<'b>
    where
        'a: 'b,
    {
        Row {
            at: self.at.field(key),
            path,
            ..*self
        }
    }

    /// The `i`th of the list this row is of.
    pub fn index<'b>(&self, i: usize, path: &'b str) -> Row<'b>
    where
        'a: 'b,
    {
        Row {
            at: self.at.index(i),
            path,
            ..*self
        }
    }

    /// The same field, called `path`.
    pub fn named<'b>(&self, path: &'b str) -> Row<'b>
    where
        'a: 'b,
    {
        Row { path, ..*self }
    }

    /// How many of the others selected have not what the one shown has here,
    /// or have what it has not.
    pub fn without(&self) -> usize {
        self.marks.mixed.count(self.at.has())
    }

    /// How many of the others have fewer elements in the list this row is of:
    /// an edit of one they lack is not theirs.
    pub fn shorter(&self) -> usize {
        self.marks.mixed.count(self.at.longer())
    }

    /// How many entities are selected beside the one shown.
    pub fn others(&self) -> usize {
        self.marks.others()
    }

    /// How many of the others have not this field of a block.
    fn lack(&self) -> usize {
        if self.of_block { self.without() } else { 0 }
    }

    /// Whether the entities selected have several values here.
    pub fn is_mixed(&self) -> bool {
        self.marks.mixed.count(self.at) > 0
    }

    /// Draw what edits the field: its widgets show several values as such,
    /// and one chosen in them is everybody's.
    pub fn edit<R>(&self, ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
        let (r, wrote) = several::row(self.is_mixed(), || add(ui));
        if wrote {
            self.say();
        }
        r
    }

    /// Everybody selected gets the value shown.
    pub fn say(&self) {
        self.marks.said.borrow_mut().push(self.at);
    }

    /// The row: the label with the marks, and what `add` draws.
    pub fn prop<R>(
        &self,
        ui: &mut egui::Ui,
        label: &str,
        add: impl FnOnce(&mut egui::Ui) -> R,
    ) -> R {
        let head = |ui: &mut egui::Ui| self.label(ui, label);
        theme::prop_with(ui, head, |ui| self.edit(ui, add))
    }

    /// Three numbers, each a field of its own.
    pub fn vec3(
        &self,
        ui: &mut egui::Ui,
        label: &str,
        v: &mut [f32; 3],
        speed: f64,
        suffix: &str,
    ) -> bool {
        let head = |ui: &mut egui::Ui| self.label(ui, label);
        theme::vec3_row_with(ui, label, head, v, (speed, suffix), &|i, add| {
            let axis = self.index(i, self.path);
            let ((), wrote) = several::row(axis.is_mixed(), add);
            if wrote {
                axis.say();
            }
        })
    }

    /// The label, with its marks and what can be done about them.
    pub fn label(&self, ui: &mut egui::Ui, label: &str) {
        let (differ, changed) = self.marks.state(self.at);
        let lack = self.lack();
        // (One that lacks it has no other value, and an edit is not for it.)
        let mixed = differ.max(lack);
        if mixed == 0 && !changed {
            return theme::row_label(ui, label);
        }
        let color = if changed { c::TEXT } else { c::TEXT_WEAK };
        let mut text = egui::text::LayoutJob::default();
        let font = egui::TextStyle::Body.resolve(ui.style());
        // (The sign takes the place of the bar and of the margins: the longest
        // label of the narrowest column still fits beside it.)
        let (gap, margin) = if mixed > 0 { (2.0, 1.0) } else { (0.0, 4.0) };
        if mixed > 0 {
            let small = egui::FontId::new(10.0, font.family.clone());
            let mut format = egui::TextFormat::simple(small, c::ACCENT_TEXT);
            format.valign = egui::Align::Center;
            text.append(icon::NOT_EQUALS, 0.0, format);
        }
        text.append(
            label.trim_start(),
            gap,
            egui::TextFormat::simple(font, color),
        );
        let button = egui::Button::new(text)
            .frame_when_inactive(false)
            .truncate();
        // (A label is where it always is: the button's own margin is out of
        // its column, to the left.)
        let r = ui
            .scope(|ui| {
                ui.spacing_mut().button_padding = egui::vec2(margin, 0.0);
                ui.add_sized([theme::label_width(ui), 22.0], button)
            })
            .inner;
        if changed && mixed == 0 {
            let bar =
                egui::Rect::from_min_size(r.rect.left_top(), egui::vec2(2.0, r.rect.height()));
            ui.painter()
                .rect_filled(bar.shrink2(egui::vec2(0.0, 4.0)), 1.0, c::ACCENT);
        }
        let what = if mixed > 0 { "Mixed" } else { "Changed" };
        // (What it says to who sees it comes first: see WCAG's "label in name".)
        let name = format!("{}: {what} {}", label.trim(), self.path);
        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
        let mut says = Vec::new();
        if differ > 0 {
            says.push(self.marks.others_say(differ));
        }
        if lack > 0 {
            let of = self.others();
            says.push(format!(
                "{lack} of the {of} others have no such field: an edit is not theirs"
            ));
        }
        if changed {
            says.push("Not its default".to_string());
        }
        let r = r.on_hover_text(says.join("\n"));
        egui::Popup::menu(&r).show(|ui| {
            for s in &says {
                ui.label(RichText::new(s).size(11.5).color(c::TEXT_FAINT));
            }
            if self.resets() && ui.button("Reset to default").clicked() {
                self.ask_reset();
                ui.close();
            }
            if mixed > 0 && ui.button("Give all the value shown").clicked() {
                self.say();
                // (A menu closes by itself for the mouse only.)
                ui.close();
            }
        });
    }

    /// A row with only the marks, for what is edited by a panel of its own:
    /// none without them.
    pub fn note(&self, ui: &mut egui::Ui, label: &str) {
        if self.is_mixed() || self.is_changed() {
            self.prop(ui, label, |_| {});
        }
    }

    /// The end of a component: its values, to take elsewhere or put back to
    /// their defaults, and the button that takes it off. True for that one.
    pub fn foot(&self, ui: &mut egui::Ui, remove: &str) -> bool {
        ui.horizontal_wrapped(|ui| {
            self.values(ui);
            let name = format!("Reset {} to its defaults", self.path);
            if self.resets()
                && theme::named_icon_button(ui, icon::ARROW_COUNTER_CLOCKWISE, &name).clicked()
            {
                self.ask_reset();
            }
            let text = RichText::new(format!("{} {remove}", icon::TRASH)).color(c::ERROR);
            let name = match remove {
                "Remove" => format!("Remove {}", self.path),
                other => other.to_string(),
            };
            let r = ui.small_button(text);
            r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
            r.clicked()
        })
        .inner
    }

    /// The buttons that copy the values of a component and paste others.
    pub fn values(&self, ui: &mut egui::Ui) {
        let part = || Part::Component(self.path.to_string());
        let name = format!("Copy the values of {}", self.path);
        if theme::named_icon_button(ui, icon::COPY, &name).clicked() {
            self.marks.ask(Cmd::CopyValues(part()));
        }
        let name = format!("Paste values on {}", self.path);
        if theme::named_icon_button(ui, icon::CLIPBOARD_TEXT, &name).clicked() {
            self.marks.ask(Cmd::PasteValues(part()));
        }
    }

    /// Above the fields of a component or of a block: who has it.
    pub fn who_has(&self, ui: &mut egui::Ui) {
        let others = self.others();
        let without = self.without();
        if without == 0 {
            return;
        }
        let (have, all) = (others + 1 - without, others + 1);
        let text = match have {
            1 => format!("Of the {all} selected only this one has it."),
            _ => format!("{have} of the {all} selected have it: an edit changes those."),
        };
        let text = RichText::new(text).size(11.5).color(c::ACCENT_TEXT);
        ui.add(egui::Label::new(text).wrap());
        let name = format!("Give {} to all", self.path);
        let r = ui
            .small_button(format!("{} Give it to all", icon::PLUS))
            .on_hover_text("The others get it as it is here");
        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
        if r.clicked() {
            self.marks.said.borrow_mut().push(self.at.has());
        }
    }

    pub fn ask(&self, cmd: Cmd) {
        self.marks.ask(cmd);
    }

    /// Whether anything in it is not the default.
    pub fn is_changed(&self) -> bool {
        self.marks.changed.contains(&self.at)
    }

    /// Whether there is anything to put back to a default: here, or in one of
    /// the others, which have another value.
    pub fn resets(&self) -> bool {
        self.is_changed()
            || self.is_mixed()
                && match self.of_block {
                    true => self.marks.defaults.contains(&self.at),
                    false => multi::has_default(self.at),
                }
    }

    /// Put all of it back to its default, each entity to its own.
    pub fn ask_reset(&self) {
        self.marks.reset.borrow_mut().push(self.at);
    }
}

impl Marks {
    fn others_say(&self, mixed: usize) -> String {
        match (mixed, self.others()) {
            (1, 1) => "The other one selected has another value".to_string(),
            (n, all) if n == all => format!("The {all} others have other values"),
            (n, all) => format!("{n} of the {all} others have another value"),
        }
    }
}
