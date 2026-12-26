//! Tuning tables as text: `<name>.tuning.ron` (issue #184, ADR 0087), written
//! as `const` Rust for the game and as a `TTUN` blob for a running PC game
//! ([`trino_core::tuning`]).
//!
//! ```ron
//! (
//!     version: 1,
//!     types: (
//!         Enemy: (speed: F32, health: I32, drops: List(Drop, 2)),
//!         Drop: (item: Text, chance: F32),
//!     ),
//!     tables: (
//!         grunt: Enemy(
//!             speed: 2.5,
//!             health: 3,
//!             drops: [(item: "coin", chance: 0.5), (item: "key", chance: 0.1)],
//!         ),
//!         brute: Enemy(speed: 1.2, health: 9, drops: [(item: "axe", chance: 1), (item: "", chance: 0)]),
//!     ),
//! )
//! ```
//!
//! A field is `Bool`, `I32`, `F32`, `Text`, `Vec2`, `Vec3`, `Color` (`(r, g, b)`
//! or `(r, g, b, a)`, 0..=255), a type of the file, or `List(<any>, <count>)`.
//! Several tables of one type are several entries under `tables`.
//!
//! The file is RON, read by a small parser of its own: every problem names its
//! line, which `ron` can't do for a field that is well written and wrong.

use std::collections::BTreeSet;
use std::fmt::{self, Write as _};

use trino_core::tuning::{TTUN_FORMAT, TTUN_MAGIC, line};

/// A tuning file's extension.
pub const TUNING_EXT: &str = ".tuning.ron";

/// How a Rust file an export wrote begins.
pub const GENERATED: &str = "// @generated from";
/// The longest `List`.
pub const MAX_LIST: usize = 1024;
const MAX_DEPTH: usize = 32;

/// Something wrong in a file, and where (both from 1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

