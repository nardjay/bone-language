use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub file: String,
    pub line: u32,
    pub col: u32,
}
impl Span {
    pub fn new(file: &str, line: u32, col: u32) -> Self {
        Span { file: file.to_string(), line, col }
    }
    pub fn dummy() -> Self {
        Span { file: "<bone>".into(), line: 1, col: 1 }
    }
}

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub span: Span,
    pub message: String,
    pub hint: Option<String>,
    pub code: &'static str,
    /// A close-name suggestion ("did you mean 'hero'?"), when the
    /// checker found one. Also spelled out in the hint text so the
    /// plain-text form carries it without the JSON field.
    pub suggestion: Option<String>,
}
impl Diagnostic {
    pub fn new(span: Span, code: &'static str, message: impl Into<String>) -> Self {
        Diagnostic { span, message: message.into(), hint: None, code, suggestion: None }
    }
    pub fn hint(mut self, h: impl Into<String>) -> Self {
        self.hint = Some(h.into());
        self
    }
    /// Attach a did-you-mean suggestion (if any) plus hint text:
    /// "did you mean 'x'?" when suggested, else the fallback hint.
    pub fn with_suggestion(mut self, sugg: Option<String>, fallback_hint: &str) -> Self {
        self.hint = Some(unknown_hint(&sugg, fallback_hint));
        self.suggestion = sugg;
        self
    }
    pub fn to_json(&self) -> String {
        format!(
            "{{\"file\":{},\"line\":{},\"column\":{},\"code\":{},\"message\":{},\"hint\":{},\"suggestion\":{}}}",
            json_str(&self.span.file),
            self.span.line,
            self.span.col,
            json_str(self.code),
            json_str(&self.message),
            match &self.hint {
                Some(h) => json_str(h),
                None => "null".to_string(),
            },
            match &self.suggestion {
                Some(s) => json_str(s),
                None => "null".to_string(),
            }
        )
    }
}

/// Levenshtein edit distance over chars.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur: Vec<usize> = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// The closest candidate to `name`, if one is close enough to be a
/// plausible typo: distance <= 1 for short names, <= 2 otherwise.
/// Ties break alphabetically so the answer is deterministic
/// regardless of candidate iteration order. Never returns `name`
/// itself. Mirrored by `diag.did_you_mean` in selfhost/diag.bone.
pub fn did_you_mean<'a>(name: &str, candidates: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let limit = if name.chars().count() < 4 { 1 } else { 2 };
    let mut best: Option<(usize, String)> = None;
    for cand in candidates {
        if cand == name || cand.is_empty() {
            continue;
        }
        let d = edit_distance(name, cand);
        if d == 0 || d > limit {
            continue;
        }
        let better = match &best {
            None => true,
            Some((bd, bc)) => d < *bd || (d == *bd && cand < bc.as_str()),
        };
        if better {
            best = Some((d, cand.to_string()));
        }
    }
    best.map(|(_, c)| c)
}

/// Hint text for an unknown-name error, with the suggestion folded
/// in when there is one. Shared shape with the Bone checker.
pub fn unknown_hint(suggestion: &Option<String>, fallback: &str) -> String {
    match suggestion {
        Some(s) => format!("did you mean '{}'?", s),
        None => fallback.to_string(),
    }
}

/// Length (in chars) of the token starting at `col` (1-based char
/// column) in `line`, for the caret underline. Identifiers, numbers
/// and string literals underline whole; anything else is one caret.
fn token_len(line: &[char], col: usize) -> usize {
    if col == 0 || col > line.len() {
        return 1;
    }
    let start = col - 1;
    let c = line[start];
    if c.is_alphanumeric() || c == '_' {
        let mut n = 0;
        while start + n < line.len() && (line[start + n].is_alphanumeric() || line[start + n] == '_') {
            n += 1;
        }
        return n.max(1);
    }
    if c == '"' {
        let mut n = 1;
        while start + n < line.len() {
            if line[start + n] == '\\' {
                n += 2;
                continue;
            }
            if line[start + n] == '"' {
                return n + 1;
            }
            n += 1;
        }
        return n.max(1);
    }
    1
}

