use crate::diag::{BResult, Diagnostic, Span};

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Ident(String),
    Int(i64),
    Float(f64),
    Str(Vec<StrTokPart>),
    Char(char),
    Sym(String),
    Newline,
    Indent,
    Dedent,
    Eof,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StrTokPart {
    Text(String),
    ExprSrc(String, u32, u32), // source, line, col
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub span: Span,
}

pub const KEYWORDS: &[&str] = &[
    "fn", "let", "mut", "const", "struct", "enum", "trait", "impl", "match", "if", "elif", "else",
    "while", "for", "loop", "in", "return", "break", "continue", "import", "pub", "as", "unsafe",
    "extern", "comptime", "macro", "true", "false", "self", "Self", "type", "where", "async", "await",
];

pub fn lex(src: &str, file: &str) -> BResult<Vec<Token>> {
    let mut lx = Lexer {
        chars: src.chars().collect(),
        pos: 0,
        line: 1,
        col: 1,
        file: file.to_string(),
        tokens: Vec::new(),
        indent_stack: vec![0],
        bracket_depth: 0,
        square_depth: 0,
        at_line_start: true,
        pending_newline: false,
    };
    lx.run()?;
    Ok(lx.tokens)
}

struct Lexer {
    chars: Vec<char>,
    pos: usize,
    line: u32,
    col: u32,
    file: String,
    tokens: Vec<Token>,
    indent_stack: Vec<usize>,
    bracket_depth: i32,
    square_depth: i32,
    at_line_start: bool,
    pending_newline: bool,
}

impl Lexer {
    fn span(&self) -> Span {
        Span::new(&self.file, self.line, self.col)
    }
    fn peek(&self) -> char {
        *self.chars.get(self.pos).unwrap_or(&'\0')
    }
    fn peek2(&self) -> char {
        *self.chars.get(self.pos + 1).unwrap_or(&'\0')
    }
    fn bump(&mut self) -> char {
        let c = self.peek();
        if c != '\0' {
            self.pos += 1;
            if c == '\n' {
                self.line += 1;
                self.col = 1;
            } else {
                self.col += 1;
            }
        }
        c
    }
    fn push(&mut self, tok: Tok, span: Span) {
        self.tokens.push(Token { tok, span });
    }
    fn err(&self, msg: &str, hint: &str) -> Diagnostic {
        Diagnostic::new(self.span(), "E1001", msg.to_string()).hint(hint.to_string())
    }
    /// peek() returns '\0' both at EOF and for a literal NUL byte in
    /// the source. A literal NUL must be an error, not silently
    /// truncate the rest of the file.
    fn at_real_nul(&self) -> bool {
        self.pos < self.chars.len() && self.chars[self.pos] == '\0'
    }
    fn nul_err(&self) -> Diagnostic {
        Diagnostic::new(self.span(), "E1007", "unexpected NUL character in source")
            .hint("remove the NUL byte; Bone source is plain text")
    }

    fn run(&mut self) -> BResult<()> {
        loop {
            if self.at_line_start && self.bracket_depth == 0 {
                if !self.handle_indent()? {
                    break; // EOF
                }
                continue;
            }
            let c = self.peek();
            if c == '\0' {
                if self.at_real_nul() {
                    return Err(self.nul_err());
                }
                break;
            }
            if c == '\n' {
                self.bump();
                self.at_line_start = true;
                if self.bracket_depth == 0 {
                    self.pending_newline = true;
                }
                continue;
            }
            if c == ' ' || c == '\r' {
                self.bump();
                continue;
            }
            if c == '\t' {
                return Err(self.err(
                    "tab character is not allowed in Bone",
                    "use 4 spaces per indent level; run `bone fmt` to fix indentation",
                ));
            }
            if c == '/' && self.peek2() == '/' {
                while self.peek() != '\n' && self.peek() != '\0' {
                    self.bump();
                }
                continue;
            }
            if c == '/' && self.peek2() == '*' {
                self.block_comment()?;
                continue;
            }
            // a real token on this line: flush pending newline first
            if self.pending_newline {
                let s = self.span();
                // avoid leading/duplicate newlines
                if !self.tokens.is_empty()
                    && !matches!(self.tokens.last().map(|t| &t.tok), Some(Tok::Newline) | Some(Tok::Indent))
                {
                    self.push(Tok::Newline, s);
                }
                self.pending_newline = false;
            }
            self.token()?;
        }
        // EOF: newline + dedents
        let s = self.span();
        if self.pending_newline
            && !self.tokens.is_empty()
            && !matches!(self.tokens.last().map(|t| &t.tok), Some(Tok::Newline) | Some(Tok::Indent))
        {
            self.push(Tok::Newline, s.clone());
        }
        while self.indent_stack.len() > 1 {
            self.indent_stack.pop();
            self.push(Tok::Dedent, s.clone());
        }
        self.push(Tok::Eof, s);
        Ok(())
    }

