//! Assets › Surface palette edited in the Inspector (issue #367): every edit
//! ends in `assets/surfaces/<name>.palette.ron`, over the file's own text,
//! after the file's own validation; the bake and the views follow it.

use eframe::egui::{self, Key, Modifiers, accesskit::Role};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use trino_scene::PaletteDef;

use crate::app::{App, AssetSel, Cmd, Tab};
use crate::panels::assets::AssetTab;
use crate::ui_tests::{
    evidence, leave_temp_project, pick, press, set_value, temp_project_app_with, wait_for,
};
use crate::ui_tests_materials::drag_tile;

const FILE: &str = "assets/surfaces/town.palette.ron";

const TEXT: &str = r##"// The town: plaster over brick.
(
    version: 1,
    entries: [
        // Lime, old.
        (index: 0, name: "plaster", color: "sprites/test_plaster", tint: "walls"), // front
        (index: 3, name: "brick", color: "sprites/test_brick", untile: true),
    ],
    tints: [(name: "walls", color: "#e8d9b0")],
)
"##;

/// A project with that palette: two textures only it reads, a third the
/// Assets panel also shows, and one of another size.
fn setup(_: &std::path::Path, project: &std::path::Path) {
    let assets = project.join("assets");
    let mut manifest = std::fs::read_to_string(assets.join("manifest.toml")).unwrap();
    for (name, side, color, only) in [
        ("test_plaster", 16, [200u8, 180, 160], true),
        ("test_brick", 16, [160, 60, 40], true),
        ("test_stone", 16, [90, 100, 110], false),
        ("test_small", 8, [90, 100, 110], true),
    ] {
        let file = std::fs::File::create(assets.join(format!("shared/sprites/{name}.png")));
        let mut png = png::Encoder::new(file.unwrap(), side, side);
        png.set_color(png::ColorType::Rgb);
        let rgb = color.repeat((side * side) as usize);
        png.write_header().unwrap().write_image_data(&rgb).unwrap();
        manifest += &format!("\n[sprites.{name}]\nfile = \"sprites/{name}.png\"\n");
        if only {
            manifest += "palette_only = true\n";
        }
    }
    manifest += "\n[palettes.town]\nfile = \"surfaces/town.palette.ron\"\n";
    std::fs::write(assets.join("manifest.toml"), manifest).unwrap();
    std::fs::create_dir_all(assets.join("surfaces")).unwrap();
    std::fs::write(assets.join("surfaces/town.palette.ron"), TEXT).unwrap();
}

fn select(h: &mut Harness<'static, App>) {
    let logical = "surfaces/town".to_string();
    h.state_mut()
        .cmds
        .push(Cmd::SelectAsset(AssetSel::Palette(logical)));
    h.state_mut().cmds.push(Cmd::FocusTab(Tab::Inspector));
    h.run_steps(4);
}

fn text() -> String {
    std::fs::read_to_string(FILE).unwrap()
}

fn file() -> PaletteDef {
    PaletteDef::from_ron(&text()).unwrap()
}

/// The baked table, which the views draw from.
fn table(h: &Harness<'static, App>) -> Vec<u8> {
    h.state().project.palette_blobs["surfaces/town"].1.clone()
}

/// The field showing `value`, emptied and typed over, then left with Enter.
fn retype(h: &mut Harness<'static, App>, value: &str, typed: &str) {
    let field = h
        .get_all_by_role(Role::TextInput)
        .find(|n| n.value().as_deref() == Some(value))
        .unwrap_or_else(|| panic!("no text field showing `{value}`"));
    field.scroll_to_me();
    h.run_steps(6);
    h.get_all_by_role(Role::TextInput)
        .find(|n| n.value().as_deref() == Some(value))
        .unwrap()
        .focus();
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    h.run_steps(1);
    h.event(egui::Event::Text(typed.into()));
    h.run_steps(2);
    h.key_press(Key::Enter);
    h.run_steps(4);
}

/// A key chord with the pointer over the Inspector.
fn over_panel(h: &mut Harness<'static, App>, key: Key) {
    let area = h.state().palette_edit.as_ref().unwrap().area.unwrap().1;
    h.hover_at(area.center());
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::COMMAND, key);
    h.run_steps(4);
}