/// Render the source snippet under a diagnostic header:
///
/// ```text
///   |
/// 3 |     println(hreo)
///   |             ^^^^
/// ```
///
/// Tabs expand to 4 spaces so the caret stays aligned; lines longer
/// than 100 chars are windowed around the column with `...` markers.
/// Returns None when the source line cannot be read (missing file,
/// dummy span, line out of range) — the header alone still prints.
/// Mirrored by `diag.snippet` in selfhost/diag.bone.
pub fn snippet(span: &Span) -> Option<String> {
    if span.line == 0 || span.file.starts_with('<') {
        return None;
    }
    let src = std::fs::read_to_string(&span.file).ok()?;
    let raw = src.lines().nth((span.line - 1) as usize)?;
    Some(snippet_from_line(raw, span.line, span.col))
}

pub fn snippet_from_line(raw: &str, line_no: u32, col: u32) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let col = (col.max(1)) as usize;
    let underline = token_len(&chars, col);
    // Window long lines around the error column.
    const MAX: usize = 100;
    let (start, end, left_ellipsis, right_ellipsis) = if chars.len() > MAX {
        let mut s = col.saturating_sub(41);
        if s + MAX > chars.len() {
            s = chars.len() - MAX;
        }
        (s, s + MAX, s > 0, s + MAX < chars.len())
    } else {
        (0, chars.len(), false, false)
    };
    let mut display = String::new();
    if left_ellipsis {
        display.push_str("...");
    }
    // Caret offset in display columns: expanded prefix width.
    let mut caret_pad = if left_ellipsis { 3 } else { 0 };
    for (i, c) in chars.iter().enumerate().take(end).skip(start) {
        if *c == '\t' {
            display.push_str("    ");
            if i + 1 < col {
                caret_pad += 4;
            }
        } else {
            display.push(*c);
            if i + 1 < col {
                caret_pad += 1;
            }
        }
    }
    if right_ellipsis {
        display.push_str("...");
    }
    let gutter = line_no.to_string().len();
    let pad = " ".repeat(gutter);
    format!(
        "\n{} |\n{} | {}\n{} | {}{}",
        pad,
        line_no,
        display.trim_end(),
        pad,
        " ".repeat(caret_pad),
        "^".repeat(underline)
    )
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}:{}:{}: error[{}]: {}", self.span.file, self.span.line, self.span.col, self.code, self.message)?;
        if let Some(snippet) = snippet(&self.span) {
            write!(f, "{}", snippet)?;
        }
        if let Some(h) = &self.hint {
            write!(f, "\n  hint: {}", h)?;
        }
        Ok(())
    }
}
impl std::error::Error for Diagnostic {}

pub fn json_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub type BResult<T> = Result<T, Diagnostic>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn did_you_mean_close_only() {
        assert_eq!(did_you_mean("hreo", ["hero", "hp", "level"]).as_deref(), Some("hero"));
        assert_eq!(did_you_mean("xyzzy", ["hero", "hp"]).as_deref(), None);
        assert_eq!(did_you_mean("hero", ["hero"]).as_deref(), None);
        // deterministic tie-break
        assert_eq!(did_you_mean("cat", ["bat", "car"]).as_deref(), Some("bat"));
    }

    #[test]
    fn snippet_caret_under_token() {
        let s = snippet_from_line("    println(hreo)", 3, 13);
        assert_eq!(s, "\n  |\n3 |     println(hreo)\n  |             ^^^^");
    }

    #[test]
    fn snippet_tabs_and_long_lines() {
        let s = snippet_from_line("\tprintln(hreo)", 1, 10);
        assert!(s.contains("    println(hreo)"), "{}", s);
        assert!(s.contains("             ^^^^"), "{}", s);
        let long = format!("let x = {} + hero", "1".repeat(120));
        let s = snippet_from_line(&long, 9, 133);
        assert!(s.contains("..."), "{}", s);
        assert!(s.lines().nth(1).unwrap().len() < 120, "{}", s);
    }
}