    /// At start of a logical line. Returns false at EOF.
    fn handle_indent(&mut self) -> BResult<bool> {
        // measure indentation, skipping blank/comment-only lines
        loop {
            let mut indent = 0usize;
            let save = (self.pos, self.line, self.col);
            loop {
                match self.peek() {
                    ' ' => {
                        indent += 1;
                        self.bump();
                    }
                    '\t' => {
                        return Err(self.err(
                            "tab character is not allowed in Bone",
                            "use 4 spaces per indent level; run `bone fmt` to fix indentation",
                        ));
                    }
                    '\r' => {
                        self.bump();
                    }
                    _ => break,
                }
            }
            let c = self.peek();
            if c == '\0' {
                if self.at_real_nul() {
                    return Err(self.nul_err());
                }
                return Ok(false);
            }
            if c == '\n' {
                self.bump();
                continue; // blank line
            }
            if c == '/' && self.peek2() == '/' {
                while self.peek() != '\n' && self.peek() != '\0' {
                    self.bump();
                }
                continue; // comment-only line does not affect indent
            }
            if c == '/' && self.peek2() == '*' {
                // block comment may span lines; if rest of line is only comment, treat as blank
                let before = (self.pos, self.line, self.col);
                self.block_comment()?;
                let mut p = self.pos;
                while p < self.chars.len() && (self.chars[p] == ' ' || self.chars[p] == '\r') {
                    p += 1;
                }
                if p >= self.chars.len() || self.chars[p] == '\n' {
                    continue;
                }
                // comment then code on same line: rewind not possible simply; fallthrough with indent
                let _ = before;
                let _ = save;
            }
            // real code line with `indent` spaces
            let span = self.span();
            if self.pending_newline {
                if !self.tokens.is_empty()
                    && !matches!(self.tokens.last().map(|t| &t.tok), Some(Tok::Newline) | Some(Tok::Indent))
                {
                    self.push(Tok::Newline, span.clone());
                }
                self.pending_newline = false;
            }
            let cur = *self.indent_stack.last().unwrap();
            if indent > cur {
                if indent % 4 != 0 {
                    return Err(Diagnostic::new(span, "E1002",
                        format!("indent is {} spaces, Bone uses 4 spaces per level", indent))
                        .hint("indent this block by exactly 4 spaces more than its parent"));
                }
                // one INDENT per 4-space step beyond current
                let mut level = cur;
                while level < indent {
                    level += 4;
                    self.indent_stack.push(level);
                    self.push(Tok::Indent, span.clone());
                }
            } else if indent < cur {
                while *self.indent_stack.last().unwrap() > indent {
                    self.indent_stack.pop();
                    self.push(Tok::Dedent, span.clone());
                }
                if *self.indent_stack.last().unwrap() != indent {
                    return Err(Diagnostic::new(span, "E1003",
                        format!("indent of {} spaces does not match any outer block", indent))
                        .hint("align this line with the block it belongs to (multiples of 4 spaces)"));
                }
            }
            self.at_line_start = false;
            return Ok(true);
        }
    }

