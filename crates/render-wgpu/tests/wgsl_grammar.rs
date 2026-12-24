//! WGSL's grammar gives the bitwise operators no precedence beside other
//! binary operators: `a | b << c` needs parentheses, and so do
//! `a & b != 0` and `a && b || c`. naga (every native backend, WebGL2 and
//! Firefox) reads them anyway; Chrome's compiler refuses the whole module, and
//! the page draws nothing on WebGPU. This finds the mix without a browser, in
//! the `.wgsl` files and in the shaders written inside `.rs` ones.

use std::path::{Path, PathBuf};

/// The first group of `src` that mixes `&`, `|` or `^` with another binary
/// operator, `&&` with `||`, or a shift with arithmetic, with its line.
fn mixed(src: &str) -> Option<(usize, String)> {
    const OPS: [&str; 19] = [
        "<<", ">>", "&&", "||", "==", "!=", "<=", ">=", "->", "&", "|", "^", "<", ">", "+", "-",
        "*", "/", "%",
    ];
    // One group per open bracket: the operators seen since it opened (or
    // since the last `,`, `;`, `=` or brace).
    let mut open: Vec<Vec<&str>> = vec![vec![]];
    let (mut line, mut operand) = (1, false);
    let code: String = src
        .lines()
        .map(|l| l.split("//").next().unwrap().to_string() + "\n")
        .collect();
    let mut rest = code.as_str();
    while let Some(c) = rest.chars().next() {
        if c == '\n' {
            line += 1;
        }
        if c.is_whitespace() {
            rest = &rest[1..];
            continue;
        }
        if c.is_alphanumeric() || c == '_' || c == '.' || c == '@' {
            let end = rest
                .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.' || c == '@'))
                .unwrap_or(rest.len());
            let word = &rest[..end];
            rest = &rest[end..];
            operand = !matches!(word, "return" | "case" | "if" | "while" | "switch");
            // A type's `<...>` is no comparison.
            let generic = [
                "vec", "mat", "array", "var", "ptr", "atomic", "texture_", "bitcast",
            ];
            if rest.starts_with('<') && generic.iter().any(|g| word.starts_with(g)) {
                let mut depth = 0;
                let end = rest.find(|c| {
                    depth += (c == '<') as i32 - (c == '>') as i32;
                    depth == 0
                })?;
                line += rest[..end].matches('\n').count();
                rest = &rest[end + 1..];
            }
            continue;
        }
        let op = OPS.iter().find(|o| rest.starts_with(**o)).copied();
        let assigns = |n: usize| rest[n..].starts_with('=') && !rest[n..].starts_with("==");
        match op {
            Some(o) if !matches!(o, "==" | "!=" | "<=" | ">=" | "<" | ">") && assigns(o.len()) => {
                // `+=`, `|=`, `<<=`: a statement's target.
                open.last_mut()?.clear();
                (rest, operand) = (&rest[o.len() + 1..], false);
            }
            // `-x`, `&x`, `*p`: unary where an operand is due.
            Some(o) if !operand && matches!(o, "-" | "&" | "*") => rest = &rest[1..],
            Some(o) => {
                let group = open.last_mut()?;
                group.push(o);
                let bit = |o: &&str| matches!(*o, "&" | "|" | "^");
                let shift = |o: &&str| matches!(*o, "<<" | ">>");
                let sum = |o: &&str| matches!(*o, "+" | "-" | "*" | "/" | "%");
                let bits = group.iter().any(bit) && group.iter().any(|p| *p != group[0]);
                // Relations split what a shift stands beside.
                let term = group.rsplit(|o| !shift(o) && !sum(o) && !bit(o)).next()?;
                let logic = group.contains(&"&&") && group.contains(&"||");
                if bits || logic || term.iter().any(shift) && term.len() > 1 {
                    let text = src.lines().nth(line - 1).unwrap_or("").trim().to_string();
                    return Some((line, text));
                }
                (rest, operand) = (&rest[o.len()..], false);
            }
            None => {
                match c {
                    '(' | '[' => (open.push(vec![]), operand = false).1,
                    ')' | ']' => (drop(open.pop()), operand = true).1,
                    ',' | ';' | '{' | '}' | '=' | ':' => {
                        (open.last_mut()?.clear(), operand = false).1
                    }
                    _ => operand = false,
                }
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    None
}

/// The string literals of a Rust source, each with the line it starts on.
/// Comments and character literals are skipped; of the escapes, only those a
/// shader could hold are undone (a line continuation keeps its line break, so
/// the lines still count).
fn literals(src: &str) -> Vec<(usize, String)> {
    let b = src.as_bytes();
    let (mut out, mut i) = (vec![], 0);
    let line_of = |at: usize| 1 + src[..at].matches('\n').count();
    while i < b.len() {
        let rest = &src[i..];
        let word_before = i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_');
        if rest.starts_with("//") {
            i += rest.find('\n').unwrap_or(rest.len());
        } else if rest.starts_with("/*") {
            let (mut depth, mut j) = (1, 2);
            while depth > 0 && j < rest.len() {
                match &rest.as_bytes()[j..(j + 2).min(rest.len())] {
                    b"/*" => (depth, j) = (depth + 1, j + 2),
                    b"*/" => (depth, j) = (depth - 1, j + 2),
                    _ => j += 1,
                }
            }
            i += j;
        } else if b[i] == b'r'
            && (!word_before || b[i - 1] == b'b')
            && rest[1..].trim_start_matches('#').starts_with('"')
        {
            let hashes = rest[1..].find('"').unwrap();
            let start = i + hashes + 2;
            let end = format!("\"{}", "#".repeat(hashes));
            let len = src[start..].find(&end).expect("a raw string ends");
            out.push((line_of(start), src[start..start + len].to_string()));
            i = start + len + end.len();
        } else if b[i] == b'"' {
            let start = i + 1;
            let mut text = vec![];
            i = start;
            while b[i] != b'"' {
                if b[i] == b'\\' {
                    i += 1;
                    match b[i] {
                        b'n' => text.push(b' '),
                        c => text.push(c),
                    }
                } else {
                    text.push(b[i]);
                }
                i += 1;
            }
            i += 1;
            out.push((line_of(start), String::from_utf8(text).unwrap()));
        } else if b[i] == b'\'' {
            // `'x'` and `'\n'`, or a lifetime.
            let mut c = rest[1..].chars();
            i += match (c.next(), c.next()) {
                (Some('\\'), Some(_)) => 4 + rest[3..].find('\'').unwrap(),
                (Some(x), Some('\'')) => 2 + x.len_utf8(),
                _ => 1,
            };
        } else {
            i += rest.chars().next().unwrap().len_utf8();
        }
    }
    out
}

/// Whether a string literal is WGSL, whole or a piece another shader is built
/// from.
fn is_wgsl(text: &str) -> bool {
    [
        "vec2<",
        "vec3<",
        "vec4<",
        "textureLoad(",
        "textureSample",
        "@vertex",
        "@fragment",
        "@compute",
    ]
    .iter()
    .any(|mark| text.contains(mark))
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for f in std::fs::read_dir(dir).unwrap() {
        let path = f.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else {
            out.push(path);
        }
    }
}

#[test]
fn no_shader_mixes_operators_that_need_parentheses() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
    let mut files = vec![];
    sources(Path::new(dir), &mut files);
    let (mut seen, mut embedded) = (0, std::collections::BTreeSet::new());
    for path in files {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let shaders = match path.extension().and_then(|e| e.to_str()) {
            Some("wgsl") => {
                seen += 1;
                vec![(1, std::fs::read_to_string(&path).unwrap())]
            }
            Some("rs") => {
                let mut found = literals(&std::fs::read_to_string(&path).unwrap());
                found.retain(|(_, text)| is_wgsl(text));
                if found.iter().any(|(_, text)| text.contains("@vertex")) {
                    embedded.insert(name);
                }
                found
            }
            _ => continue,
        };
        for (first, src) in shaders {
            if let Some((line, text)) = mixed(&src) {
                let at = first + line - 1;
                panic!("{}:{at}: parenthesize `{text}`", path.display());
            }
        }
    }
    assert!(seen > 5, "{seen} shaders in {dir}");
    // The shaders written inside Rust: a new one is checked without being
    // listed, but these must be found.
    for name in ["cvd.rs", "depth_blit.rs", "shadow_map.rs", "stereo.rs"] {
        assert!(embedded.contains(name), "no shader read in {name}");
    }
}

#[test]
fn a_shader_inside_rust_is_read_with_its_line() {
    let rs = concat!(
        "// \"a | b << c\" in a comment\n",
        "/* r#\"/* nested */ \"# */ fn f<'a>(c: char) -> bool { c == '\"' || c == '\\'' }\n",
        "const A: &str = r#\"\n",
        "let x = vec2<f32>(a | b << c);\"#;\n",
        "const B: &str = \"let y = vec2<f32>(1.0); \\\n",
        "  let z = \\\"a\\\" && b || c;\";\n",
    );
    let found = literals(rs);
    assert_eq!(found.len(), 2, "{found:?}");
    let line = |i: usize| {
        let (first, text): &(usize, String) = &found[i];
        assert!(is_wgsl(text), "{text}");
        first + mixed(&text.replace('"', "")).expect("a mix").0 - 1
    };
    assert_eq!((line(0), line(1)), (4, 6));
    assert!(!is_wgsl("a message: a && b || c"));
}

#[test]
fn the_check_tells_a_mix_from_what_the_grammar_allows() {
    for bad in [
        "let a = f32((x & 3u) | (y >> 24u) << 11u);",
        "let a = (y >> 24u) << 8u | z >> 24u;",
        "if a & 1u != 0u {}",
        "let a = b + c << 2u;",
        "let a = b & c | d;",
        "return a | b + 1u;",
        "if a && b || c {}",
        "let a = b || c && d;",
        "if (a & 1u) != 0u && b < 1.0 || c {}",
        "let a = f(b) || (c || d) || e < 1.0 && g;",
    ] {
        assert!(mixed(bad).is_some(), "{bad}");
    }
    for good in [
        "let a = f32((x & 3u) | ((y >> 24u) << 11u));",
        "let a = x | y | z;",
        "let a = f(&b, c & d, -e * 2.0);",
        "let l = &sets.sets[u32(p + 0.5) & 7u];",
        "if ((a & 1u) != 0u && b < 1.0) || c {}",
        "if a && (b || c) && d < 1.0 {}",
        "let a = b || c || d;",
        "f(a && b, c || d);",
        "if a << 1u < b {}",
        "let v = array<vec4<f32>, 4>(a * b - c, *p);",
        "a |= b << 2u;",
        "x = y - -z; // a | b << c",
    ] {
        assert_eq!(mixed(good), None, "{good}");
    }
}