/// Every problem as `<path>:<line>:<column>: <message>`, one a line.
pub fn report(path: &str, problems: &[Problem]) -> String {
    let lines: Vec<String> = problems
        .iter()
        .map(|p| format!("{path}:{}:{}: {}", p.line, p.column, p.message))
        .collect();
    lines.join("\n")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Type {
    Bool,
    I32,
    F32,
    Text,
    Vec2,
    Vec3,
    Color,
    List(Box<Type>, usize),
    /// A type of the file.
    Struct(String),
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Type::List(of, n) => write!(f, "List({of}, {n})"),
            Type::Struct(name) => f.write_str(name),
            plain => write!(f, "{plain:?}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    I32(i32),
    F32(f32),
    Text(String),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    Color([u8; 4]),
    List(Vec<Value>),
    /// The type's name and its fields, in the type's order.
    Struct(String, Vec<(String, Value)>),
}

/// How a report writes it (lists and structs are split into their fields).
impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Bool(v) => write!(f, "{v}"),
            Value::I32(v) => write!(f, "{v}"),
            Value::F32(v) => write!(f, "{v:?}"),
            Value::Text(v) => write!(f, "{v:?}"),
            Value::Vec2([x, y]) => write!(f, "({x:?}, {y:?})"),
            Value::Vec3([x, y, z]) => write!(f, "({x:?}, {y:?}, {z:?})"),
            Value::Color([r, g, b, a]) => write!(f, "({r}, {g}, {b}, {a})"),
            Value::List(v) => write!(f, "[{} values]", v.len()),
            Value::Struct(name, _) => f.write_str(name),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TypeDef {
    pub name: String,
    pub fields: Vec<(String, Type)>,
}

/// A file read and checked.
#[derive(Clone, Debug, PartialEq)]
pub struct TuningDef {
    pub version: u32,
    pub types: Vec<TypeDef>,
    /// Each one a [`Value::Struct`].
    pub tables: Vec<(String, Value)>,
}

impl TuningDef {
    /// Read `text`; every problem found, in the file's order.
    pub fn from_ron(text: &str) -> Result<TuningDef, Vec<Problem>> {
        let mut p = Parser { text, at: 0 };
        let root = p.document().map_err(|e| vec![e])?;
        let mut c = Checker {
            text,
            problems: Vec::new(),
            types: Vec::new(),
        };
        let def = c.file(&root);
        c.problems.sort_by_key(|p| (p.line, p.column));
        match def {
            Some(def) if c.problems.is_empty() => Ok(def),
            _ => Err(c.problems),
        }
    }

    /// The hash of the tables' names and fields, in order: what a blob and a
    /// program must agree on. Type names don't count, they aren't in the data.
    pub fn schema(&self) -> u32 {
        let mut s = String::new();
        for (name, value) in &self.tables {
            let Value::Struct(ty, _) = value else {
                continue;
            };
            let _ = write!(s, "{name}:");
            self.describe(&Type::Struct(ty.clone()), &mut s);
        }
        trino_core::asset_id(&s)
    }

    fn describe(&self, ty: &Type, out: &mut String) {
        match ty {
            Type::Struct(name) => {
                out.push('{');
                for (field, ty) in self.fields(name) {
                    let _ = write!(out, "{field}:");
                    self.describe(ty, out);
                }
                out.push('}');
            }
            Type::List(of, n) => {
                let _ = write!(out, "[{n}]");
                self.describe(of, out);
            }
            plain => {
                let _ = write!(out, "{plain};");
            }
        }
    }

    fn fields(&self, name: &str) -> &[(String, Type)] {
        self.types
            .iter()
            .find(|t| t.name == name)
            .map_or(&[], |t| &t.fields)
    }

    /// The `TTUN` blob.
    pub fn to_blob(&self) -> Vec<u8> {
        fn put(v: &Value, out: &mut Vec<u8>) {
            let floats = |f: &[f32], out: &mut Vec<u8>| {
                out.extend(f.iter().flat_map(|v| v.to_le_bytes()));
            };
            match v {
                Value::Bool(v) => out.push(*v as u8),
                Value::I32(v) => out.extend(v.to_le_bytes()),
                Value::F32(v) => floats(&[*v], out),
                Value::Vec2(v) => floats(v, out),
                Value::Vec3(v) => floats(v, out),
                Value::Color(v) => out.extend(v),
                Value::Text(v) => {
                    out.extend((v.len() as u32).to_le_bytes());
                    out.extend(v.as_bytes());
                }
                Value::List(v) => v.iter().for_each(|v| put(v, out)),
                Value::Struct(_, v) => v.iter().for_each(|(_, v)| put(v, out)),
            }
        }
        let mut payload = Vec::new();
        for (_, table) in &self.tables {
            put(table, &mut payload);
        }
        let mut out = TTUN_MAGIC.to_vec();
        for word in [
            TTUN_FORMAT,
            self.schema(),
            self.version,
            payload.len() as u32,
        ] {
            out.extend(word.to_le_bytes());
        }
        out.extend(payload);
        out
    }

    /// The generated module (`include!` it): a struct per type, the struct of
    /// the whole file (`<Name>`) with its [`trino_core::tuning::Tuning`]
    /// impl, and the check that stops a build whose RON file moved on.
    ///
    /// `text` is the file these tables were read from, `path` how messages
    /// call it, `include` the way to it from the generated file.
    pub fn to_rust(
        &self,
        name: &str,
        text: &str,
        path: &str,
        include: &str,
    ) -> Result<String, String> {
        let whole = check_table_name(name)?;
        if self.types.iter().any(|t| t.name == whole) {
            return Err(format!(
                "`{whole}` is the struct of the whole table `{name}`: give the type another name"
            ));
        }
        const DERIVE: &str = "#[allow(dead_code)]\n#[derive(Clone, Copy, Debug, PartialEq)]\n";
        let mut o = String::new();
        let _ = write!(
            o,
            "{GENERATED} `{path}` by `cargo xtask tuning export`: edit that file, not this one.\n\n"
        );
        for t in &self.types {
            let _ = writeln!(o, "{DERIVE}pub struct {} {{", t.name);
            for (field, ty) in &t.fields {
                let _ = writeln!(o, "    pub {field}: {},", rust_type(ty));
            }
            let _ = write!(
                o,
                "}}\n\nimpl {} {{\n    #[allow(dead_code)]\n    fn read(",
                t.name
            );
            let _ = writeln!(
                o,
                "r: &mut trino_core::tuning::TuningReader<'static>) -> Option<Self> {{"
            );
            let _ = writeln!(o, "        Some({} {{", t.name);
            for (field, ty) in &t.fields {
                let _ = writeln!(o, "            {field}: {}?,", rust_read(ty));
            }
            o.push_str("        })\n    }\n}\n\n");
        }
        let _ = writeln!(
            o,
            "/// The tables of `{path}`.\n{DERIVE}pub struct {whole} {{"
        );
        let tables: Vec<(&str, &str)> = self
            .tables
            .iter()
            .filter_map(|(n, v)| match v {
                Value::Struct(ty, _) => Some((n.as_str(), ty.as_str())),
                _ => None,
            })
            .collect();
        for (table, ty) in &tables {
            let _ = writeln!(o, "    pub {table}: {ty},");
        }
        let _ = writeln!(
            o,
            "}}\n\nimpl trino_core::tuning::Tuning for {whole} {{\n    \
             const NAME: &'static str = \"tuning/{name}\";\n    \
             const VERSION: u32 = {};\n    \
             const SCHEMA: u32 = {:#010x};\n    \
             #[allow(clippy::approx_constant)]\n    \
             const BAKED: &'static Self = &{whole} {{",
            self.version,
            self.schema()
        );
        for (table, value) in &self.tables {
            let _ = writeln!(o, "        {table}: {},", rust_value(value, 2));
        }
        o.push_str("    };\n\n");
        o.push_str(
            "    fn read(r: &mut trino_core::tuning::TuningReader<'static>) -> Option<Self> {\n",
        );
        let _ = writeln!(o, "        Some({whole} {{");
        for (table, ty) in &tables {
            let _ = writeln!(o, "            {table}: {ty}::read(r)?,");
        }
        o.push_str("        })\n    }\n}\n\n");
        let _ = write!(
            o,
            "// Stops the build, naming the line, when the RON file is no longer this one.\n\
             #[allow(long_running_const_eval)]\nconst _: () = trino_core::tuning::fresh(\n    \
             include_bytes!({include:?}),\n    {path:?},\n    &["
        );
        for (i, h) in line_hashes(text).iter().enumerate() {
            o.push_str(if i % 6 == 0 { "\n        " } else { " " });
            let _ = write!(o, "{h:#010x},");
        }
        o.push_str("\n    ],\n);\n");
        Ok(o)
    }

    /// Every value on its own: `(grunt.drops[0].chance, 0.5)`.
    pub fn flat(&self) -> Vec<(String, String)> {
        fn walk(path: &str, v: &Value, out: &mut Vec<(String, String)>) {
            match v {
                Value::Struct(_, fields) => {
                    for (name, v) in fields {
                        walk(&format!("{path}.{name}"), v, out);
                    }
                }
                Value::List(items) => {
                    for (i, v) in items.iter().enumerate() {
                        walk(&format!("{path}[{i}]"), v, out);
                    }
                }
                plain => out.push((path.to_string(), plain.to_string())),
            }
        }
        let mut out = Vec::new();
        for (name, v) in &self.tables {
            walk(name, v, &mut out);
        }
        out
    }
}

/// What changed in the table `name` between two revisions, as Markdown (a
/// heading and a table); `None` when no value and no version did.
/// A side that is `None` had no such table.
pub fn diff(name: &str, before: Option<&TuningDef>, after: Option<&TuningDef>) -> Option<String> {
    let flat = |d: Option<&TuningDef>| d.map(TuningDef::flat).unwrap_or_default();
    let (old, new) = (flat(before), flat(after));
    let find = |list: &[(String, String)], key: &str| {
        list.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    };
    let mut rows = Vec::new();
    for (key, now) in &new {
        let was = find(&old, key);
        if was.as_ref() != Some(now) {
            rows.push((key.clone(), was, Some(now.clone())));
        }
    }
    for (key, was) in &old {
        if find(&new, key).is_none() {
            rows.push((key.clone(), Some(was.clone()), None));
        }
    }
    let version = |d: Option<&TuningDef>| d.map(|d| d.version);
    let (v0, v1) = (version(before), version(after));
    if rows.is_empty() && v0 == v1 {
        return None;
    }
    let what = match (v0, v1) {
        (None, Some(v)) => format!("new, version {v}"),
        (Some(v), None) => format!("removed, was version {v}"),
        (Some(a), Some(b)) if a != b => format!("version {a} → {b}"),
        (Some(a), _) => format!("version {a}, not raised"),
        (None, None) => String::new(),
    };
    let cell = |v: Option<String>| match v {
        // A `|` would end the cell, and a backtick the code in it.
        Some(v) if v.contains('`') => format!("`` {} ``", v.replace('|', "\\|")),
        Some(v) => format!("`{}`", v.replace('|', "\\|")),
        None => "—".to_string(),
    };
    let mut out = format!("### `tuning/{name}` ({what})\n");
    if !rows.is_empty() {
        out.push_str("\n| Field | Before | After |\n|---|---|---|\n");
        for (key, was, now) in rows {
            let _ = writeln!(out, "| `{key}` | {} | {} |", cell(was), cell(now));
        }
    }
    Some(out)
}

/// The hash of each line of `text` that says something (what
/// [`trino_core::tuning::fresh`] compares).
pub fn line_hashes(text: &str) -> Vec<u32> {
    let (mut at, mut in_string) = (0, false);
    let mut out = Vec::new();
    while at < text.len() {
        let l = line(text.as_bytes(), at, in_string);
        if l.any {
            out.push(l.hash);
        }
        (at, in_string) = (l.next, l.in_string);
    }
    out
}

/// A table's name in the manifest (`boss_fight`) → its struct (`BossFight`).
pub fn check_table_name(name: &str) -> Result<String, String> {
    field_name(name).map_err(|e| format!("table `{name}`: {e}"))?;
    let camel: String = name
        .split('_')
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_ascii_uppercase().to_string() + c.as_str())
                .unwrap_or_default()
        })
        .collect();
    type_name(&camel).map_err(|e| format!("table `{name}`: `{camel}` {e}"))?;
    Ok(camel)
}

