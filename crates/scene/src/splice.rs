//! Saving an edited file by changing only what was edited (issue #175).
//!
//! The editor holds a scene as data, not as text. Written out whole, a file
//! somebody typed loses its comments and its layout for one number that
//! moved. [`over`] compares the canonical text of the content before and
//! after, finds each value that differs in the file as it is on disk, and
//! replaces that value alone.
//!
//! It knows RON's brackets, strings and comments and nothing of the types:
//! the caller parses the result and takes it only when it is the content it
//! wants (`Scene::to_ron_over`, `Prefab::to_ron_over`).

/// Brackets nested deeper than this are not looked into.
const MAX_DEPTH: usize = 200;

/// A value in a text: where it is, and what it holds when it is a bracket.
struct Node {
    start: usize,
    end: usize,
    group: Option<Group>,
}

struct Group {
    /// `Some`, `F32`, `Box`; empty for a bare bracket.
    name: String,
    open: u8,
    /// Each value, with its field name (or map key) if it has one.
    items: Vec<(Option<String>, Node)>,
}

struct Parser<'a> {
    text: &'a str,
    at: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    /// Past white space and comments.
    fn skip(&mut self) -> Option<()> {
        loop {
            let rest = &self.text[self.at..];
            let trimmed = rest.trim_start();
            self.at += rest.len() - trimmed.len();
            if trimmed.starts_with("//") {
                self.at += trimmed.find('\n').unwrap_or(trimmed.len());
            } else if trimmed.starts_with("/*") {
                let mut depth = 0usize;
                loop {
                    let rest = &self.text.as_bytes()[self.at..];
                    if rest.starts_with(b"/*") {
                        depth += 1;
                        self.at += 2;
                    } else if rest.starts_with(b"*/") {
                        depth -= 1;
                        self.at += 2;
                        if depth == 0 {
                            break;
                        }
                    } else if rest.is_empty() {
                        return None;
                    } else {
                        self.at += 1;
                    }
                }
            } else {
                return Some(());
            }
        }
    }

    fn word(&mut self) -> &str {
        let from = self.at;
        while self
            .peek()
            .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'-' | b'.'))
        {
            self.at += 1;
        }
        &self.text[from..self.at]
    }

    /// Past a string, a raw string or a character; `false` when there is
    /// none here.
    fn quoted(&mut self) -> Option<bool> {
        let b = &self.text.as_bytes()[self.at..];
        let hashes = b.iter().skip(1).take_while(|c| **c == b'#').count();
        if b.first() == Some(&b'r') && b.get(1 + hashes) == Some(&b'"') {
            let close = format!("\"{}", "#".repeat(hashes));
            let body = self.at + hashes + 2;
            self.at = body + self.text[body..].find(&close)? + close.len();
            return Some(true);
        }
        let quote = match b.first() {
            Some(q @ (b'"' | b'\'')) => *q,
            _ => return Some(false),
        };
        let mut i = 1;
        while *b.get(i)? != quote {
            i += if b[i] == b'\\' { 2 } else { 1 };
        }
        self.at += i + 1;
        Some(true)
    }

    fn value(&mut self, depth: usize) -> Option<Node> {
        self.skip()?;
        let start = self.at;
        let leaf = |end| Node {
            start,
            end,
            group: None,
        };
        if depth > MAX_DEPTH {
            return None;
        }
        if self.quoted()? {
            return Some(leaf(self.at));
        }
        let name = self.word().to_string();
        let end = self.at;
        if !name.is_empty() {
            self.skip()?;
            if self.peek() != Some(b'(') {
                self.at = end;
                return Some(leaf(end));
            }
        }
        let open = self.peek()?;
        let close = match open {
            b'(' => b')',
            b'[' => b']',
            b'{' => b'}',
            _ => return None,
        };
        self.at += 1;
        let mut items = Vec::new();
        loop {
            self.skip()?;
            if self.peek()? == close {
                self.at += 1;
                break;
            }
            let key = match open {
                b'(' => self.field(),
                b'{' => {
                    let k = self.value(depth + 1)?;
                    self.skip()?;
                    if self.peek()? != b':' {
                        return None;
                    }
                    self.at += 1;
                    Some(self.text[k.start..k.end].to_string())
                }
                _ => None,
            };
            items.push((key, self.value(depth + 1)?));
            self.skip()?;
            match self.peek()? {
                b',' => self.at += 1,
                b if b == close => {}
                _ => return None,
            }
        }
        Some(Node {
            start,
            end: self.at,
            group: Some(Group { name, open, items }),
        })
    }

    /// `name:` before a value, passed; else nothing moves.
    fn field(&mut self) -> Option<String> {
        let from = self.at;
        let name = self.word().to_string();
        if !name.is_empty() && self.skip().is_some() && self.peek() == Some(b':') {
            self.at += 1;
            return Some(name);
        }
        self.at = from;
        None
    }
}

