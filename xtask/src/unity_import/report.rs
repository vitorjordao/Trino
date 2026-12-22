//! The import report: what was converted, what was approximated, what was
//! left out and why, and the budget per scene. Deterministic text (no dates,
//! no machine paths), so it is one of the files a re-run does not change.

use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sev {
    Info,
    Warn,
    Error,
}

impl Sev {
    pub fn label(self) -> &'static str {
        match self {
            Sev::Info => "info",
            Sev::Warn => "warning",
            Sev::Error => "error",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Item {
    pub sev: Sev,
    /// A stable name for the kind of finding (`unpacked`, `unmapped_script`).
    pub cat: &'static str,
    /// The scene, prefab or asset it was found in.
    pub scope: String,
    pub msg: String,
}

/// One scene's budget line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SceneBudget {
    pub scene: String,
    pub entities: usize,
    pub draws: usize,
    pub triangles: u64,
    pub collision_triangles: u64,
    /// Static mesh entities that share a material and a cell: the draws a
    /// merge would save (see the proposal).
    pub merge_groups: Vec<MergeGroup>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MergeGroup {
    pub material: String,
    pub cell: [i32; 3],
    pub members: usize,
    pub triangles: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub items: Vec<Item>,
    pub budgets: Vec<SceneBudget>,
    /// Files written / left alone / removed by this run.
    pub written: Vec<String>,
    pub unchanged: usize,
    pub removed: Vec<String>,
    /// What the audit measured: (scene, entities compared, worst error in mm,
    /// the entity that has it).
    pub audits: Vec<(String, usize, f64, String)>,
    /// Counts of what was made, by name (`scenes`, `prefabs`, `models`...).
    pub counts: BTreeMap<&'static str, usize>,
    seen: std::collections::BTreeSet<Item>,
    /// An error stopped the run before anything was written.
    pub not_written: bool,
}

impl Report {
    pub fn add(&mut self, sev: Sev, cat: &'static str, scope: &str, msg: impl Into<String>) {
        let item = Item {
            sev,
            cat,
            scope: scope.to_string(),
            msg: msg.into(),
        };
        if self.seen.insert(item.clone()) {
            self.items.push(item);
        }
    }

    pub fn info(&mut self, cat: &'static str, scope: &str, msg: impl Into<String>) {
        self.add(Sev::Info, cat, scope, msg);
    }

    pub fn warn(&mut self, cat: &'static str, scope: &str, msg: impl Into<String>) {
        self.add(Sev::Warn, cat, scope, msg);
    }

    pub fn error(&mut self, cat: &'static str, scope: &str, msg: impl Into<String>) {
        self.add(Sev::Error, cat, scope, msg);
    }

    pub fn count(&mut self, what: &'static str, n: usize) {
        *self.counts.entry(what).or_insert(0) += n;
    }

    pub fn errors(&self) -> usize {
        self.items.iter().filter(|i| i.sev == Sev::Error).count()
    }

    /// The report as text. `full` lists every finding; otherwise each
    /// category shows its first few (the file written to the project is the
    /// full one).
    pub fn text(&self, full: bool) -> String {
        let mut out = String::new();
        out.push_str("Unity import report\n===================\n\n");
        if !self.counts.is_empty() {
            let line: Vec<String> = self
                .counts
                .iter()
                .map(|(k, v)| format!("{v} {k}"))
                .collect();
            out.push_str(&format!("made: {}\n\n", line.join(", ")));
        }
        let mut sorted = self.items.clone();
        sorted.sort();
        // Errors first, then warnings, then info; a category at a time.
        for sev in [Sev::Error, Sev::Warn, Sev::Info] {
            let mut cats: BTreeMap<&str, Vec<&Item>> = BTreeMap::new();
            for i in sorted.iter().filter(|i| i.sev == sev) {
                cats.entry(i.cat).or_default().push(i);
            }
            for (cat, items) in cats {
                out.push_str(&format!("{} {cat} ({})\n", sev.label(), items.len()));
                let shown = if full { items.len() } else { 5 };
                for i in items.iter().take(shown) {
                    out.push_str(&format!("  {}: {}\n", i.scope, i.msg));
                }
                if items.len() > shown {
                    out.push_str(&format!(
                        "  ... and {} more (the full list is in assets/unity-import/report.txt)\n",
                        items.len() - shown
                    ));
                }
            }
        }
        if !self.audits.is_empty() {
            out.push_str("\naudit (world positions against the export)\n");
            for (scene, n, worst, at) in &self.audits {
                out.push_str(&format!(
                    "  {scene}: {n} entities, worst {worst:.3} mm{}\n",
                    if *worst > 0.0 {
                        format!(" ({at})")
                    } else {
                        String::new()
                    }
                ));
            }
        }
        if !self.budgets.is_empty() {
            out.push_str("\nbudget per scene\n");
            for b in &self.budgets {
                out.push_str(&format!(
                    "  {}: {} entities, {} draws, {} triangles, {} collision triangles\n",
                    b.scene, b.entities, b.draws, b.triangles, b.collision_triangles
                ));
                let saved: usize = b.merge_groups.iter().map(|g| g.members - 1).sum();
                if saved > 0 {
                    out.push_str(&format!(
                        "    merge proposal: {} static draws would become {} (same material, same 16 m cell):\n",
                        b.merge_groups.iter().map(|g| g.members).sum::<usize>(),
                        b.merge_groups.len()
                    ));
                    for g in b
                        .merge_groups
                        .iter()
                        .take(if full { usize::MAX } else { 5 })
                    {
                        out.push_str(&format!(
                            "      {} in cell ({}, {}, {}): {} meshes, {} triangles\n",
                            g.material, g.cell[0], g.cell[1], g.cell[2], g.members, g.triangles
                        ));
                    }
                }
            }
        }
        out
    }

    /// The summary of what a run did to the disk.
    pub fn disk_text(&self) -> String {
        if self.not_written {
            return "nothing written: the import has errors".to_string();
        }
        format!(
            "{} file(s) written, {} unchanged, {} removed",
            self.written.len(),
            self.unchanged,
            self.removed.len()
        )
    }

    pub fn json(&self) -> String {
        let esc = |s: &str| {
            let mut o = String::new();
            for c in s.chars() {
                match c {
                    '"' => o.push_str("\\\""),
                    '\\' => o.push_str("\\\\"),
                    '\n' => o.push_str("\\n"),
                    c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
                    c => o.push(c),
                }
            }
            o
        };
        let mut s = String::from("{\n  \"findings\": [");
        let mut sorted = self.items.clone();
        sorted.sort();
        for (n, i) in sorted.iter().enumerate() {
            s.push_str(&format!(
                "{}\n    {{\"severity\": \"{}\", \"category\": \"{}\", \"scope\": \"{}\", \"message\": \"{}\"}}",
                if n == 0 { "" } else { "," },
                i.sev.label(),
                i.cat,
                esc(&i.scope),
                esc(&i.msg)
            ));
        }
        s.push_str("\n  ],\n  \"audit\": [");
        for (n, (scene, entities, worst, at)) in self.audits.iter().enumerate() {
            s.push_str(&format!(
                "{}\n    {{\"scene\": \"{}\", \"entities\": {entities}, \"worst_mm\": {worst:.4}, \"at\": \"{}\"}}",
                if n == 0 { "" } else { "," },
                esc(scene),
                esc(at)
            ));
        }
        s.push_str("\n  ],\n  \"budget\": [");
        for (n, b) in self.budgets.iter().enumerate() {
            s.push_str(&format!(
                "{}\n    {{\"scene\": \"{}\", \"entities\": {}, \"draws\": {}, \"triangles\": {}, \"collision_triangles\": {}, \"merge_groups\": {}}}",
                if n == 0 { "" } else { "," },
                esc(&b.scene),
                b.entities,
                b.draws,
                b.triangles,
                b.collision_triangles,
                b.merge_groups.len()
            ));
        }
        s.push_str("\n  ],\n  \"counts\": {");
        for (n, (k, v)) in self.counts.iter().enumerate() {
            s.push_str(&format!("{}\"{k}\": {v}", if n == 0 { "" } else { ", " }));
        }
        s.push_str("},\n  \"written\": ");
        s.push_str(&self.written.len().to_string());
        s.push_str(",\n  \"unchanged\": ");
        s.push_str(&self.unchanged.to_string());
        s.push_str(",\n  \"removed\": ");
        s.push_str(&self.removed.len().to_string());
        s.push_str("\n}\n");
        s
    }
}