/// Words Rust keeps, today or for later.
const KEYWORDS: &[&str] = &[
    "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "crate",
    "do", "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if", "impl",
    "in", "let", "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub", "ref",
    "return", "self", "static", "struct", "super", "trait", "true", "try", "type", "typeof",
    "unsafe", "unsized", "use", "virtual", "where", "while", "yield",
];

fn field_name(s: &str) -> Result<(), String> {
    let word = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
    if !s.starts_with(|c: char| c.is_ascii_lowercase()) || !s.chars().all(word) {
        return Err("a name is lower_snake_case".into());
    }
    if s.contains("__") {
        // rustc warns about it in the generated code.
        return Err(format!("`{s}` has two `_` in a row"));
    }
    if KEYWORDS.contains(&s) {
        return Err(format!("`{s}` is a word of Rust's"));
    }
    Ok(())
}

/// Names the generated code says itself, and the builtin types.
const TAKEN: &[&str] = &[
    "Self",
    "Some",
    "None",
    "Option",
    "Clone",
    "Copy",
    "Debug",
    "PartialEq",
    "List",
    "Bool",
    "I32",
    "F32",
    "Text",
    "Vec2",
    "Vec3",
    "Color",
];

fn type_name(s: &str) -> Result<(), String> {
    if !s.starts_with(|c: char| c.is_ascii_uppercase())
        || !s.chars().all(|c| c.is_ascii_alphanumeric())
    {
        return Err("is not a type's name (UpperCamelCase)".into());
    }
    if TAKEN.contains(&s) {
        return Err("is taken".into());
    }
    Ok(())
}

