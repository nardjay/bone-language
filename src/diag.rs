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
}
impl Diagnostic {
    pub fn new(span: Span, code: &'static str, message: impl Into<String>) -> Self {
        Diagnostic { span, message: message.into(), hint: None, code }
    }
    pub fn hint(mut self, h: impl Into<String>) -> Self {
        self.hint = Some(h.into());
        self
    }
    pub fn to_json(&self) -> String {
        format!(
            "{{\"file\":{},\"line\":{},\"column\":{},\"code\":{},\"message\":{},\"hint\":{}}}",
            json_str(&self.span.file),
            self.span.line,
            self.span.col,
            json_str(self.code),
            json_str(&self.message),
            match &self.hint {
                Some(h) => json_str(h),
                None => "null".to_string(),
            }
        )
    }
}
impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}:{}:{}: error[{}]: {}", self.span.file, self.span.line, self.span.col, self.code, self.message)?;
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