    fn block_comment(&mut self) -> BResult<()> {
        let start = self.span();
        self.bump();
        self.bump();
        let mut depth = 1;
        while depth > 0 {
            let c = self.peek();
            if c == '\0' {
                return Err(Diagnostic::new(start, "E1004", "unterminated block comment")
                    .hint("close the comment with */"));
            }
            if c == '/' && self.peek2() == '*' {
                depth += 1;
                self.bump();
                self.bump();
            } else if c == '*' && self.peek2() == '/' {
                depth -= 1;
                self.bump();
                self.bump();
            } else {
                self.bump();
            }
        }
        Ok(())
    }

    fn token(&mut self) -> BResult<()> {
        let span = self.span();
        let c = self.peek();
        // raw string r"..."
        if c == 'r' && self.peek2() == '"' {
            self.bump();
            self.bump();
            let mut text = String::new();
            loop {
                let ch = self.peek();
                if ch == '\0' || ch == '\n' {
                    return Err(Diagnostic::new(span, "E1005", "unterminated raw string")
                        .hint("close the string with a double quote on the same line"));
                }
                if ch == '"' {
                    self.bump();
                    break;
                }
                text.push(self.bump());
            }
            self.push(Tok::Str(vec![StrTokPart::Text(text)]), span);
            return Ok(());
        }
        if c.is_alphabetic() || c == '_' {
            let mut name = String::new();
            while self.peek().is_alphanumeric() || self.peek() == '_' {
                name.push(self.bump());
            }
            // macro call name!  (but not !=)
            if self.peek() == '!' && self.peek2() != '=' {
                name.push(self.bump());
            }
            self.push(Tok::Ident(name), span);
            return Ok(());
        }
        if c.is_ascii_digit() {
            return self.number(span);
        }
        if c == '"' {
            return self.string(span);
        }
        if c == '\'' {
            return self.char_lit(span);
        }
        // symbols, longest first
        let rest: String = self.chars[self.pos..].iter().take(3).collect();
        for sym in ["..=", "...", "->", "=>", "==", "!=", "<=", ">=", "&&", "||", "<<", ">>", "+=", "-=", "*=", "/=", "%=", ".."] {
            if rest.starts_with(sym) {
                for _ in 0..sym.len() {
                    self.bump();
                }
                self.push(Tok::Sym(sym.to_string()), span);
                return Ok(());
            }
        }
        if "()[]{},:.<>=+-*/%&|^!~?#;@".contains(c) {
            self.bump();
            match c {
                '(' | '[' | '{' => {
                    self.bracket_depth += 1;
                    if c == '[' {
                        self.square_depth += 1;
                    }
                }
                ')' | ']' | '}' => {
                    self.bracket_depth -= 1;
                    if c == ']' {
                        self.square_depth -= 1;
                    }
                }
                _ => {}
            }
            if c == ';' && self.square_depth == 0 {
                return Err(Diagnostic::new(span, "E1006", "semicolons are not used in Bone")
                    .hint("remove the ';' — one statement per line"));
            }
            self.push(Tok::Sym(c.to_string()), span);
            return Ok(());
        }
        Err(Diagnostic::new(span, "E1007", format!("unexpected character '{}'", c))
            .hint("remove this character or check for a typo"))
    }