fn rust_type(t: &Type) -> String {
    match t {
        Type::Bool => "bool".into(),
        Type::I32 => "i32".into(),
        Type::F32 => "f32".into(),
        Type::Text => "&'static str".into(),
        Type::Vec2 | Type::Vec3 | Type::Color => format!("trino_core::{t}"),
        Type::List(of, n) => format!("[{}; {n}]", rust_type(of)),
        Type::Struct(name) => name.clone(),
    }
}

/// An expression of type `Option<{rust_type}>` over the reader `r`.
fn rust_read(t: &Type) -> String {
    match t {
        Type::Struct(name) => format!("{name}::read(r)"),
        Type::List(of, _) => format!("r.list(|r| {})", rust_read(of)),
        plain => format!("r.{}()", plain.to_string().to_lowercase()),
    }
}

fn rust_value(v: &Value, depth: usize) -> String {
    let pad = "    ".repeat(depth);
    match v {
        Value::Bool(_) | Value::I32(_) | Value::F32(_) | Value::Text(_) => v.to_string(),
        Value::Vec2(_) => format!("trino_core::Vec2::new{v}"),
        Value::Vec3(_) => format!("trino_core::Vec3::new{v}"),
        Value::Color(_) => format!("trino_core::Color::rgba{v}"),
        Value::List(items) => {
            let items: Vec<String> = items.iter().map(|v| rust_value(v, depth + 1)).collect();
            if items.iter().map(String::len).sum::<usize>() < 60 {
                format!("[{}]", items.join(", "))
            } else {
                let inner = items
                    .iter()
                    .fold(String::new(), |o, i| format!("{o}{pad}    {i},\n"));
                format!("[\n{inner}{pad}]")
            }
        }
        Value::Struct(name, fields) => {
            let inner = fields.iter().fold(String::new(), |o, (n, v)| {
                format!("{o}{pad}    {n}: {},\n", rust_value(v, depth + 1))
            });
            format!("{name} {{\n{inner}{pad}}}")
        }
    }
}

