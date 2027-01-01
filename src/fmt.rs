/// Bone formatter: deterministic, idempotent.
/// Normalizes indentation (4 spaces, no tabs), trailing whitespace, comma spacing,
/// sorted top imports, blank-line runs, and final newline. Preserves comments and strings.
///
/// Literal/comment safety (review finding 6): tabs and commas inside
/// string/char/raw-string literals and inside `//` or `/* */` comments
/// are copied verbatim, and lines inside a multi-line block comment
/// (including blank lines) are left completely untouched. An earlier
/// version expanded a tab inside a string literal to four spaces and
/// rewrote block-comment interiors, silently changing program meaning.
pub fn format_source(src: &str) -> String {
    // (line, protected) — protected lines are inside a block comment
    // and must survive blank-line collapsing verbatim.
    let mut lines: Vec<(String, bool)> = Vec::new();
    let mut block_depth = 0usize;
    for raw in src.lines() {
        if block_depth > 0 {
            // Interior of a multi-line block comment: verbatim.
            block_depth = scan_block_comment(raw, block_depth);
            lines.push((raw.to_string(), true));
            continue;
        }
        let trimmed_end = raw.trim_end();
        if trimmed_end.trim().is_empty() {
            lines.push((String::new(), false));
            continue;
        }
        // Indent: leading spaces count 1, leading tabs count 4.
        let mut indent_len = 0usize;
        let mut body_start = 0usize;
        for (i, c) in trimmed_end.char_indices() {
            match c {
                ' ' => indent_len += 1,
                '\t' => indent_len += 4,
                _ => {
                    body_start = i;
                    break;
                }
            }
            body_start = i + c.len_utf8();
        }
        let indent = (indent_len + 2) / 4 * 4;
        let body = &trimmed_end[body_start..];
        let (body, depth) = fix_commas(body);
        block_depth = depth;
        lines.push((format!("{}{}", " ".repeat(indent), body), false));
    }
    // sort contiguous import block at top (after leading comments/blanks)
    let mut start = 0;
    while start < lines.len()
        && (lines[start].0.is_empty() || lines[start].0.trim_start().starts_with("//"))
    {
        start += 1;
    }
    let mut end = start;
    while end < lines.len() && lines[end].0.starts_with("import ") {
        end += 1;
    }
    if end > start + 1 {
        lines[start..end].sort();
    }
    // collapse blank runs to one, trim leading/trailing blanks
    // (never inside a block comment: those lines are protected)
    let mut out: Vec<String> = Vec::new();
    for (line, protected) in lines {
        if line.is_empty() && !protected {
            if out.is_empty() || out.last().map(|l: &String| l.is_empty()).unwrap_or(false) {
                continue;
            }
        }
        out.push(line);
    }
    while out.last().map(|l| l.is_empty()).unwrap_or(false) {
        out.pop();
    }
    let mut result = out.join("\n");
    result.push('\n');
    result
}

/// Update nested block-comment depth by scanning one line that starts
/// inside a block comment.
fn scan_block_comment(line: &str, mut depth: usize) -> usize {
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() && depth > 0 {
        if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
            depth += 1;
            i += 2;
        } else if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
            depth -= 1;
            i += 2;
        } else {
            i += 1;
        }
    }
    depth
}