#[test]
#[ignore = "GPU; run with --ignored --test-threads=1"]
fn a_surface_palette_edit_is_written_over_the_file_and_undone() {
    let Some((mut h, _tmp, repo)) = temp_project_app_with(egui::vec2(1600.0, 940.0), setup) else {
        return;
    };
    select(&mut h);
    let first = table(&h);
    assert_eq!(text(), TEXT, "showing it writes nothing");

    // A number: in the file with its comments, in the library, and baked.
    set_value(&mut h, "UV scale of surface 0", 2.0);
    wait_for(&mut h, "the file", |_| file().by_index()[0].uv_scale == 2.0);
    assert!(
        trino_scene::lost_comments(TEXT, &text()).is_empty(),
        "{}",
        text()
    );
    assert_eq!(
        h.state().lib.surface_palettes["surfaces/town"],
        file(),
        "the views read the file's values"
    );
    wait_for(&mut h, "the bake of it", |a| {
        a.project.palette_blobs["surfaces/town"].1 != first
    });
    let one_change = text();

    // A texture: by the picker, and by a drag from the Assets panel.
    pick(&mut h, "Color of surface 3", "sprites/test_stone");
    wait_for(&mut h, "the picked sprite", |_| {
        file().by_index()[1].color == "sprites/test_stone"
    });
    press(&mut h, Role::Button, "Undo");
    wait_for(&mut h, "the undo", |_| text() == one_change);
    h.state_mut().cmds.push(Cmd::FocusTab(Tab::Assets));
    h.state_mut().assets_tab = AssetTab::Sprites;
    h.run_steps(4);
    let field = h.get_by_label("Color of surface 0").rect().center();
    drag_tile(&mut h, "test_stone", field, Modifiers::NONE);
    wait_for(&mut h, "the dropped sprite", |_| {
        file().by_index()[0].color == "sprites/test_stone"
    });
    evidence(&mut h, "palette_edited.png");

    // Ctrl+Z over the panel is the palette's, and the scene's stack is left.
    let scene = h.state().doc.rev();
    over_panel(&mut h, Key::Z);
    wait_for(&mut h, "Ctrl+Z", |_| text() == one_change);
    over_panel(&mut h, Key::Y);
    wait_for(&mut h, "Ctrl+Y", |_| {
        file().by_index()[0].color == "sprites/test_stone"
    });
    assert_eq!(h.state().doc.rev(), scene);

    // Surfaces come and go.
    press(&mut h, Role::Button, "Add surface");
    wait_for(&mut h, "the new surface", |_| file().entries.len() == 3);
    assert_eq!(file().by_index()[1].index, 1);
    press(&mut h, Role::Button, "Remove surface 1");
    wait_for(&mut h, "its removal", |_| file().entries.len() == 2);
    assert!(text().contains("// Lime, old.") && text().contains("// front"));

    // A tint group renamed takes what names it along.
    retype(&mut h, "walls", "house");
    wait_for(&mut h, "the rename", |_| file().tints[0].name == "house");
    assert_eq!(file().by_index()[0].tint.as_deref(), Some("house"));

    // What the file refuses is said beside the field and not written.
    let before = text();
    retype(&mut h, "#e8d9b0", "red");
    assert!(h.query_by_label_contains("tints[0].color").is_some());
    assert!(h.query_by_label_contains("Not saved").is_some());
    assert_eq!(text(), before);
    press(&mut h, Role::Button, "Undo");
    assert!(h.query_by_label_contains("tints[0].color").is_none());
    assert_eq!(text(), before);

    // A texture of another size is said where it is set.
    pick(&mut h, "Color of surface 3", "sprites/test_small");
    assert!(h.query_by_label_contains("every texture of").is_some());
    evidence(&mut h, "palette_size.png");

    // An outside edit is taken, and nothing steps back past it.
    let theirs = text()
        .replace("#e8d9b0", "#2040c0")
        .replace("test_small", "test_brick");
    std::fs::write(FILE, &theirs).unwrap();
    wait_for(&mut h, "the outside edit", |a| {
        a.lib.surface_palettes["surfaces/town"].tints[0].color == "#2040c0"
    });
    h.run_steps(4);
    assert!(!h.state().palette_edit.as_ref().unwrap().can_undo());
    assert_eq!(text(), theirs);
    // Text that does not read is left alone.
    std::fs::write(FILE, "(version: 1, entries: [").unwrap();
    wait_for(&mut h, "the broken file", |a| {
        a.palette_edit.as_ref().is_some_and(|e| e.broken.is_some())
    });
    h.run_steps(4);
    assert!(h.query_by_label_contains("does not read").is_some());
    assert_eq!(text(), "(version: 1, entries: [");
    leave_temp_project(&repo);
}

#[test]
#[ignore = "GPU; run with --ignored --test-threads=1"]
fn the_palette_panel_holds_at_both_sizes() {
    for size in [egui::vec2(960.0, 600.0), egui::vec2(1600.0, 940.0)] {
        let Some((mut h, _tmp, repo)) = temp_project_app_with(size, setup) else {
            return;
        };
        select(&mut h);
        crate::layout_audit::assert_clean(&mut h, size, true, "a palette");
        evidence(&mut h, &format!("palette_{}.png", size.x));
        // With dirt and its fields, and a problem said.
        let dirty = TEXT.replace(
            "    tints:",
            "    dirt: \"sprites/test_small\",\n    tints:",
        );
        std::fs::write(FILE, dirty).unwrap();
        wait_for(&mut h, "the dirt", |a| {
            a.lib.surface_palettes["surfaces/town"].dirt.is_some()
        });
        h.run_steps(4);
        retype(&mut h, "#e8d9b0", "red");
        crate::layout_audit::assert_clean(&mut h, size, true, "a palette with a problem");
        evidence(&mut h, &format!("palette_problem_{}.png", size.x));
        press(&mut h, Role::Button, "Add tint group");
        crate::layout_audit::assert_clean(&mut h, size, true, "a palette's tint groups");
        evidence(&mut h, &format!("palette_end_{}.png", size.x));
        leave_temp_project(&repo);
    }
}