/// A piece of the file and where it starts.
#[derive(Clone, Debug)]
struct Node {
    at: usize,
    what: Syntax,
}

#[derive(Clone, Debug)]
enum Syntax {
    Word(String),
    Number(String),
    Text(String),
    /// `[..]`
    List(Vec<Node>),
    /// `Name(a, b)` or `(a, b)`
    Tuple(Option<String>, Vec<Node>),
    /// `Name(a: 1)` or `(a: 1)`
    Fields(Option<String>, Vec<Field>),
}

#[derive(Clone, Debug)]
struct Field {
    name: String,
    at: usize,
    value: Node,
}

impl Syntax {
    fn kind(&self) -> String {
        match self {
            Syntax::Word(w) => format!("`{w}`"),
            Syntax::Number(n) => format!("the number {n}"),
            Syntax::Text(_) => "a text".into(),
            Syntax::List(_) => "a list".into(),
            Syntax::Tuple(_, v) => format!("({} values)", v.len()),
            Syntax::Fields(..) => "a table of fields".into(),
        }
    }
}

fn problem(text: &str, at: usize, message: impl Into<String>) -> Problem {
    let before = &text[..at];
    let start = before.rfind('\n').map_or(0, |i| i + 1);
    Problem {
        line: before.matches('\n').count() + 1,
        column: before[start..].chars().count() + 1,
        message: message.into(),
    }
}

struct Parser<'a> {
    text: &'a str,
    at: usize,
}

type Parsed<T> = Result<T, Problem>;

impl Parser<'_> {
    fn fail<T>(&self, at: usize, message: impl Into<String>) -> Parsed<T> {
        Err(problem(self.text, at, message))
    }

    fn peek(&self) -> Option<char> {
        self.text[self.at..].chars().next()
    }

    /// Skip spaces and `//` comments.
    fn space(&mut self) -> Parsed<()> {
        loop {
            let rest = &self.text[self.at..];
            let trimmed = rest.trim_start_matches([' ', '\t', '\r', '\n']);
            self.at += rest.len() - trimmed.len();
            if trimmed.starts_with("//") {
                self.at += trimmed.find('\n').unwrap_or(trimmed.len());
            } else if trimmed.starts_with("/*") {
                return self.fail(self.at, "comments here start with `//`");
            } else {
                return Ok(());
            }
        }
    }

    fn eat(&mut self, c: char) -> Parsed<bool> {
        self.space()?;
        let there = self.peek() == Some(c);
        if there {
            self.at += c.len_utf8();
        }
        Ok(there)
    }

    fn found(&self) -> String {
        self.peek()
            .map_or("the end of the file".into(), |c| format!("`{c}`"))
    }

    fn word(&mut self) -> Option<String> {
        let rest = &self.text[self.at..];
        if !rest.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
            return None;
        }
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        self.at += end;
        Some(rest[..end].to_string())
    }

    fn document(&mut self) -> Parsed<Node> {
        let root = self.node(0)?;
        self.space()?;
        if self.at < self.text.len() {
            return self.fail(self.at, format!("{} after the file's end", self.found()));
        }
        Ok(root)
    }

    fn node(&mut self, depth: usize) -> Parsed<Node> {
        self.space()?;
        let at = self.at;
        if depth > MAX_DEPTH {
            return self.fail(at, "nested too deep");
        }
        let what = match self.peek() {
            Some('(') => self.group(None, depth)?,
            Some('[') => {
                self.at += 1;
                let mut items = Vec::new();
                while !self.eat(']')? {
                    items.push(self.node(depth + 1)?);
                    self.comma(']')?;
                }
                Syntax::List(items)
            }
            Some('"') => self.string()?,
            Some(c) if c.is_ascii_digit() || matches!(c, '-' | '+' | '.') => {
                let rest = &self.text[at..];
                let end = rest
                    .find(|c: char| {
                        !(c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '.' | '_'))
                    })
                    .unwrap_or(rest.len());
                self.at += end;
                Syntax::Number(rest[..end].replace('_', ""))
            }
            _ => match self.word() {
                Some(w) => {
                    self.space()?;
                    if self.peek() == Some('(') {
                        self.group(Some(w), depth)?
                    } else {
                        Syntax::Word(w)
                    }
                }
                None => return self.fail(at, format!("expected a value, found {}", self.found())),
            },
        };
        Ok(Node { at, what })
    }

    /// `,`, or nothing before `close`.
    fn comma(&mut self, close: char) -> Parsed<()> {
        if self.eat(',')? || self.peek() == Some(close) {
            return Ok(());
        }
        self.fail(
            self.at,
            format!("expected `,` or `{close}`, found {}", self.found()),
        )
    }

    /// `( .. )`, with `name: value` entries or plain ones.
    fn group(&mut self, name: Option<String>, depth: usize) -> Parsed<Syntax> {
        self.at += 1;
        self.space()?;
        let start = self.at;
        let named = self.word().is_some() && self.eat(':')?;
        self.at = start;
        if !named {
            let mut items = Vec::new();
            while !self.eat(')')? {
                items.push(self.node(depth + 1)?);
                self.comma(')')?;
            }
            return Ok(Syntax::Tuple(name, items));
        }
        let mut fields = Vec::new();
        while !self.eat(')')? {
            let at = self.at;
            let Some(name) = self.word() else {
                return self.fail(at, format!("expected a field, found {}", self.found()));
            };
            if !self.eat(':')? {
                return self.fail(
                    self.at,
                    format!("expected `:` after `{name}`, found {}", self.found()),
                );
            }
            let value = self.node(depth + 1)?;
            fields.push(Field { name, at, value });
            self.comma(')')?;
        }
        Ok(Syntax::Fields(name, fields))
    }

    fn string(&mut self) -> Parsed<Syntax> {
        let start = self.at;
        self.at += 1;
        let mut out = String::new();
        loop {
            let at = self.at;
            let Some(c) = self.peek() else {
                return self.fail(start, "this text has no closing `\"`");
            };
            self.at += c.len_utf8();
            match c {
                '"' => return Ok(Syntax::Text(out)),
                '\n' => return self.fail(start, "a text ends on its line: write `\\n`"),
                '\\' => {
                    let e = self.peek();
                    self.at += e.map_or(0, char::len_utf8);
                    out.push(match e {
                        Some('n') => '\n',
                        Some('t') => '\t',
                        Some(c @ ('"' | '\\' | '\'')) => c,
                        _ => {
                            return self
                                .fail(at, "an escape here is one of `\\n` `\\t` `\\\"` `\\\\`");
                        }
                    });
                }
                c => out.push(c),
            }
        }
    }
}

