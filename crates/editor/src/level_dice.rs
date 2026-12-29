//! What a person, a save, a version control and a dead editor do to the files
//! of a level, in any order (issue #337): files broken, mended, listed twice,
//! deleted and written by somebody else, with the document told of it or not.
//!
//! What must hold is written here over again, from the disk and the scene
//! alone: the document's own idea of what is saved is what is on trial.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use trino_scene::level::{clear, part_scene, places, read_part};
use trino_scene::{Entity, Scene};

use crate::doc::{Doc, Saving};
use crate::edits::Dice;
use crate::level_files::Outside;

const OWN: &str = "isle";
/// The files there may be, the level's own first.
const NAMES: [&str; 6] = [OWN, "north", "south", "caves", "east", "deep/west"];

/// Each file has one that nobody touches: a file without it was written by
/// something that had not read it, and a level with two of it read it twice.
fn anchor(name: &str) -> String {
    format!("anchor of {name}")
}

type Bytes = Option<Vec<u8>>;

struct Game {
    dir: tempfile::TempDir,
    doc: Doc,
    dice: Dice,
    /// Numbers the entities, so that no two texts are one by chance.
    next: usize,
    /// Written by somebody else, and the document has not heard of it.
    unheard: BTreeSet<&'static str>,
    /// The texts of each file that were on the screen, or that somebody was
    /// told of: what a save may write over.
    known: BTreeMap<&'static str, BTreeSet<Vec<u8>>>,
    /// The texts a dead editor's edits were brought back over.
    given_up: BTreeSet<(&'static str, Vec<u8>)>,
    /// What each file has had.
    had: Vec<(&'static str, Vec<u8>)>,
    /// How many times each thing happened.
    count: BTreeMap<&'static str, usize>,
}

impl Game {
    fn new(seed: u64) -> Game {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("deep")).unwrap();
        let mut dice = Dice::new(seed);
        for name in &NAMES[..3] {
            let mut scene = Scene::new(*name);
            scene.entities.push(Entity::new(anchor(name)));
            let mut tower = Entity::new(format!("tower of {name}"));
            tower.children.push(Entity::new(format!("bell of {name}")));
            scene.entities.push(tower);
            if *name == OWN {
                scene.parts = vec!["north".into(), "south".into()];
            }
            std::fs::write(file(&dir, name), scene.to_ron()).unwrap();
        }
        // (Opened broken, or without one of its files, too.)
        match dice.roll(4) {
            0 => std::fs::write(file(&dir, "north"), "(oops").unwrap(),
            1 => std::fs::remove_file(file(&dir, "south")).unwrap(),
            _ => {}
        }
        let own = std::fs::read_to_string(file(&dir, OWN)).unwrap();
        let mut game = Game {
            doc: Doc::open(file(&dir, OWN), own).unwrap(),
            dir,
            dice,
            next: 0,
            unheard: BTreeSet::new(),
            known: BTreeMap::new(),
            given_up: BTreeSet::new(),
            had: Vec::new(),
            count: BTreeMap::new(),
        };
        game.see();
        game
    }

    fn file(&self, name: &str) -> PathBuf {
        file(&self.dir, name)
    }

    fn disk(&self, name: &str) -> Bytes {
        std::fs::read(self.file(name)).ok()
    }

    /// What the file says, when it is a part, or the level's own.
    fn says(&self, name: &str) -> Option<Scene> {
        if name == OWN {
            let text = std::fs::read_to_string(self.file(name)).ok()?;
            return Scene::from_ron(&text).ok();
        }
        let (part, mut entities) = read_part(&self.file(OWN), &[name.to_string()], 0);
        entities.iter_mut().for_each(clear);
        let mut scene = part.own;
        scene.entities = entities;
        part.broken.is_none().then_some(scene)
    }

    /// The files on the screen, with what is there of each.
    fn shown(&self) -> Vec<(&'static str, Scene)> {
        let scene = &self.doc.scene;
        let mut own = Scene::clone(scene);
        own.entities.retain(|e| e.part == 0);
        own.entities.iter_mut().for_each(clear);
        let mut out = vec![(OWN, own)];
        for (i, name) in scene.parts.iter().enumerate() {
            if self.doc.part_out(i).is_none() {
                let name = NAMES.iter().find(|n| *n == name).unwrap();
                let own = self.doc.own_of(i).unwrap();
                out.push((name, part_scene(scene, own, i)));
            }
        }
        out
    }

    /// What the files on the screen have, when it is what is on the screen, may
    /// be written over from now on.
    fn see(&mut self) {
        for (name, scene) in self.shown() {
            if self.says(name) == Some(scene)
                && let Some(text) = self.disk(name)
            {
                self.known.entry(name).or_default().insert(text);
            }
        }
    }

    fn new_name(&mut self, what: &str) -> String {
        self.next += 1;
        format!("{what}-{}", self.next)
    }

    /// An entity of somebody's, not an anchor.
    fn pick(&mut self) -> Option<Vec<usize>> {
        let mut paths = Vec::new();
        self.doc.scene.walk(|p, e| {
            if !e.name.starts_with("anchor") {
                paths.push(p.to_vec());
            }
        });
        (!paths.is_empty()).then(|| self.dice.of(&paths).clone())
    }

    /// Another text for the file `name`: a scene most of the time.
    fn other_text(&mut self, name: &'static str) -> Bytes {
        let new = self.new_name("theirs");
        let scene = self.says(name).or_else(|| {
            let mut scene = Scene::new(name);
            scene.entities.push(Entity::new(anchor(name)));
            Some(scene)
        });
        let mut scene = scene.unwrap();
        match self.dice.roll(3) {
            0 => scene.environment.camera.eye[0] += 1.0,
            1 => {
                let mut theirs = scene.entities.iter_mut();
                if let Some(e) = theirs.find(|e| !e.name.starts_with("anchor")) {
                    e.name = new;
                }
            }
            _ => scene.entities.push(Entity::new(new)),
        }
        if name == OWN {
            for _ in 0..self.dice.roll(3) {
                let at = self.dice.roll(scene.parts.len() + 1);
                match self.dice.roll(5) {
                    0 | 1 if at < scene.parts.len() => _ = scene.parts.remove(at),
                    // (One that is there already, or the level itself.)
                    2 => scene.parts.insert(at, self.dice.of(&NAMES).to_string()),
                    3 => scene.parts.reverse(),
                    _ => {
                        let new = self.dice.of(&NAMES[1..]).to_string();
                        if !scene.parts.contains(&new) {
                            scene.parts.insert(at, new);
                        }
                    }
                }
            }
        }
        let text = scene.to_ron();
        match self.dice.roll(12) {
            0..=6 => Some(text.into()),
            7 | 8 => {
                let half = text.len() / 2;
                let half = (half..).find(|i| text.is_char_boundary(*i)).unwrap();
                Some(format!("{}\n<<<<<<< ours\n{}", &text[..half], &text[half..]).into())
            }
            9 => None,
            10 => Some(match self.dice.roll(3) {
                0 => vec![0xff, 0xfe, 0x00],
                1 => Vec::new(),
                _ if name == OWN => b"(".to_vec(),
                _ => br#"(version: 17, name: "a level", parts: ["x"], entities: [])"#.to_vec(),
            }),
            _ => {
                let mut had = self.had.iter().filter(|(n, _)| *n == name);
                had.next_back().map(|(_, text)| text.clone())
            }
        }
    }

    fn hear(&mut self, name: &'static str) {
        self.unheard.remove(name);
        if let Outside::Left(why) = self.doc.outside(&self.file(name)) {
            assert!(why.contains(name), "{why}");
            let text = self.disk(name).unwrap();
            self.known.entry(name).or_default().insert(text);
            self.note("left for the edits here");
        }
    }

    fn note(&mut self, what: &'static str) {
        *self.count.entry(what).or_default() += 1;
    }

    fn step(&mut self) {
        match self.dice.roll(34) {
            0..=4 => {
                if let Some(path) = self.pick() {
                    let name = self.new_name("mine");
                    self.doc.scene.get_mut(&path).unwrap().name = name;
                }
            }
            5 | 6 => {
                let files = self.shown();
                let i = self.dice.roll(files.len());
                let mut new = Entity::new(self.new_name("new"));
                let list = &self.doc.scene.parts;
                let at = |p: &String| *p == files[i].0;
                let out = |i: &usize| self.doc.part_out(*i).is_none();
                let at = (0..list.len()).filter(out).find(|i| at(&list[*i]));
                new.part = at.map_or(0, |i| i as u16 + 1);
                self.doc.scene.insert(None, new);
            }
            7 => {
                if let Some(path) = self.pick() {
                    self.doc.scene.remove(&path);
                }
            }
            8 | 9 => {
                if let Some(path) = self.pick() {
                    let to = self.dice.roll(self.doc.scene.parts.len() + 1);
                    let _ = self.doc.move_to_part(&[path], to);
                }
            }
            10 => {
                if let Some(path) = self.pick() {
                    self.doc.scene.reparent(&path, None);
                }
            }
            11 => {
                let name = *self.dice.of(&NAMES);
                let new = self.disk(name).is_none();
                if self.doc.add_part(name).is_ok() && new {
                    let mut e = Entity::new(anchor(name));
                    e.part = self.doc.scene.parts.len() as u16;
                    self.doc.scene.insert(None, e);
                    self.note("a new file");
                }
            }
            12 | 13 => {
                let i = self.dice.roll(self.doc.scene.parts.len() + 1);
                if self.doc.remove_part(i).is_ok() {
                    self.note("a file taken off");
                }
            }
            14 => {
                let (i, away) = (self.dice.roll(3), self.dice.roll(2) == 0);
                self.doc.set_away(i, away);
            }
            15..=18 => {
                for _ in 0..=self.dice.roll(4) {
                    self.doc.undo();
                }
            }
            19 | 20 => _ = self.doc.redo(),
            21..=24 => return self.save(),
            25..=30 => {
                let name = *self.dice.of(&NAMES);
                let new = self.other_text(name);
                if let Some(text) = &new {
                    std::fs::write(self.file(name), text).unwrap();
                    self.had.push((name, text.clone()));
                } else {
                    let _ = std::fs::remove_file(self.file(name));
                }
                // (Nobody follows a file that is in no list. The document
                // looks for itself when it lists it.)
                if self.doc.holds(&self.file(name)) {
                    self.unheard.insert(name);
                }
                if self.dice.roll(3) > 0 {
                    self.hear(name);
                }
            }
            31 => {
                while let Some(name) = self.unheard.first().copied() {
                    self.hear(name);
                }
            }
            32 => {
                if let Ok(text) = std::fs::read_to_string(self.file(OWN))
                    && self.doc.revert(text).is_ok()
                {
                    self.unheard.clear();
                    self.note("a revert");
                }
            }
            _ => self.recover(),
        }
        self.doc.commit(true);
    }

    /// A dead editor's copy of one of the files comes back.
    fn recover(&mut self) {
        let shown = self.shown();
        let (name, mut kept) = shown[self.dice.roll(shown.len())].clone();
        // (Of a part that is not here, which is what a crash leaves too.)
        let outs = (0..self.doc.scene.parts.len()).filter(|i| self.doc.part_out(*i).is_some());
        let outs: Vec<String> = outs.map(|i| self.doc.scene.parts[i].clone()).collect();
        let name = match outs.first().filter(|_| self.dice.roll(2) == 0) {
            Some(out) => {
                kept = Scene::new(out.clone());
                kept.entities.push(Entity::new(anchor(out)));
                *NAMES.iter().find(|n| *n == out).unwrap()
            }
            None => name,
        };
        kept.entities.push(Entity::new(self.new_name("kept")));
        let part = (name != OWN).then_some(name);
        if self.doc.recover_file(part, kept).is_ok() {
            self.given_up
                .extend(self.disk(name).map(|text| (name, text)));
            self.note("a recovery");
        }
    }

    fn save(&mut self) {
        let before = NAMES.map(|name| self.disk(name));
        let (dirty, had_unheard) = (self.doc.dirty(), !self.unheard.is_empty());
        let saved = self.doc.save(Saving::Asked);
        let after = NAMES.map(|name| self.disk(name));
        let wrote = match saved {
            Err(why) => {
                assert_eq!(before, after, "all or nothing");
                assert!(self.doc.dirty(), "{why}, and clean");
                assert!(dirty || had_unheard, "{why}: there was nothing to save");
                for (name, text) in NAMES.iter().zip(before) {
                    // (The person was told of this very text.)
                    let told =
                        slashed(&why).contains(&slashed(&self.file(name).display().to_string()));
                    if let Some(text) = text.filter(|_| told && self.says(name).is_some()) {
                        self.known.entry(name).or_default().insert(text);
                    }
                }
                return self.note("a save refused");
            }
            Ok(wrote) => wrote,
        };
        let shown: BTreeMap<_, _> = self.shown().into_iter().collect();
        for (i, name) in NAMES.iter().enumerate() {
            let file = self.file(name);
            let mine = wrote.iter().any(|w| w.file == file);
            assert!(mine || before[i] == after[i], "{name} is not said");
            if !mine {
                continue;
            }
            let here = shown.get(name).expect("only what is on the screen");
            assert_eq!(self.says(name).as_ref(), Some(here), "{name}");
            let anchors = here.entities.iter().filter(|e| e.name == anchor(name));
            assert_eq!(anchors.count(), 1, "{name} was not all here");
            if let Some(text) = &before[i] {
                let known = self.known.get(name).is_some_and(|k| k.contains(text));
                let given_up = self.given_up.contains(&(*name, text.clone()));
                assert!(
                    known || given_up || before[i] == after[i],
                    "{name}, written over: {}",
                    String::from_utf8_lossy(text)
                );
            }
        }
        if self.doc.dirty() {
            let why = self.doc.never_saved();
            assert!(!why.is_empty(), "dirty after a save, and no word");
            self.note("a save that says what is not in it");
        }
        self.note("a save");
        self.had.extend(
            NAMES
                .iter()
                .zip(after)
                .filter_map(|(name, text)| Some((*name, text?))),
        );
    }

    /// What holds after anything at all.
    fn check(&mut self) {
        let shown = self.shown();
        // Every entity is in a file there is, and once.
        let parts = &self.doc.scene.parts;
        assert!(
            places(&self.doc.scene)
                .iter()
                .all(|(f, _)| *f <= parts.len())
        );
        for name in NAMES {
            let mut found = 0;
            let mut look = |e: &Entity| found += usize::from(e.name == anchor(name));
            self.doc.scene.walk(|_, e| look(e));
            let here = usize::from(shown.iter().any(|(n, _)| *n == name));
            assert_eq!(found, here, "{name} is here {here} time(s)");
        }
        if !self.unheard.is_empty() {
            return;
        }
        // Clean is that, whatever happened; and what a file lacks is said to
        // be unsaved.
        let unsaved = self.doc.unsaved();
        if !self.doc.dirty() {
            assert!(unsaved.is_empty(), "{unsaved:?}");
        }
        for (name, scene) in &shown {
            if self.says(name).as_ref() != Some(scene) {
                assert!(self.doc.dirty(), "{name} is another on disk, and clean");
                // (Or that it is broken there, with no edit of ours.)
                let file = slashed(&self.file(name).display().to_string());
                let never = self.doc.never_saved();
                let said = never.iter().any(|w| slashed(w).starts_with(&file));
                assert!(
                    unsaved.contains(&self.file(name)) || said,
                    "{name}: {unsaved:?}"
                );
            }
        }
        for (i, name) in self.doc.scene.parts.iter().enumerate() {
            let out = self.doc.part_out(i).is_some();
            let refused = self.doc.scene.parts[..i].contains(name) || name == OWN;
            if out && !refused && self.says(name).is_some() {
                assert!(self.doc.dirty(), "{name} has something, and is not here");
            }
        }
        // (No false alarm either: it would be a question on every close.)
        let out = !self.doc.never_saved().is_empty();
        let same = |(name, scene): &(&str, Scene)| self.says(name).as_ref() == Some(scene);
        if shown.iter().all(same) && !out {
            assert!(!self.doc.dirty(), "all of it is on disk: {unsaved:?}");
        }
        if self.doc.dirty() {
            assert!(out || !unsaved.is_empty(), "dirty, and nothing says why");
        }
    }
}

/// Text with a path in it, to compare on every system.
fn slashed(text: &str) -> String {
    text.replace('\\', "/")
}

fn file(dir: &tempfile::TempDir, name: &str) -> PathBuf {
    dir.path().join(format!("{name}.scene.ron"))
}

/// Clean is when what is on the screen is on the disk, file by file; and a save
/// writes over no text that nobody saw here, nor a file whose entities are not
/// in the level.
#[test]
fn whatever_becomes_of_the_files_no_work_is_lost_with_no_word() {
    let mut count: BTreeMap<&str, usize> = BTreeMap::new();
    for seed in 1..=150 {
        let mut game = Game::new(seed);
        for step in 0..40 {
            let look = |game: &mut Game| {
                game.step();
                game.see();
                game.check();
            };
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| look(&mut game)));
            if let Err(e) = done {
                eprintln!("seed {seed}, step {step}");
                std::panic::resume_unwind(e);
            }
        }
        // All the way back, and all the way here again.
        let here = (game.doc.scene.clone(), game.doc.broken_parts().len());
        let mut back = 0;
        while game.doc.undo() {
            back += 1;
            game.see();
            game.check();
        }
        (0..back).for_each(|_| assert!(game.doc.redo()));
        let again = (game.doc.scene.clone(), game.doc.broken_parts().len());
        assert!(here == again, "seed {seed}: {back} steps");
        for (what, n) in game.count {
            *count.entry(what).or_default() += n;
        }
    }
    // (The same dice each time: it did all of that.)
    let rare: Vec<_> = count.iter().filter(|(_, n)| **n < 5).collect();
    assert!(count.len() == 8 && rare.is_empty(), "{count:?}");
}