    fn number(&mut self, span: Span) -> BResult<()> {
        let mut text = String::new();
        if self.peek() == '0' && matches!(self.peek2(), 'x' | 'X' | 'b' | 'B' | 'o' | 'O') {
            let radix = match self.peek2() {
                'x' | 'X' => 16,
                'b' | 'B' => 2,
                _ => 8,
            };
            self.bump();
            self.bump();
            let mut digits = String::new();
            while self.peek().is_alphanumeric() || self.peek() == '_' {
                digits.push(self.bump());
            }
            let clean: String = digits.chars().filter(|c| *c != '_').collect();
            let v = i64::from_str_radix(&clean, radix).map_err(|_| {
                Diagnostic::new(span.clone(), "E1008", format!("invalid integer literal '0{}{}'", radix, digits))
                    .hint("check the digits for this number base")
            })?;
            self.push(Tok::Int(v), span);
            return Ok(());
        }
        let mut is_float = false;
        while self.peek().is_ascii_digit() || self.peek() == '_' {
            text.push(self.bump());
        }
        // fraction: '.' followed by digit (not range ..)
        if self.peek() == '.' && self.peek2().is_ascii_digit() {
            is_float = true;
            text.push(self.bump());
            while self.peek().is_ascii_digit() || self.peek() == '_' {
                text.push(self.bump());
            }
        }
        if matches!(self.peek(), 'e' | 'E') {
            let save = (self.pos, self.line, self.col);
            let mut exp = String::new();
            exp.push(self.bump());
            if matches!(self.peek(), '+' | '-') {
                exp.push(self.bump());
            }
            if self.peek().is_ascii_digit() {
                is_float = true;
                text.push_str(&exp);
                while self.peek().is_ascii_digit() || self.peek() == '_' {
                    text.push(self.bump());
                }
            } else {
                self.pos = save.0;
                self.line = save.1;
                self.col = save.2;
            }
        }
        let clean: String = text.chars().filter(|c| *c != '_').collect();
        if is_float {
            let v: f64 = clean.parse().map_err(|_| {
                Diagnostic::new(span.clone(), "E1008", format!("invalid float literal '{}'", text))
            })?;
            self.push(Tok::Float(v), span);
        } else {
            let v: i64 = clean.parse().map_err(|_| {
                Diagnostic::new(span.clone(), "E1008", format!("integer literal '{}' is too large for Int (64-bit)", text))
                    .hint("Int holds -9223372036854775808..9223372036854775807")
            })?;
            self.push(Tok::Int(v), span);
        }
        Ok(())
    }

    fn escape(&mut self, span: &Span) -> BResult<char> {
        // current char is backslash
        self.bump();
        let c = self.bump();
        Ok(match c {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            '0' => '\0',
            '\\' => '\\',
            '"' => '"',
            '\'' => '\'',
            '{' => '{',
            '}' => '}',
            'u' => {
                if self.peek() != '{' {
                    return Err(Diagnostic::new(span.clone(), "E1009", "expected \\u{...} unicode escape"));
                }
                self.bump();
                let mut hex = String::new();
                while self.peek() != '}' && self.peek() != '\0' {
                    hex.push(self.bump());
                }
                if self.peek() == '}' {
                    self.bump();
                }
                let v = u32::from_str_radix(&hex, 16).map_err(|_| {
                    Diagnostic::new(span.clone(), "E1009", format!("invalid unicode escape \\u{{{}}}", hex))
                })?;
                char::from_u32(v).ok_or_else(|| {
                    Diagnostic::new(span.clone(), "E1009", format!("\\u{{{}}} is not a valid character", hex))
                })?
            }
            other => {
                return Err(Diagnostic::new(span.clone(), "E1009", format!("unknown escape '\\{}'", other))
                    .hint("valid escapes: \\n \\t \\r \\\\ \\\" \\' \\{ \\} \\u{...}"));
            }
        })
    }

