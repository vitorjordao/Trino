//! Saving an edited file by changing only what was edited (issue #175).
//!
//! The editor holds a scene as data, not as text. Written out whole, a file
//! somebody typed loses its comments and its layout for one number that
//! moved. [`over`] compares the canonical text of the content before and
//! after, and writes in the file as it is on disk only what differs: a value,
//! a field it left out, an entity that came, went or moved. A comment stays
//! with the field or the list item it is about.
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
    /// Just past the bracket.
    inner: usize,
    items: Vec<Item>,
}

struct Item {
    /// The field name (or map key), if it has one.
    key: Option<String>,
    /// Where the item starts: at its key.
    start: usize,
    node: Node,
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

    /// Past what a file may have before its value: comments, and any number
    /// of `#![enable(implicit_some)]`.
    fn head(&mut self) -> Option<()> {
        self.skip()?;
        while self.text[self.at..].starts_with("#!") {
            self.at += self.text[self.at..].find(']')? + 1;
            self.skip()?;
        }
        Some(())
    }

    fn word(&mut self) -> &str {
        let from = self.at;
        // `r#None`: how `ron` writes a name that is a word of its own, as
        // the variant `None` of an enum.
        let b = &self.text.as_bytes()[from..];
        let raw = |c: &u8| c.is_ascii_alphabetic() || *c == b'_';
        if b.starts_with(b"r#") && b.get(2).is_some_and(raw) {
            self.at += 2;
        }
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
        let inner = self.at;
        let mut items = Vec::new();
        loop {
            self.skip()?;
            if self.peek()? == close {
                self.at += 1;
                break;
            }
            let from = self.at;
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
            items.push(Item {
                key,
                start: from,
                node: self.value(depth + 1)?,
            });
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
            group: Some(Group {
                name,
                open,
                inner,
                items,
            }),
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

/// The first field of a file, `name: word`, without reading the rest.
pub(crate) fn first_field(text: &str) -> Option<(String, String)> {
    let mut p = Parser { text, at: 0 };
    p.head()?;
    p.word();
    p.skip()?;
    if p.peek()? != b'(' {
        return None;
    }
    p.at += 1;
    p.skip()?;
    let key = p.field()?;
    p.skip()?;
    let value = p.word().to_string();
    p.skip()?;
    matches!(p.peek()?, b',' | b')').then_some((key, value))
}

fn parse(text: &str) -> Option<Node> {
    let mut p = Parser { text, at: 0 };
    p.head()?;
    let node = p.value(0)?;
    p.skip()?;
    (p.at == text.len()).then_some(node)
}

/// Each comment of `text` from `from` to `to`: where it is, and whether it
/// runs to the end of its line.
fn comments(text: &str, from: usize, to: usize) -> Vec<(usize, usize, bool)> {
    let mut p = Parser { text, at: from };
    let mut out = Vec::new();
    while p.at < to {
        let start = p.at;
        let rest = &text[start..to];
        if rest.starts_with("//") {
            p.at += rest.find('\n').unwrap_or(rest.len());
            out.push((start, p.at, true));
        } else if rest.starts_with("/*") {
            let mut depth = 0usize;
            while p.at < to {
                let here = &text.as_bytes()[p.at..to];
                if here.starts_with(b"/*") {
                    depth += 1;
                    p.at += 2;
                } else if here.starts_with(b"*/") {
                    depth -= 1;
                    p.at += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    p.at += 1;
                }
            }
            out.push((start, p.at, false));
        } else if !matches!(p.quoted(), Some(true)) {
            p.at = start + rest.chars().next().map_or(1, char::len_utf8);
        }
    }
    out
}

/// The comments of `old` that `new` no longer has.
pub fn lost_comments(old: &str, new: &str) -> Vec<String> {
    let all = |t: &str| -> Vec<String> {
        let found = comments(t, 0, t.len()).into_iter();
        found.map(|(a, b, _)| t[a..b].trim_end().into()).collect()
    };
    let mut kept = all(new);
    let mut lost = all(old);
    lost.retain(|c| match kept.iter().position(|k| k == c) {
        Some(i) => {
            kept.swap_remove(i);
            false
        }
        None => true,
    });
    lost
}

/// The first end of a line outside a block comment, in white space and
/// comments.
fn line_end(text: &str, from: usize, to: usize) -> Option<usize> {
    let blocks = comments(text, from, to);
    let inside = |i: usize| blocks.iter().any(|(a, b, line)| !line && *a < i && i < *b);
    let mut breaks = text[from..to].match_indices('\n').map(|(i, _)| from + i);
    let i = breaks.find(|i| !inside(*i))?;
    Some(i - usize::from(i > from && text.as_bytes()[i - 1] == b'\r'))
}

/// The white space the line of `at` starts with.
fn indent(text: &str, at: usize) -> &str {
    let line = &text[text[..at].rfind('\n').map_or(0, |i| i + 1)..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// What tells an item of a list from its neighbors: an entity's name, a
/// prop's key, an override's target.
fn id<'a>(text: &'a str, item: &Item) -> Option<&'a str> {
    let fields = &item.node.group.as_ref()?.items;
    let named = |k: &&str| fields.iter().find(|f| f.key.as_deref() == Some(*k));
    let f = ["name", "key", "target", "kind"].iter().find_map(named)?;
    Some(&text[f.node.start..f.node.end])
}

/// Are these two the same but for what [`id`] reads?
fn renamed(a: (&str, &Item), b: (&str, &Item)) -> bool {
    let (Some(from), Some(to)) = (id(a.0, a.1), id(b.0, b.1)) else {
        return false;
    };
    let (x, y) = (&a.1.node.group, &b.1.node.group);
    let (Some(x), Some(y)) = (x, y) else {
        return false;
    };
    let same = |p: &Item, q: &Item| {
        let (p1, q1) = (
            &a.0[p.node.start..p.node.end],
            &b.0[q.node.start..q.node.end],
        );
        p.key == q.key && (p1 == q1 || (p1 == from && q1 == to))
    };
    x.items.len() == y.items.len() && x.items.iter().zip(&y.items).all(|(p, q)| same(p, q))
}

/// For each item of the list `b`, the one of `a` it was. An item that is not
/// surely an old one is new: a comment lost is reported
/// ([`lost_comments`]), a comment over the wrong entity is not.
fn matches(a: (&str, &[Item]), b: (&str, &[Item])) -> Vec<Option<usize>> {
    let old = |i: usize| &a.0[a.1[i].start..a.1[i].node.end];
    let new = |j: usize| &b.0[b.1[j].start..b.1[j].node.end];
    let ids_a: Vec<_> = a.1.iter().map(|i| id(a.0, i)).collect();
    let ids_b: Vec<_> = b.1.iter().map(|i| id(b.0, i)).collect();
    let mut from = vec![None; b.1.len()];
    let mut used = vec![false; a.1.len()];
    let mut pass = |is: &dyn Fn(usize, usize) -> bool| {
        for (j, slot) in from.iter_mut().enumerate() {
            if slot.is_none() {
                *slot = (0..used.len()).find(|&i| !used[i] && is(i, j));
                if let Some(i) = *slot {
                    used[i] = true;
                }
            }
        }
    };
    let once: std::collections::BTreeSet<_> = ids_a.iter().collect();
    // (By name alone when it can tell them apart.)
    if ids_a != ids_b || ids_a.contains(&None) || once.len() < ids_a.len() {
        pass(&|i, j| i == j && old(i) == new(j));
        pass(&|i, j| old(i) == new(j));
    }
    pass(&|i, j| i == j && ids_a[i].is_some() && ids_a[i] == ids_b[j]);
    pass(&|i, j| ids_a[i].is_some() && ids_a[i] == ids_b[j]);
    if a.1.len() == b.1.len() {
        pass(&|i, j| {
            i == j
                && match (ids_a[i], ids_b[j]) {
                    (None, None) => true,
                    _ => renamed((a.0, &a.1[i]), (b.0, &b.1[j])),
                }
        });
    }
    from
}

/// One item of a group as it will be.
enum Write<'a> {
    /// The file's own, as it is.
    Keep(usize),
    /// The file's own, with what differs between the two; with no old value
    /// (the file writes a default out), the new one.
    Edit(usize, Option<&'a Item>, &'a Item),
    New(&'a Item),
}

/// An item of the file with what is around it: `lead` is the white space and
/// the comments before it, `end` is after its comma and the comments on the
/// rest of its line.
struct Piece {
    lead: usize,
    comma: Option<usize>,
    end: usize,
}

struct Splice<'a> {
    disk: &'a str,
    before: &'a str,
    after: &'a str,
    /// The file's line ending.
    eol: &'static str,
}

impl<'a> Splice<'a> {
    /// The new text of `n`, on a line indented by `to`.
    fn fresh(&self, n: &Node, to: &str) -> String {
        let from = indent(self.after, n.start);
        let mut out = String::new();
        for (i, line) in self.after[n.start..n.end].lines().enumerate() {
            if i > 0 {
                out.push_str(self.eol);
                out.push_str(to);
            }
            let inner = if i > 0 { line.strip_prefix(from) } else { None };
            out.push_str(inner.unwrap_or(line));
        }
        out
    }

    /// `d` of the file, which holds `a`, holding `b`.
    fn value(&self, d: &Node, a: &Node, b: &Node) -> String {
        if self.before[a.start..a.end] == self.after[b.start..b.end] {
            return self.disk[d.start..d.end].into();
        }
        if let (Some(dg), Some(ag), Some(bg)) = (&d.group, &a.group, &b.group)
            && [&ag.name, &bg.name] == [&dg.name; 2]
            && [ag.open, bg.open] == [dg.open; 2]
            && let Some(plan) = self.plan(dg, ag, bg)
        {
            return self.group(d, dg, &plan);
        }
        self.fresh(b, indent(self.disk, d.start))
    }

    /// `None` when the three don't line up.
    fn plan(&self, d: &Group, a: &'a Group, b: &'a Group) -> Option<Vec<Write<'a>>> {
        let keyed = |g: &Group| g.items.iter().all(|i| i.key.is_some());
        if d.open == b'[' {
            if d.items.len() != a.items.len() {
                return None;
            }
            let from = matches((self.before, &a.items), (self.after, &b.items));
            let write = |(j, i): (&'a Item, &Option<usize>)| match *i {
                Some(i) => Write::Edit(i, Some(&a.items[i]), j),
                None => Write::New(j),
            };
            return Some(b.items.iter().zip(&from).map(write).collect());
        }
        if !(keyed(d) && keyed(a) && keyed(b)) {
            let n = d.items.len();
            let edit = |i| Write::Edit(i, Some(&a.items[i]), &b.items[i]);
            return (a.items.len() == n && b.items.len() == n).then(|| (0..n).map(edit).collect());
        }
        fn find<'g>(g: &'g Group, key: &Option<String>) -> Option<&'g Item> {
            g.items.iter().find(|i| i.key == *key)
        }
        let mut plan: Vec<(&Option<String>, Write)> = Vec::new();
        for (i, item) in d.items.iter().enumerate() {
            let write = match (find(a, &item.key), find(b, &item.key)) {
                (old, Some(new)) => Write::Edit(i, old, new),
                (None, None) => Write::Keep(i),
                (Some(_), None) => continue,
            };
            plan.push((&item.key, write));
        }
        let text = |t: &'a str, i: &Item| &t[i.node.start..i.node.end];
        for (j, new) in b.items.iter().enumerate() {
            let old = find(a, &new.key).map(|i| text(self.before, i));
            if find(d, &new.key).is_some() || old == Some(text(self.after, new)) {
                continue;
            }
            // After the field it follows in the canonical order.
            let place = |k: &Item| plan.iter().position(|(key, _)| **key == k.key);
            let at = b.items[..j].iter().rev().find_map(place);
            plan.insert(at.map_or(0, |i| i + 1), (&new.key, Write::New(new)));
        }
        Some(plan.into_iter().map(|(_, w)| w).collect())
    }

    fn pieces(&self, d: &Node, g: &Group, first: usize) -> Vec<Piece> {
        let mut lead = first;
        let mut out: Vec<Piece> = Vec::new();
        for (i, item) in g.items.iter().enumerate() {
            let next = g.items.get(i + 1).map(|n| n.start);
            let limit = next.unwrap_or(d.end - 1);
            let mut p = Parser {
                text: self.disk,
                at: item.node.end,
            };
            let comma = (p.skip().is_some() && p.peek() == Some(b',')).then_some(p.at);
            let from = comma.map_or(item.node.end, |c| c + 1);
            let end = match line_end(self.disk, from, limit) {
                Some(end) => end,
                None if next.is_none() && !comments(self.disk, from, limit).is_empty() => limit,
                None => from,
            };
            out.push(Piece { lead, comma, end });
            lead = end;
        }
        out
    }

    /// The group `g` of the file, with its items as `plan` says.
    fn group(&self, d: &Node, g: &Group, plan: &[Write]) -> String {
        let (disk, close) = (self.disk, d.end - 1);
        // A comment on the line of the bracket is about the whole group.
        let first = g.items.first().map_or(close, |i| i.start);
        let head = line_end(disk, g.inner, first)
            .filter(|end| !comments(disk, g.inner, *end).is_empty())
            .unwrap_or(g.inner);
        let pieces = self.pieces(d, g, head);
        let tail = pieces.last().map_or(head, |p| p.end);

        let line = indent(disk, d.start);
        let own_line = pieces
            .iter()
            .zip(&g.items)
            .find(|(p, i)| disk[p.lead..i.start].contains('\n'));
        let to = match own_line {
            Some((_, i)) => indent(disk, i.start).to_string(),
            None => format!("{line}    "),
        };
        let new_line = format!("{}{to}", self.eol);
        let apart = own_line.is_some() || (g.items.is_empty() && disk[head..close].contains('\n'));
        // Where new text goes on: the lines after its first are indented so.
        let to = if apart { to.as_str() } else { line };
        let ends_in_comma = match pieces.last() {
            Some(p) => p.comma.is_some(),
            None => apart,
        };

        // A heading over an item that goes (comments with an empty line after
        // them) stays, over what comes next.
        let stays: Vec<usize> = plan
            .iter()
            .filter_map(|w| match w {
                Write::Keep(i) | Write::Edit(i, ..) => Some(*i),
                Write::New(_) => None,
            })
            .collect();
        let mut headings = vec![String::new(); pieces.len() + 1];
        for (i, p) in pieces.iter().enumerate() {
            if !stays.contains(&i) {
                let end = self.heading_end(p.lead, g.items[i].start);
                let over = (i + 1..pieces.len()).find(|n| stays.contains(n));
                headings[over.unwrap_or(pieces.len())] += &disk[p.lead..end];
            }
        }

        let mut out = disk[d.start..head].to_string();
        // Does what was written last end in a comment that takes the line?
        let line_comment = |a, b| comments(disk, a, b).last().is_some_and(|c| c.2);
        let mut open = line_comment(g.inner, head);
        for (n, w) in plan.iter().enumerate() {
            let last = n + 1 == plan.len();
            let lead = match w {
                Write::Keep(i) | Write::Edit(i, ..) => {
                    let lead = &disk[pieces[*i].lead..g.items[*i].start];
                    if lead.contains('\n') || (*i == 0) == (n == 0) {
                        format!("{}{lead}", headings[*i])
                    } else if apart {
                        format!("{}{new_line}{}", headings[*i], lead.trim_start())
                    } else if n == 0 {
                        lead.trim_start().into()
                    } else {
                        format!(" {}", lead.trim_start())
                    }
                }
                Write::New(_) if apart => new_line.clone(),
                Write::New(_) => if n == 0 { "" } else { " " }.into(),
            };
            if open && line_end(&lead, 0, lead.len()).is_none() {
                out.push_str(&new_line);
                out.push_str(lead.trim_start());
            } else {
                out.push_str(&lead);
            }
            let comma = !last || ends_in_comma;
            match w {
                Write::New(b) => {
                    out.push_str(&self.after[b.start..b.node.start]);
                    out.push_str(&self.fresh(&b.node, to));
                    if comma {
                        out.push(',');
                    }
                    open = false;
                }
                Write::Keep(i) | Write::Edit(i, ..) => {
                    let (item, p) = (&g.items[*i], &pieces[*i]);
                    let node = &item.node;
                    out.push_str(&disk[item.start..node.start]);
                    out.push_str(&match w {
                        Write::Edit(_, Some(a), b) => self.value(node, &a.node, &b.node),
                        Write::Edit(_, None, b) => self.fresh(&b.node, indent(disk, node.start)),
                        _ => disk[node.start..node.end].into(),
                    });
                    match p.comma {
                        Some(c) => {
                            out.push_str(&disk[node.end..c]);
                            if comma {
                                out.push(',');
                            }
                            out.push_str(&disk[c + 1..p.end]);
                        }
                        None => {
                            if comma {
                                out.push(',');
                            }
                            out.push_str(&disk[node.end..p.end]);
                        }
                    }
                    open = line_comment(node.end, p.end);
                }
            }
        }
        let rest = format!("{}{}", headings[pieces.len()], &disk[tail..close]);
        if open && line_end(&rest, 0, rest.len()).is_none() {
            out.push_str(self.eol);
            out.push_str(line);
        }
        out.push_str(&rest);
        out.push_str(&disk[close..d.end]);
        out
    }

    /// Where the comments before an item that are not about it end: at the
    /// last empty line.
    fn heading_end(&self, lead: usize, item: usize) -> usize {
        let mut end = lead;
        for (_, to, _) in comments(self.disk, lead, item) {
            let next = self.disk[to..item].trim_start();
            let gap = &self.disk[to..item - next.len()];
            if gap.matches('\n').count() > 1 {
                end = to;
            }
        }
        end
    }
}

/// `disk` with what differs between `before` and `after` (the canonical
/// texts of what `disk` holds, and of what it should hold) written in place.
/// `None` when a text is not read here.
pub(crate) fn over(disk: &str, before: &str, after: &str) -> Option<String> {
    let (d, a, b) = (parse(disk)?, parse(before)?, parse(after)?);
    let eol = match disk.find('\n') {
        Some(i) if disk[..i].ends_with('\r') => "\r\n",
        _ => "\n",
    };
    let s = Splice {
        disk,
        before,
        after,
        eol,
    };
    let body = s.value(&d, &a, &b);
    Some([&disk[..d.start], &body, &disk[d.end..]].concat())
}
