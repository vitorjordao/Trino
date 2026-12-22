//! JSON as the export writes it (§3.1): a strict parser that keeps what the
//! canonical form needs to be checked, and the canonical writer.
//!
//! Two things differ from a general JSON library, both on purpose:
//!
//! - **A number keeps its text.** The exporter writes floats with C#'s
//!   round-trip format, which is not always the shortest decimal
//!   (`0.258819073`), keeps `-0` and uses `1E-05`. Reading one into an `f64`
//!   and writing it back would change bytes that are right. The value is
//!   parsed on demand (`as_f32`, `as_f64`, `as_i64`, `as_u64`).
//! - **An object keeps its members in file order**, duplicates included, so
//!   the validator can say "keys not sorted" and "key twice".

use std::fmt;

/// The deepest nesting the parser follows. The format's own depth is under
/// 40 (a field dump of nested structs and arrays); the limit keeps a damaged
/// file from overflowing the stack.
pub const MAX_DEPTH: usize = 256;

/// A JSON value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    /// A number, as its text in the file.
    Num(String),
    Str(String),
    Arr(Vec<Value>),
    /// The members in file order.
    Obj(Vec<(String, Value)>),
}

/// Where and why a text is not JSON.
#[derive(Clone, Debug, PartialEq)]
pub struct ParseError {
    /// 1-based.
    pub line: usize,
    /// 1-based, in bytes.
    pub column: usize,
    pub message: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "line {}, column {}: {}",
            self.line, self.column, self.message
        )
    }
}

static NULL: Value = Value::Null;

impl Value {
    /// The member `key` of an object.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(members) => members.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// The member `key`, or `null` when it is absent or `self` is no object.
    pub fn at(&self, key: &str) -> &Value {
        self.get(key).unwrap_or(&NULL)
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_arr(&self) -> Option<&[Value]> {
        match self {
            Value::Arr(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_obj(&self) -> Option<&[(String, Value)]> {
        match self {
            Value::Obj(members) => Some(members),
            _ => None,
        }
    }

    /// The elements of an array member, empty when it is absent.
    pub fn arr(&self, key: &str) -> &[Value] {
        self.at(key).as_arr().unwrap_or(&[])
    }

    /// A string member.
    pub fn str(&self, key: &str) -> Option<&str> {
        self.at(key).as_str()
    }

    /// A number, or one of the three strings the format writes for a
    /// non-finite float (`"NaN"`, `"Infinity"`, `"-Infinity"`).
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Num(text) => text.parse().ok(),
            Value::Str(s) => match s.as_str() {
                "NaN" => Some(f64::NAN),
                "Infinity" => Some(f64::INFINITY),
                "-Infinity" => Some(f64::NEG_INFINITY),
                _ => None,
            },
            _ => None,
        }
    }

    /// The same as an `f32`, rounded once from the decimal text.
    pub fn as_f32(&self) -> Option<f32> {
        match self {
            Value::Num(text) => text.parse().ok(),
            _ => self.as_f64().map(|v| v as f32),
        }
    }

    /// An integer written without a fraction or an exponent.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Num(text) => text.parse().ok(),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Num(text) => text.parse().ok(),
            _ => None,
        }
    }

    /// An array of numbers as `f64`s (a `vec3`, a `quat`, a `mat34`).
    pub fn floats(&self) -> Option<Vec<f64>> {
        self.as_arr()?.iter().map(Value::as_f64).collect()
    }

    /// A short name of the value's type, for messages.
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool(_) => "a boolean",
            Value::Num(_) => "a number",
            Value::Str(_) => "a string",
            Value::Arr(_) => "an array",
            Value::Obj(_) => "an object",
        }
    }

    fn is_container(&self) -> bool {
        matches!(self, Value::Arr(_) | Value::Obj(_))
    }
}

/// Parses one JSON value that fills the whole text.
pub fn parse(text: &str) -> Result<Value, ParseError> {
    let mut p = Parser {
        bytes: text.as_bytes(),
        text,
        at: 0,
    };
    p.space();
    let value = p.value(0)?;
    p.space();
    if p.at != p.bytes.len() {
        return Err(p.error("text after the value"));
    }
    Ok(value)
}

struct Parser<'a> {
    bytes: &'a [u8],
    text: &'a str,
    at: usize,
}