fn parse(text: &str) -> Option<Node> {
    let mut p = Parser { text, at: 0 };
    let node = p.value(0)?;
    p.skip()?;
    (p.at == text.len()).then_some(node)
}

#[derive(Clone)]
enum Step {
    Key(String),
    Index(usize),
}

impl Node {
    fn child(&self, step: &Step) -> Option<&Node> {
        let items = &self.group.as_ref()?.items;
        match step {
            Step::Key(k) => items.iter().find(|(n, _)| n.as_ref() == Some(k)),
            Step::Index(i) => items.get(*i).filter(|(n, _)| n.is_none()),
        }
        .map(|(_, n)| n)
    }

    fn at(&self, path: &[Step]) -> Option<&Node> {
        path.iter().try_fold(self, |n, s| n.child(s))
    }
}

/// The paths of the smallest values that differ between two texts.
fn differences(a: (&str, &Node), b: (&str, &Node), path: &mut Vec<Step>, out: &mut Vec<Vec<Step>>) {
    if let (Some(x), Some(y)) = (&a.1.group, &b.1.group)
        && x.name == y.name
        && x.open == y.open
        && x.items.len() == y.items.len()
        && x.items.iter().zip(&y.items).all(|(p, q)| p.0 == q.0)
    {
        for (i, ((key, p), (_, q))) in x.items.iter().zip(&y.items).enumerate() {
            path.push(key.clone().map_or(Step::Index(i), Step::Key));
            differences((a.0, p), (b.0, q), path, out);
            path.pop();
        }
    } else if a.0[a.1.start..a.1.end] != b.0[b.1.start..b.1.end] {
        out.push(path.clone());
    }
}

/// The white space the line of `at` starts with.
fn indent(text: &str, at: usize) -> &str {
    let line = &text[text[..at].rfind('\n').map_or(0, |i| i + 1)..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// `disk` with the values that differ between `before` and `after` (the
/// canonical texts of what `disk` holds, and of what it should hold) written
/// in place. A value `disk` leaves out (a default) takes the bracket around
/// it. `None` when that is the whole file, or a text is not read here.
pub(crate) fn over(disk: &str, before: &str, after: &str) -> Option<String> {
    let (d, a, b) = (parse(disk)?, parse(before)?, parse(after)?);
    let mut paths = Vec::new();
    differences((before, &a), (after, &b), &mut Vec::new(), &mut paths);
    let mut edits: Vec<(&Node, &Node)> = Vec::new();
    for path in paths {
        let (old, new) = (1..=path.len())
            .rev()
            .find_map(|n| Some((d.at(&path[..n])?, b.at(&path[..n])?)))?;
        edits.push((old, new));
    }
    // The outer one first: it holds the edits inside it.
    edits.sort_by_key(|(old, _)| (old.start, std::cmp::Reverse(old.end)));
    let mut out = String::with_capacity(disk.len());
    let mut done = 0;
    for (old, new) in edits {
        if old.start < done {
            continue;
        }
        out.push_str(&disk[done..old.start]);
        let (from, to) = (indent(after, new.start), indent(disk, old.start));
        for (i, line) in after[new.start..new.end].split('\n').enumerate() {
            if i > 0 {
                out.push('\n');
                out.push_str(to);
            }
            let inner = if i > 0 { line.strip_prefix(from) } else { None };
            out.push_str(inner.unwrap_or(line));
        }
        done = old.end;
    }
    out.push_str(&disk[done..]);
    Some(out)
}