    fn string(&mut self, span: Span) -> BResult<()> {
        self.bump(); // opening quote
        let mut parts: Vec<StrTokPart> = Vec::new();
        let mut text = String::new();
        loop {
            let c = self.peek();
            if c == '\0' || c == '\n' {
                return Err(Diagnostic::new(span, "E1010", "unterminated string")
                    .hint("close the string with a double quote on the same line"));
            }
            if c == '"' {
                self.bump();
                break;
            }
            if c == '\\' {
                let ch = self.escape(&span)?;
                text.push(ch);
                continue;
            }
            if c == '{' {
                // interpolation {expr}
                if !text.is_empty() {
                    parts.push(StrTokPart::Text(std::mem::take(&mut text)));
                }
                let (line, col) = (self.line, self.col);
                self.bump();
                let mut depth = 1;
                let mut src = String::new();
                loop {
                    let ch = self.peek();
                    if ch == '\0' || ch == '\n' {
                        return Err(Diagnostic::new(span, "E1011", "unterminated string interpolation")
                            .hint("close the interpolation with }"));
                    }
                    if ch == '\\' && self.peek2() == '"' {
                        // \" inside interpolation starts an inner string
                        self.bump();
                        self.bump();
                        src.push('"');
                        loop {
                            if self.peek() == '\\' && self.peek2() == '"' {
                                self.bump();
                                self.bump();
                                src.push('"');
                                break;
                            }
                            if self.peek() == '\0' || self.peek() == '\n' {
                                break;
                            }
                            src.push(self.bump());
                        }
                        continue;
                    }
                    if ch == '"' {
                        // string inside interpolation: copy verbatim
                        src.push(self.bump());
                        while self.peek() != '"' && self.peek() != '\0' && self.peek() != '\n' {
                            if self.peek() == '\\' {
                                src.push(self.bump());
                            }
                            src.push(self.bump());
                        }
                        if self.peek() == '"' {
                            src.push(self.bump());
                        }
                        continue;
                    }
                    if ch == '{' {
                        depth += 1;
                    }
                    if ch == '}' {
                        depth -= 1;
                        if depth == 0 {
                            self.bump();
                            break;
                        }
                    }
                    src.push(self.bump());
                }
                parts.push(StrTokPart::ExprSrc(src, line, col));
                continue;
            }
            text.push(self.bump());
        }
        if !text.is_empty() || parts.is_empty() {
            parts.push(StrTokPart::Text(text));
        }
        self.push(Tok::Str(parts), span);
        Ok(())
    }

    fn char_lit(&mut self, span: Span) -> BResult<()> {
        self.bump(); // '
        let c = if self.peek() == '\\' {
            self.escape(&span)?
        } else {
            let ch = self.bump();
            if ch == '\n' || ch == '\0' {
                return Err(Diagnostic::new(span, "E1012", "unterminated character literal"));
            }
            ch
        };
        if self.peek() != '\'' {
            return Err(Diagnostic::new(span, "E1012", "character literal must hold exactly one character")
                .hint("use double quotes for strings: \"ab\""));
        }
        self.bump();
        self.push(Tok::Char(c), span);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn toks(src: &str) -> Vec<Tok> {
        lex(src, "t.bone").unwrap().into_iter().map(|t| t.tok).collect()
    }
    #[test]
    fn indent_dedent() {
        let t = toks("fn main():\n    let x = 1\n    if x:\n        println(x)\nlet y = 2\n");
        assert!(t.contains(&Tok::Indent));
        assert_eq!(t.iter().filter(|x| **x == Tok::Dedent).count(), 2);
    }
    #[test]
    fn tab_is_error() {
        assert!(lex("fn main():\n\tlet x = 1\n", "t.bone").is_err());
    }
    #[test]
    fn semicolon_is_error() {
        assert!(lex("let x = 1;\n", "t.bone").is_err());
    }
    #[test]
    fn numbers() {
        let t = toks("let a = 1_000\nlet b = 0xFF\nlet c = 0b1010\nlet d = 3.5\nlet e = 1..10\n");
        assert!(t.contains(&Tok::Int(1000)));
        assert!(t.contains(&Tok::Int(255)));
        assert!(t.contains(&Tok::Int(10)));
        assert!(t.contains(&Tok::Float(3.5)));
        assert!(t.contains(&Tok::Sym("..".into())));
    }
    #[test]
    fn interpolation() {
        let t = toks("let s = \"hp {hp + 1} end\"\n");
        match &t[3] {
            Tok::Str(parts) => assert_eq!(parts.len(), 3),
            other => panic!("{:?}", other),
        }
    }
    #[test]
    fn bad_indent() {
        assert!(lex("fn main():\n      let x = 1\n", "t.bone").is_err());
    }
    #[test]
    fn comments_and_blank_lines() {
        let t = toks("// hi\n\nfn main(): // x\n    /* multi\n       line */\n    let x = 1\n");
        assert!(t.contains(&Tok::Ident("main".into())));
    }
}
