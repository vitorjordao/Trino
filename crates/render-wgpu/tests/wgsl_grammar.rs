//! WGSL's grammar gives the bitwise operators no precedence beside other
//! binary operators: `a | b << c` needs parentheses, and so does
//! `a & b != 0`. naga (every native backend, WebGL2 and Firefox) reads them
//! anyway; Chrome's compiler refuses the whole module, and the page draws
//! nothing on WebGPU. This finds the mix without a browser.

/// The first group of `src` that mixes `&`, `|` or `^` with another binary
/// operator, or a shift with arithmetic, with its line.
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
                let bits = group.iter().any(|o| bit(o)) && group.iter().any(|p| *p != group[0]);
                // Relations split what a shift stands beside.
                let term = group.rsplit(|o| !shift(o) && !sum(o) && !bit(o)).next()?;
                if bits || term.iter().any(|o| shift(o)) && term.len() > 1 {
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

#[test]
fn no_shader_mixes_operators_that_need_parentheses() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src/renderer");
    let mut seen = 0;
    for f in std::fs::read_dir(dir).unwrap() {
        let path = f.unwrap().path();
        if path.extension().is_some_and(|e| e == "wgsl") {
            seen += 1;
            let src = std::fs::read_to_string(&path).unwrap();
            if let Some((line, text)) = mixed(&src) {
                panic!("{}:{line}: parenthesize `{text}`", path.display());
            }
        }
    }
    assert!(seen > 5, "{seen} shaders in {dir}");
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
    ] {
        assert!(mixed(bad).is_some(), "{bad}");
    }
    for good in [
        "let a = f32((x & 3u) | ((y >> 24u) << 11u));",
        "let a = x | y | z;",
        "let a = f(&b, c & d, -e * 2.0);",
        "let l = &sets.sets[u32(p + 0.5) & 7u];",
        "if (a & 1u) != 0u && b < 1.0 || c {}",
        "if a << 1u < b {}",
        "let v = array<vec4<f32>, 4>(a * b - c, *p);",
        "a |= b << 2u;",
        "x = y - -z; // a | b << c",
    ] {
        assert_eq!(mixed(good), None, "{good}");
    }
}
