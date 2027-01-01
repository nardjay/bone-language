/// Bone formatter: deterministic, idempotent.
/// Normalizes indentation (4 spaces, no tabs), trailing whitespace, comma spacing,
/// sorted top imports, blank-line runs, and final newline. Preserves comments and strings.
pub fn format_source(src: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    for raw in src.lines() {
        let expanded = raw.replace('\t', "    ");
        let trimmed_end = expanded.trim_end();
        if trimmed_end.trim().is_empty() {
            lines.push(String::new());
            continue;
        }
        let indent_len = trimmed_end.len() - trimmed_end.trim_start().len();
        let indent = (indent_len + 2) / 4 * 4;
        let body = trimmed_end.trim_start();
        let body = fix_commas(body);
        lines.push(format!("{}{}", " ".repeat(indent), body));
    }
    // sort contiguous import block at top (after leading comments/blanks)
    let mut start = 0;
    while start < lines.len() && (lines[start].is_empty() || lines[start].trim_start().starts_with("//")) {
        start += 1;
    }
    let mut end = start;
    while end < lines.len() && lines[end].starts_with("import ") {
        end += 1;
    }
    if end > start + 1 {
        lines[start..end].sort();
    }
    // collapse blank runs to one, trim leading/trailing blanks
    let mut out: Vec<String> = Vec::new();
    for line in lines {
        if line.is_empty() {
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

fn fix_commas(line: &str) -> String {
    // ensure ", " spacing outside strings; remove space before comma
    let mut out = String::new();
    let mut chars = line.chars().peekable();
    let mut in_str = false;
    let mut in_char = false;
    let mut prev = '\0';
    while let Some(c) = chars.next() {
        if in_str {
            out.push(c);
            if c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else if c == '"' {
                in_str = false;
            }
            prev = c;
            continue;
        }
        if in_char {
            out.push(c);
            if c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else if c == '\'' {
                in_char = false;
            }
            prev = c;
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
            // comment: copy rest verbatim (with one space before if needed)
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
        if c == ',' {
            while out.ends_with(' ') {
                out.pop();
            }
            out.push(',');
            // skip following spaces, add one if more code follows
            let mut peeked = String::new();
            while matches!(chars.peek(), Some(' ')) {
                peeked.push(chars.next().unwrap());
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
    out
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
}