struct Checker<'a> {
    text: &'a str,
    problems: Vec<Problem>,
    types: Vec<TypeDef>,
}

impl Checker<'_> {
    fn say(&mut self, at: usize, message: impl Into<String>) {
        self.problems.push(problem(self.text, at, message));
    }

    /// The fields of an unnamed `( .. )`, with doubles reported.
    fn named<'n>(&mut self, node: &'n Node, what: &str) -> Option<&'n [Field]> {
        let fields = match &node.what {
            Syntax::Fields(None, f) => f.as_slice(),
            Syntax::Tuple(None, v) if v.is_empty() => &[],
            other => {
                let kind = other.kind();
                self.say(node.at, format!("{what} is `(name: ..)`, not {kind}"));
                return None;
            }
        };
        self.doubles(fields);
        Some(fields)
    }

    fn doubles(&mut self, fields: &[Field]) {
        let mut seen = BTreeSet::new();
        for f in fields {
            if !seen.insert(&f.name) {
                self.say(f.at, format!("`{}` is here twice", f.name));
            }
        }
    }

    fn file(&mut self, root: &Node) -> Option<TuningDef> {
        let fields = self.named(root, "a tuning file")?;
        for f in fields {
            if !matches!(f.name.as_str(), "version" | "types" | "tables") {
                self.say(
                    f.at,
                    format!("unknown field `{}` (version, types, tables)", f.name),
                );
            }
        }
        let mut get = |name: &str| {
            let found = fields.iter().find(|f| f.name == name).map(|f| &f.value);
            if found.is_none() {
                self.say(root.at, format!("missing field `{name}`"));
            }
            found
        };
        let (version, types, tables) = (get("version"), get("types"), get("tables"));
        let version = version.and_then(|n| match &n.what {
            Syntax::Number(v) if v.parse::<u32>().is_ok_and(|v| v > 0) => v.parse().ok(),
            _ => {
                self.say(n.at, "`version` is a whole number from 1");
                None
            }
        });
        if let Some(types) = types {
            self.types(types);
        }
        let (version, tables) = (version?, tables?);
        // Values can't be told right from wrong by types that are wrong.
        if !self.problems.is_empty() {
            return None;
        }
        let list = self.named(tables, "`tables`")?;
        if list.is_empty() {
            self.say(tables.at, "no table");
        }
        let mut out = Vec::new();
        for f in list {
            if let Err(e) = field_name(&f.name) {
                self.say(f.at, e);
            }
            let ty = match &f.value.what {
                Syntax::Fields(Some(name), _) => name.clone(),
                other => {
                    let kind = other.kind();
                    self.say(
                        f.value.at,
                        format!("a table is `Type(field: ..)`, not {kind}"),
                    );
                    continue;
                }
            };
            if !self.types.iter().any(|t| t.name == ty) {
                let known = self.known();
                self.say(
                    f.value.at,
                    format!("unknown type `{ty}` (`types` has: {known})"),
                );
                continue;
            }
            if let Some(v) = self.value(&f.value, &Type::Struct(ty), &f.name) {
                out.push((f.name.clone(), v));
            }
        }
        Some(TuningDef {
            version,
            types: self.types.clone(),
            tables: out,
        })
    }

    fn known(&self) -> String {
        let names: Vec<&str> = self.types.iter().map(|t| t.name.as_str()).collect();
        names.join(", ")
    }

    fn types(&mut self, node: &Node) {
        let Some(list) = self.named(node, "`types`") else {
            return;
        };
        let names: Vec<&str> = list.iter().map(|f| f.name.as_str()).collect();
        for t in list {
            if let Err(e) = type_name(&t.name) {
                self.say(t.at, format!("`{}` {e}", t.name));
            }
            let Some(fields) = self.named(&t.value, &format!("the type `{}`", t.name)) else {
                continue;
            };
            if fields.is_empty() {
                self.say(t.at, format!("`{}` has no field", t.name));
            }
            let mut def = TypeDef {
                name: t.name.clone(),
                fields: Vec::new(),
            };
            for f in fields {
                if let Err(e) = field_name(&f.name) {
                    self.say(f.at, e);
                }
                if let Some(ty) = self.field_type(&f.value, &names) {
                    def.fields.push((f.name.clone(), ty));
                }
            }
            self.types.push(def);
        }
        for t in list {
            if self.reaches(&t.name, &t.name, &mut BTreeSet::new()) {
                self.say(t.at, format!("`{}` contains itself", t.name));
            }
        }
    }

    fn field_type(&mut self, node: &Node, names: &[&str]) -> Option<Type> {
        match &node.what {
            Syntax::Word(w) => match w.as_str() {
                "Bool" => return Some(Type::Bool),
                "I32" => return Some(Type::I32),
                "F32" => return Some(Type::F32),
                "Text" => return Some(Type::Text),
                "Vec2" => return Some(Type::Vec2),
                "Vec3" => return Some(Type::Vec3),
                "Color" => return Some(Type::Color),
                w if names.contains(&w) => return Some(Type::Struct(w.to_string())),
                _ => {}
            },
            Syntax::Tuple(Some(l), args) if l == "List" => {
                if let [of, count] = args.as_slice() {
                    let of = self.field_type(of, names)?;
                    if let Syntax::Number(n) = &count.what
                        && let Ok(n) = n.parse::<usize>()
                        && (1..=MAX_LIST).contains(&n)
                    {
                        return Some(Type::List(Box::new(of), n));
                    }
                    self.say(count.at, format!("a list's count is 1 to {MAX_LIST}"));
                    return None;
                }
            }
            _ => {}
        }
        let kind = node.what.kind();
        self.say(
            node.at,
            format!(
                "{kind} is not a type (Bool, I32, F32, Text, Vec2, Vec3, Color, \
                 List(<type>, <count>){})",
                names.iter().fold(String::new(), |o, n| format!("{o}, {n}"))
            ),
        );
        None
    }

    fn reaches(&self, from: &str, to: &str, seen: &mut BTreeSet<String>) -> bool {
        let Some(t) = self.types.iter().find(|t| t.name == from) else {
            return false;
        };
        t.fields.iter().any(|(_, ty)| {
            let mut ty = ty;
            while let Type::List(of, _) = ty {
                ty = of;
            }
            matches!(ty, Type::Struct(n)
                if n == to || (seen.insert(n.clone()) && self.reaches(n, to, seen)))
        })
    }

    /// `node` as a `ty`; `path` names it in messages.
    fn value(&mut self, node: &Node, ty: &Type, path: &str) -> Option<Value> {
        let value = match (ty, &node.what) {
            (Type::Bool, Syntax::Word(w)) if w == "true" || w == "false" => {
                Some(Value::Bool(w == "true"))
            }
            (Type::I32, Syntax::Number(n)) => n.parse().ok().map(Value::I32),
            (Type::F32, Syntax::Number(n)) => float(n).map(Value::F32),
            (Type::Text, Syntax::Text(s)) => Some(Value::Text(s.clone())),
            (Type::Vec2, Syntax::Tuple(None, v)) => numbers(v, float).map(Value::Vec2),
            (Type::Vec3, Syntax::Tuple(None, v)) => numbers(v, float).map(Value::Vec3),
            (Type::Color, Syntax::Tuple(None, v)) => {
                let byte = |n: &str| n.parse::<u8>().ok();
                numbers(v, byte)
                    .or_else(|| numbers(v, byte).map(|[r, g, b]| [r, g, b, 255]))
                    .map(Value::Color)
            }
            (Type::List(of, n), Syntax::List(items)) => {
                if items.len() != *n {
                    self.say(
                        node.at,
                        format!("`{path}` has {} values and its type says {n}", items.len()),
                    );
                    return None;
                }
                let items: Vec<Option<Value>> = items
                    .iter()
                    .enumerate()
                    .map(|(i, v)| self.value(v, of, &format!("{path}[{i}]")))
                    .collect();
                return items
                    .into_iter()
                    .collect::<Option<Vec<_>>>()
                    .map(Value::List);
            }
            (Type::Struct(name), Syntax::Fields(said, fields))
                if said.as_ref().is_none_or(|s| s == name) =>
            {
                return self.table(node, name, fields, path);
            }
            _ => None,
        };
        if value.is_none() {
            let (kind, hint) = (node.what.kind(), hint(ty));
            self.say(node.at, format!("`{path}` is {ty}{hint}, not {kind}"));
        }
        value
    }

    fn table(&mut self, node: &Node, name: &str, given: &[Field], path: &str) -> Option<Value> {
        self.doubles(given);
        let fields = self.types.iter().find(|t| t.name == name)?.fields.clone();
        let has: Vec<&str> = fields.iter().map(|(n, _)| n.as_str()).collect();
        for f in given {
            if !has.contains(&f.name.as_str()) {
                self.say(
                    f.at,
                    format!(
                        "unknown field `{}` in `{path}` (`{name}` has: {})",
                        f.name,
                        has.join(", ")
                    ),
                );
            }
        }
        let mut out = Vec::new();
        for (field, ty) in &fields {
            match given.iter().find(|f| f.name == *field) {
                Some(f) => {
                    if let Some(v) = self.value(&f.value, ty, &format!("{path}.{field}")) {
                        out.push((field.clone(), v));
                    }
                }
                None => self.say(
                    node.at,
                    format!("missing field `{field}` in `{path}` (`{name}` says {field}: {ty})"),
                ),
            }
        }
        (out.len() == fields.len()).then(|| Value::Struct(name.to_string(), out))
    }
}

fn hint(ty: &Type) -> &'static str {
    match ty {
        Type::Bool => " (true or false)",
        Type::I32 => " (a whole number of 32 bits)",
        Type::F32 => " (a number an f32 can hold)",
        Type::Vec2 => " (x, y)",
        Type::Vec3 => " (x, y, z)",
        Type::Color => " (r, g, b) or (r, g, b, a), each 0 to 255",
        _ => "",
    }
}

/// Finite as an f32 (`1e99` is not), and 0 only where the file says 0 (`1e-60`
/// doesn't).
fn float(n: &str) -> Option<f32> {
    let digits = n.split(['e', 'E']).next().unwrap_or_default();
    let zero = !digits.contains(|c: char| matches!(c, '1'..='9'));
    let v = n.parse::<f32>().ok()?;
    (v.is_finite() && (v != 0.0 || zero)).then_some(v)
}

fn numbers<T, const N: usize>(items: &[Node], one: impl Fn(&str) -> Option<T>) -> Option<[T; N]> {
    let read: Option<Vec<T>> = items
        .iter()
        .map(|n| match &n.what {
            Syntax::Number(n) => one(n),
            _ => None,
        })
        .collect();
    read?.try_into().ok()
}
