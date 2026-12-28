//! What a level lists as its parts when its text is no scene, for a mistake in
//! it (issue #337). They are in it still: what goes through the scenes of a
//! project takes them for scenes of their own if nobody says so, with references
//! that lead nowhere.

/// The names in a text's `parts: [ .. ]`.
#[derive(Debug, PartialEq)]
pub(crate) enum Listed {
    /// Its list has no mistake in it, or it has no list.
    Names(Vec<String>),
    /// The mistake is in the list, or hides it. Each of these may be a name.
    Maybe(Vec<String>),
}

const KEY: &str = "parts";

impl Listed {
    /// Of a `text` that is no scene.
    pub fn of(text: &str) -> Listed {
        let mut rest = Tokens(text);
        let mut open = 0;
        while let Some(token) = rest.next() {
            match token {
                // (A field of the scene itself, which one bracket is around.)
                Token::Word(KEY) if open <= 1 => {
                    let names = list(Tokens(rest.0)).map(Listed::Names);
                    return names.unwrap_or_else(|| Listed::Maybe(any(&bare(rest.0))));
                }
                Token::Mark('(' | '[' | '{') => open += 1,
                Token::Mark(')' | ']' | '}') => open -= 1,
                _ => {}
            }
        }
        // Each string, comment and bracket has its end: the text is what it
        // looks like, and none of them hides a list.
        if open == 0 && rest.0.is_empty() {
            return Listed::Names(Vec::new());
        }
        // (A quote too few before the key puts it in a string.)
        let text = bare(text);
        let key = |at: &usize| {
            let after = text[at + KEY.len()..].trim_start();
            !text[..*at].ends_with(word) && after.starts_with([':', '['])
        };
        match text.match_indices(KEY).map(|(at, _)| at).find(key) {
            Some(at) => Listed::Maybe(any(&text[at + KEY.len()..])),
            None => Listed::Names(Vec::new()),
        }
    }
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// What is after the key. `None` when it is no list of names; a comma too few
/// or too many is no reason for that.
fn list(mut rest: Tokens) -> Option<Vec<String>> {
    for mark in [':', '['] {
        if rest.next()? != Token::Mark(mark) {
            return None;
        }
    }
    let mut names = Vec::new();
    loop {
        match rest.next()? {
            Token::Text(name) => names.push(name.to_string()),
            Token::Mark(',') => {}
            Token::Mark(']') => return Some(names),
            _ => return None,
        }
    }
}

/// What stands between two marks in `text`, up to the entities, with the quotes
/// for marks and without them: one that is missing puts all the others out of
/// step.
fn any(text: &str) -> Vec<String> {
    let list = &text[..text.find("entities").unwrap_or(text.len())];
    let mut names = Vec::new();
    for text in [list.to_string(), list.replace('"', "")] {
        let between = text.split(['"', ',', ':', '[', ']', '(', ')', '\n']);
        names.extend(between.map(|name| name.trim().to_string()));
    }
    names.sort();
    names.dedup();
    names
}

/// `text` without what looks like a comment, in a string too: which quotes are
/// a string's is what nobody knows.
fn bare(mut text: &str) -> String {
    let mut out = String::new();
    while let Some((before, rest)) = text.split_once('/') {
        out += before;
        text = if let Some(line) = rest.strip_prefix('/') {
            line.find('\n').map_or("", |end| &line[end..])
        } else if let Some(comment) = rest.strip_prefix('*') {
            // (One that has no end: what is in it may be the list.)
            after_comment(comment).unwrap_or(comment)
        } else {
            out.push('/');
            rest
        };
    }
    out + text
}

/// What is after the `*/` of a comment, whose own comments have theirs.
fn after_comment(mut rest: &str) -> Option<&str> {
    let mut open = 1;
    while open > 0 {
        let (inside, after) = rest.split_once("*/")?;
        open += inside.matches("/*").count();
        open -= 1;
        rest = after;
    }
    Some(rest)
}

/// The marks of a raw string (`r##"..."##`) that `rest` starts with, and what is
/// after its first quote.
fn raw(rest: &str) -> Option<(&str, &str)> {
    let rest = rest.strip_prefix('r')?;
    let (marks, text) = rest.split_at(rest.find(|c| c != '#')?);
    Some((marks, text.strip_prefix('"')?))
}

#[derive(Debug, PartialEq)]
enum Token<'a> {
    /// A name, a number.
    Word(&'a str),
    /// What a string has between its quotes, as it is written.
    Text(&'a str),
    Mark(char),
}

/// The text of a RON file that is still to come, without its comments. A string
/// or a comment with no end is the end of it, and stays there.
struct Tokens<'a>(&'a str);

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        let mut rest = self.0.trim_start();
        loop {
            let after = if let Some(line) = rest.strip_prefix("//") {
                line.find('\n').map_or("", |end| &line[end..])
            } else if let Some(comment) = rest.strip_prefix("/*") {
                after_comment(comment)?
            } else {
                break;
            };
            rest = after.trim_start();
        }
        let Some(first) = rest.chars().next() else {
            self.0 = "";
            return None;
        };
        let (token, len) = if let Some((marks, text)) = raw(rest) {
            let end = text.find(&format!("\"{marks}"))?;
            (Token::Text(&text[..end]), end + 3 + 2 * marks.len())
        } else if first == '"' {
            let mut escaped = false;
            let ends = |c: char| {
                let ends = c == '"' && !escaped;
                escaped = c == '\\' && !escaped;
                ends
            };
            let end = rest[1..].find(ends)?;
            (Token::Text(&rest[1..=end]), end + 2)
        } else if word(first) {
            let end = rest.find(|c| !word(c)).unwrap_or(rest.len());
            (Token::Word(&rest[..end]), end)
        } else {
            (Token::Mark(first), first.len_utf8())
        };
        self.0 = &rest[len..];
        Some(token)
    }
}