/// Fix comma spacing and expand tabs, but only in code: string, char,
/// and raw-string literals and both comment kinds are copied verbatim.
/// Returns the line and the block-comment depth at end of line.
fn fix_commas(line: &str) -> (String, usize) {
    let mut out = String::new();
    let mut chars = line.chars().peekable();
    let mut in_str = false;
    let mut in_raw = false;
    let mut in_char = false;
    let mut block_depth = 0usize;
    let mut prev = '\0';
    while let Some(c) = chars.next() {
        if block_depth > 0 {
            out.push(c);
            if c == '/' && chars.peek() == Some(&'*') {
                out.push(chars.next().unwrap());
                block_depth += 1;
            } else if c == '*' && chars.peek() == Some(&'/') {
                out.push(chars.next().unwrap());
                block_depth -= 1;
            }
            prev = c;
            continue;
        }
        if in_str || in_char {
            out.push(c);
            if c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else if in_str && c == '"' {
                in_str = false;
            } else if in_char && c == '\'' {
                in_char = false;
            }
            prev = c;
            continue;
        }
        if in_raw {
            out.push(c);
            if c == '"' {
                in_raw = false;
            }
            prev = c;
            continue;
        }
        if c == 'r' && chars.peek() == Some(&'"') && !prev.is_alphanumeric() && prev != '_' {
            // raw string r"...": no escapes, ends at the next quote
            in_raw = true;
            out.push(c);
            out.push(chars.next().unwrap());
            prev = '"';
            continue;
        }
        if c == '\'' {
            // char literal: copy verbatim (',' and '"' are not syntax)
            in_char = true;
            out.push(c);
            prev = c;
            continue;
        }
        if c == '"' {
            in_str = true;
            out.push(c);
            prev = c;
            continue;
        }
        if c == '/' && chars.peek() == Some(&'/') {
            // line comment: copy rest verbatim (with one space before if needed)
            if prev != ' ' && prev != '\0' && !out.ends_with(' ') {
                out.push(' ');
            }
            out.push('/');
            out.push('/');
            chars.next();
            for rest in chars.by_ref() {
                out.push(rest);
            }
            break;
        }
        if c == '/' && chars.peek() == Some(&'*') {
            // block comment: copy verbatim until */ or end of line
            out.push('/');
            out.push('*');
            chars.next();
            block_depth = 1;
            prev = '*';
            continue;
        }
        if c == '\t' {
            out.push_str("    ");
            prev = ' ';
            continue;
        }
        if c == ',' {
            while out.ends_with(' ') {
                out.pop();
            }
            out.push(',');
            // skip following spaces/tabs, add one space if more code
            // follows (skipping only spaces made ",\t" non-idempotent)
            while matches!(chars.peek(), Some(' ') | Some('\t')) {
                chars.next();
            }
            if chars.peek().is_some() {
                out.push(' ');
            }
            prev = ',';
            continue;
        }
        out.push(c);
        prev = c;
    }
    (out, block_depth)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idempotent() {
        let src = "import std.math\nimport std.file\n\nfn main():\n    let x = [1,2,  3]\n    println(\"{x}\")\n";
        let once = format_source(src);
        let twice = format_source(&once);
        assert_eq!(once, twice);
        assert!(once.starts_with("import std.file\nimport std.math\n"));
        assert!(once.contains("[1, 2, 3]"));
    }
    #[test]
    fn tabs_and_blanks() {
        let src = "\n\nfn main():\n\tprintln(1)\n\n\n\n";
        let out = format_source(src);
        assert_eq!(out, "fn main():\n    println(1)\n");
    }
    #[test]
    fn char_literal_commas_untouched() {
        // Regression (self-host Stage 1): fmt rewrote ',' to ', ',
        // breaking the literal; '"' char literals also toggled in_str.
        let src = "fn main():\n    let a = ','\n    let b = '\"'\n    let c = [1,2]\n";
        let out = format_source(src);
        assert!(out.contains("let a = ','"), "{}", out);
        assert!(out.contains("let b = '\"'"), "{}", out);
        assert!(out.contains("[1, 2]"), "{}", out);
        assert_eq!(out, format_source(&out));
    }
    #[test]
    fn string_commas_untouched() {
        let src = "fn main():\n    println(\"a,b\")\n";
        assert!(format_source(src).contains("\"a,b\""));
    }

    #[test]
    fn tab_inside_string_preserved() {
        // Regression: fmt expanded a literal tab inside a string to
        // four spaces, changing the program's output.
        let src = "fn main():\n    println(\"a\tb\")\n    let x = [1,2]\n";
        let out = format_source(src);
        assert!(out.contains("println(\"a\tb\")"), "{:?}", out);
        assert!(out.contains("[1, 2]"), "{:?}", out);
        assert_eq!(out, format_source(&out));
    }
    #[test]
    fn block_comment_interior_preserved() {
        // Regression: fmt re-indented block-comment lines, fixed
        // commas inside them, and collapsed blank lines inside them.
        let src = "fn main():\n    /* line1\n       indented,keep\n\n\n    */\n    let x = [1,2]\n";
        let out = format_source(src);
        assert!(out.contains("       indented,keep\n\n\n    */"), "{:?}", out);
        assert!(out.contains("[1, 2]"), "{:?}", out);
        assert_eq!(out, format_source(&out));
    }
    #[test]
    fn inline_block_comment_preserved() {
        let src = "fn main():\n    let x = [1,2] /* a,b\tc */ + [3,4]\n";
        let out = format_source(src);
        assert!(out.contains("/* a,b\tc */"), "{:?}", out);
        assert!(out.contains("[1, 2]"), "{:?}", out);
        assert!(out.contains("[3, 4]"), "{:?}", out);
        assert_eq!(out, format_source(&out));
    }
    #[test]
    fn raw_string_preserved() {
        let src = "fn main():\n    let s = r\"a,b\\\"\n    let x = [1,2]\n";
        let out = format_source(src);
        assert!(out.contains("r\"a,b\\\""), "{:?}", out);
        assert!(out.contains("[1, 2]"), "{:?}", out);
        assert_eq!(out, format_source(&out));
    }
}