impl Parser<'_> {
    fn error(&self, message: &str) -> ParseError {
        let before = &self.bytes[..self.at.min(self.bytes.len())];
        let line = before.iter().filter(|b| **b == b'\n').count() + 1;
        let column = before.iter().rev().take_while(|b| **b != b'\n').count() + 1;
        ParseError {
            line,
            column,
            message: message.to_string(),
        }
    }

    fn space(&mut self) {
        while let Some(b' ' | b'\n' | b'\r' | b'\t') = self.bytes.get(self.at) {
            self.at += 1;
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value, ParseError> {
        if depth > MAX_DEPTH {
            return Err(self.error("nested too deep"));
        }
        match self.bytes.get(self.at) {
            None => Err(self.error("the text ends where a value should be")),
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => self.string().map(Value::Str),
            Some(b't') => self.word("true", Value::Bool(true)),
            Some(b'f') => self.word("false", Value::Bool(false)),
            Some(b'n') => self.word("null", Value::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => Err(self.error("not a value")),
        }
    }

    fn word(&mut self, word: &str, value: Value) -> Result<Value, ParseError> {
        if self.bytes[self.at..].starts_with(word.as_bytes()) {
            self.at += word.len();
            Ok(value)
        } else {
            Err(self.error("not a value"))
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.at;
        while let Some(b'0'..=b'9') = self.bytes.get(self.at) {
            self.at += 1;
        }
        self.at - start
    }

    fn number(&mut self) -> Result<Value, ParseError> {
        let start = self.at;
        if self.bytes.get(self.at) == Some(&b'-') {
            self.at += 1;
        }
        let int_start = self.at;
        let int_digits = self.digits();
        if int_digits == 0 {
            return Err(self.error("a number needs a digit"));
        }
        if int_digits > 1 && self.bytes[int_start] == b'0' {
            self.at = start;
            return Err(self.error("a number with a leading zero"));
        }
        if self.bytes.get(self.at) == Some(&b'.') {
            self.at += 1;
            if self.digits() == 0 {
                return Err(self.error("a number needs a digit after the point"));
            }
        }
        if let Some(b'e' | b'E') = self.bytes.get(self.at) {
            self.at += 1;
            if let Some(b'+' | b'-') = self.bytes.get(self.at) {
                self.at += 1;
            }
            if self.digits() == 0 {
                return Err(self.error("a number needs a digit in its exponent"));
            }
        }
        let token = &self.text[start..self.at];
        // Every token of this grammar parses as a float; one too large to
        // hold becomes an infinity, which the format never writes as a number.
        match token.parse::<f64>() {
            Ok(v) if v.is_finite() => Ok(Value::Num(token.to_string())),
            _ => {
                self.at = start;
                Err(self.error("a number out of range"))
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, ParseError> {
        let Some(digits) = self.bytes.get(self.at..self.at + 4) else {
            return Err(self.error("a \\u escape needs four hex digits"));
        };
        let mut v = 0u32;
        for d in digits {
            let n = match d {
                b'0'..=b'9' => d - b'0',
                b'a'..=b'f' => d - b'a' + 10,
                b'A'..=b'F' => d - b'A' + 10,
                _ => return Err(self.error("a \\u escape needs four hex digits")),
            };
            v = v * 16 + n as u32;
        }
        self.at += 4;
        Ok(v)
    }

    fn string(&mut self) -> Result<String, ParseError> {
        // At the opening quote.
        self.at += 1;
        let mut out = String::new();
        loop {
            let run = self.at;
            while let Some(b) = self.bytes.get(self.at) {
                if *b == b'"' || *b == b'\\' || *b < 0x20 {
                    break;
                }
                self.at += 1;
            }
            // The run ends at an ASCII byte, so it is whole characters.
            out.push_str(&self.text[run..self.at]);
            match self.bytes.get(self.at) {
                None => return Err(self.error("the text ends inside a string")),
                Some(b'"') => {
                    self.at += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    self.at += 1;
                    let Some(escape) = self.bytes.get(self.at).copied() else {
                        return Err(self.error("the text ends inside a string"));
                    };
                    self.at += 1;
                    match escape {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let mut code = self.hex4()?;
                            if (0xD800..0xDC00).contains(&code) {
                                // A high surrogate needs its low one.
                                if self.bytes.get(self.at..self.at + 2) != Some(b"\\u") {
                                    return Err(self.error("half of a surrogate pair"));
                                }
                                self.at += 2;
                                let low = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&low) {
                                    return Err(self.error("half of a surrogate pair"));
                                }
                                code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                            }
                            match char::from_u32(code) {
                                Some(c) => out.push(c),
                                None => return Err(self.error("half of a surrogate pair")),
                            }
                        }
                        _ => {
                            self.at -= 1;
                            return Err(self.error("an unknown escape"));
                        }
                    }
                }
                Some(_) => return Err(self.error("a control character inside a string")),
            }
        }
    }

    fn array(&mut self, depth: usize) -> Result<Value, ParseError> {
        self.at += 1;
        let mut items = Vec::new();
        self.space();
        if self.bytes.get(self.at) == Some(&b']') {
            self.at += 1;
            return Ok(Value::Arr(items));
        }
        loop {
            self.space();
            items.push(self.value(depth + 1)?);
            self.space();
            match self.bytes.get(self.at) {
                Some(b',') => self.at += 1,
                Some(b']') => {
                    self.at += 1;
                    return Ok(Value::Arr(items));
                }
                _ => return Err(self.error("an array needs `,` or `]` here")),
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<Value, ParseError> {
        self.at += 1;
        let mut members = Vec::new();
        self.space();
        if self.bytes.get(self.at) == Some(&b'}') {
            self.at += 1;
            return Ok(Value::Obj(members));
        }
        loop {
            self.space();
            if self.bytes.get(self.at) != Some(&b'"') {
                return Err(self.error("an object needs a key here"));
            }
            let key = self.string()?;
            self.space();
            if self.bytes.get(self.at) != Some(&b':') {
                return Err(self.error("a key needs `:` after it"));
            }
            self.at += 1;
            self.space();
            let value = self.value(depth + 1)?;
            members.push((key, value));
            self.space();
            match self.bytes.get(self.at) {
                Some(b',') => self.at += 1,
                Some(b'}') => {
                    self.at += 1;
                    return Ok(Value::Obj(members));
                }
                _ => return Err(self.error("an object needs `,` or `}` here")),
            }
        }
    }
}

/// The canonical text of a value (§3.1): two spaces of indent, an object one
/// member per line with its keys sorted by code unit, an array on one line
/// unless it holds an object or an array, one `\n` at the end.
///
/// A file of the export is canonical when this gives back its bytes.
pub fn to_canonical(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, value, 0);
    out.push('\n');
    out
}

fn indent(out: &mut String, level: usize) {
    for _ in 0..level {
        out.push_str("  ");
    }
}

fn write_value(out: &mut String, value: &Value, level: usize) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Num(text) => out.push_str(text),
        Value::Str(s) => write_string(out, s),
        Value::Arr(items) if items.is_empty() => out.push_str("[]"),
        Value::Arr(items) if !items.iter().any(Value::is_container) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_value(out, item, level);
            }
            out.push(']');
        }
        Value::Arr(items) => {
            out.push_str("[\n");
            for (i, item) in items.iter().enumerate() {
                indent(out, level + 1);
                write_value(out, item, level + 1);
                if i + 1 < items.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            indent(out, level);
            out.push(']');
        }
        Value::Obj(members) if members.is_empty() => out.push_str("{}"),
        Value::Obj(members) => {
            let mut sorted: Vec<&(String, Value)> = members.iter().collect();
            // C#'s ordinal order is by UTF-16 code unit.
            sorted.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
            out.push_str("{\n");
            for (i, (key, member)) in sorted.iter().enumerate() {
                indent(out, level + 1);
                write_string(out, key);
                out.push_str(": ");
                write_value(out, member, level + 1);
                if i + 1 < sorted.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            indent(out, level);
            out.push('}');
        }
    }
}

fn write_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// True when a number token has the form the format writes (§3.1): an
/// integer, a decimal without a trailing zero, or `d[.d…]E±dd`, which is what
/// C#'s round-trip format gives. `1.0`, `0.50`, `1e5` and `12E+03` are not.
pub fn canonical_number(token: &str) -> bool {
    let body = token.strip_prefix('-').unwrap_or(token);
    let (mantissa, exponent) = match body.split_once('E') {
        Some((m, e)) => (m, Some(e)),
        None => (body, None),
    };
    let (int, fraction) = match mantissa.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (mantissa, None),
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(int) || (int.len() > 1 && int.starts_with('0')) {
        return false;
    }
    if fraction.is_some_and(|f| !digits(f) || f.ends_with('0')) {
        return false;
    }
    match exponent {
        None => true,
        Some(e) => match e.strip_prefix(['+', '-']) {
            Some(d) => digits(d) && d.len() >= 2 && int.len() == 1 && int != "0",
            None => false,
        },
    }
}

/// A value built in code, for reports: a string.
pub fn s(text: impl Into<String>) -> Value {
    Value::Str(text.into())
}

/// A value built in code: an unsigned integer.
pub fn n(v: u64) -> Value {
    Value::Num(v.to_string())
}

/// A value built in code: an object from `(key, value)` pairs.
pub fn obj<K: Into<String>>(members: impl IntoIterator<Item = (K, Value)>) -> Value {
    Value::Obj(members.into_iter().map(|(k, v)| (k.into(), v)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_canonical_text_comes_back_byte_for_byte() {
        let text = "{\n  \"a\": [0, 1.5, -0],\n  \"b\": {},\n  \"c\": [\n    [],\n    {\n      \"k\": \"v\"\n    }\n  ],\n  \"d\": \"caf\u{e9} \\\"x\\\"\\n\\u0001\",\n  \"e\": [],\n  \"f\": 1E-05,\n  \"g\": 0.258819073,\n  \"h\": null\n}\n";
        let value = parse(text).unwrap();
        assert_eq!(to_canonical(&value), text);
        assert_eq!(value.at("g").as_f32(), Some(0.258_819_07));
        assert_eq!(value.at("f").as_f64(), Some(1e-5));
        assert_eq!(
            value.arr("a")[2].as_f64().map(f64::to_bits),
            Some((-0.0f64).to_bits())
        );
    }

    #[test]
    fn the_writer_sorts_keys_and_keeps_number_text() {
        let value = parse("{\"b\":1.50,\"a\":[1,{\"z\":true}],\"A\":9000000000123}").unwrap();
        assert_eq!(
            to_canonical(&value),
            "{\n  \"A\": 9000000000123,\n  \"a\": [\n    1,\n    {\n      \"z\": true\n    }\n  ],\n  \"b\": 1.50\n}\n"
        );
        assert_eq!(value.at("A").as_i64(), Some(9_000_000_000_123));
    }

    #[test]
    fn members_stay_in_file_order_with_duplicates() {
        let value = parse("{\"b\": 1, \"a\": 2, \"b\": 3}").unwrap();
        let keys: Vec<&str> = value
            .as_obj()
            .unwrap()
            .iter()
            .map(|(k, _)| k.as_str())
            .collect();
        assert_eq!(keys, ["b", "a", "b"]);
    }

    #[test]
    fn non_finite_floats_are_strings() {
        let value = parse("[\"NaN\", \"Infinity\", \"-Infinity\", \"other\"]").unwrap();
        let items = value.as_arr().unwrap();
        assert!(items[0].as_f64().unwrap().is_nan());
        assert_eq!(items[1].as_f64(), Some(f64::INFINITY));
        assert_eq!(items[2].as_f32(), Some(f32::NEG_INFINITY));
        assert_eq!(items[3].as_f64(), None);
    }

    #[test]
    fn escapes_and_surrogate_pairs() {
        let value = parse("\"\\u00e9\\ud83d\\ude00\\/\\b\\f\"").unwrap();
        assert_eq!(value.as_str(), Some("\u{e9}\u{1f600}/\u{8}\u{c}"));
    }

    #[test]
    fn number_tokens_have_one_form() {
        for token in [
            "0",
            "-0",
            "7",
            "-12",
            "9000000000123",
            "0.5",
            "-0.258819073",
            "1.23456789012345",
            "1E-05",
            "-8.271806E-25",
            "1.5E+10",
            "4.235251E-08",
            "1E+100",
        ] {
            assert!(canonical_number(token), "{token}");
        }
        for token in [
            "1.0", "0.50", "1e5", "1E5", "1E+5", "12E+03", "0E+00", "0.5E-01", "1.50E+10", "01",
            "+1", "1.", ".5", "", "-", "1E", "1.5E+", "NaN",
        ] {
            assert!(!canonical_number(token), "{token}");
        }
    }

    #[test]
    fn what_is_not_json_says_where() {
        for (text, line, column) in [
            ("", 1, 1),
            ("{\"a\": 1,}", 1, 9),
            ("[1 2]", 1, 4),
            ("01", 1, 1),
            ("1.", 1, 3),
            ("-", 1, 2),
            ("1e", 1, 3),
            ("1e999", 1, 1),
            ("\"a\nb\"", 1, 3),
            ("\"\\x\"", 1, 3),
            ("\"\\ud800\"", 1, 8),
            ("{\n  \"a\": tru\n}", 2, 8),
            ("[1] 2", 1, 5),
            ("nul", 1, 1),
            ("{\"a\" 1}", 1, 6),
            ("{1: 2}", 1, 2),
            ("\"abc", 1, 5),
        ] {
            let e = parse(text).unwrap_err();
            assert_eq!((e.line, e.column), (line, column), "{text:?}: {e}");
        }
    }

    #[test]
    fn deep_nesting_is_an_error_not_a_crash() {
        let deep = "[".repeat(100_000);
        assert!(parse(&deep).unwrap_err().message.contains("deep"));
        let ok = format!("{}{}", "[".repeat(200), "]".repeat(200));
        assert!(parse(&ok).is_ok());
    }
}
