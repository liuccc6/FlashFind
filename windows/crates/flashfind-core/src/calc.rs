//! Zero-dependency local expression calculator for FlashFind.
//! Supports +, -, *, /, %, ^, parentheses, unary +/-, 0x hex, 0b binary,
//! and functions: sqrt, abs, sin, cos, tan, log, ln, round, floor, ceil, pow.

#[derive(Debug, Clone, PartialEq)]
pub struct CalcResult {
    pub expression: String,
    pub value: f64,
    pub formatted: String,
    pub hex_repr: Option<String>,
}

/// Evaluates an arithmetic expression if the input looks like a calculation.
/// Supports optional leading `=`, or pure arithmetic expressions containing
/// at least one operator or known math function.
pub fn eval_expression(input: &str) -> Option<CalcResult> {
    let raw = input.trim();
    if raw.is_empty() || raw.len() > 160 {
        return None;
    }

    let (forced, expr_str) = if let Some(rest) = raw.strip_prefix('=') {
        (true, rest.trim())
    } else {
        (false, raw)
    };

    if expr_str.is_empty() {
        return None;
    }

    // Without leading '=', require at least one operator, parens, hex prefix, or math fn
    // so normal filenames like "2026" don't trigger calculator mode.
    if !forced {
        let has_op = expr_str
            .bytes()
            .any(|b| matches!(b, b'+' | b'-' | b'*' | b'/' | b'%' | b'^' | b'('));
        let is_hex_or_bin = expr_str.starts_with("0x")
            || expr_str.starts_with("0X")
            || expr_str.starts_with("0b")
            || expr_str.starts_with("0B");
        if !has_op && !is_hex_or_bin {
            return None;
        }
        // Reject strings that look like dates (e.g. 2026-12-31) unless forced with '='
        if looks_like_date(expr_str) {
            return None;
        }
    }

    let tokens = tokenize(expr_str)?;
    if tokens.is_empty() {
        return None;
    }
    let mut parser = Parser::new(&tokens);
    let value = parser.parse_expr()?;
    if parser.pos != tokens.len() || !value.is_finite() {
        return None;
    }

    let formatted = format_number(value);
    let hex_repr = if value.fract().abs() < 1e-12
        && value >= 0.0
        && value <= (u64::MAX as f64)
        && (expr_str.contains("0x") || expr_str.contains("0X") || expr_str.contains("0b") || forced)
    {
        Some(format!("0x{:X}", value as u64))
    } else {
        None
    };

    Some(CalcResult {
        expression: expr_str.to_string(),
        value,
        formatted,
        hex_repr,
    })
}

fn looks_like_date(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() == 3
        && parts[0].len() == 4
        && (1..=2).contains(&parts[1].len())
        && (1..=2).contains(&parts[2].len())
        && parts.iter().all(|p| p.bytes().all(|b| b.is_ascii_digit()))
    {
        return true;
    }
    false
}

fn format_number(v: f64) -> String {
    if v.abs() < 1e-12 {
        return "0".to_string();
    }
    if (v - v.round()).abs() < 1e-9 && v.abs() < 1e15 {
        let i = v.round() as i64;
        return format!("{i}");
    }
    let s = format!("{v:.8}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    trimmed.to_string()
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Num(f64),
    Ident(String),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Caret,
    LParen,
    RParen,
    Comma,
}

fn tokenize(s: &str) -> Option<Vec<Token>> {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        match b {
            b'+' => {
                out.push(Token::Plus);
                i += 1;
            }
            b'-' => {
                out.push(Token::Minus);
                i += 1;
            }
            b'*' => {
                out.push(Token::Star);
                i += 1;
            }
            b'/' => {
                out.push(Token::Slash);
                i += 1;
            }
            b'%' => {
                out.push(Token::Percent);
                i += 1;
            }
            b'^' => {
                out.push(Token::Caret);
                i += 1;
            }
            b'(' => {
                out.push(Token::LParen);
                i += 1;
            }
            b')' => {
                out.push(Token::RParen);
                i += 1;
            }
            b',' => {
                out.push(Token::Comma);
                i += 1;
            }
            b'0'..=b'9' | b'.' => {
                if b == b'0' && i + 1 < bytes.len() && matches!(bytes[i + 1], b'x' | b'X') {
                    let start = i + 2;
                    i += 2;
                    while i < bytes.len() && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
                        i += 1;
                    }
                    let hex_clean: String = s[start..i].chars().filter(|&c| c != '_').collect();
                    let val = u64::from_str_radix(&hex_clean, 16).ok()?;
                    out.push(Token::Num(val as f64));
                } else if b == b'0' && i + 1 < bytes.len() && matches!(bytes[i + 1], b'b' | b'B') {
                    let start = i + 2;
                    i += 2;
                    while i < bytes.len() && matches!(bytes[i], b'0' | b'1' | b'_') {
                        i += 1;
                    }
                    let bin_clean: String = s[start..i].chars().filter(|&c| c != '_').collect();
                    let val = u64::from_str_radix(&bin_clean, 2).ok()?;
                    out.push(Token::Num(val as f64));
                } else {
                    let start = i;
                    let mut seen_dot = b == b'.';
                    i += 1;
                    while i < bytes.len() {
                        match bytes[i] {
                            b'0'..=b'9' | b'_' => i += 1,
                            b'.' if !seen_dot => {
                                seen_dot = true;
                                i += 1;
                            }
                            _ => break,
                        }
                    }
                    let num_clean: String = s[start..i].chars().filter(|&c| c != '_').collect();
                    let val: f64 = num_clean.parse().ok()?;
                    out.push(Token::Num(val));
                }
            }
            b'a'..=b'z' | b'A'..=b'Z' => {
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                out.push(Token::Ident(s[start..i].to_ascii_lowercase()));
            }
            _ => return None,
        }
    }
    Some(out)
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(tokens: &'a [Token]) -> Self {
        Self { tokens, pos: 0 }
    }

    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<&Token> {
        let t = self.tokens.get(self.pos);
        if t.is_some() {
            self.pos += 1;
        }
        t
    }

    fn parse_expr(&mut self) -> Option<f64> {
        let mut lhs = self.parse_term()?;
        while let Some(tok) = self.peek() {
            match tok {
                Token::Plus => {
                    self.next();
                    lhs += self.parse_term()?;
                }
                Token::Minus => {
                    self.next();
                    lhs -= self.parse_term()?;
                }
                _ => break,
            }
        }
        Some(lhs)
    }

    fn parse_term(&mut self) -> Option<f64> {
        let mut lhs = self.parse_power()?;
        while let Some(tok) = self.peek() {
            match tok {
                Token::Star => {
                    self.next();
                    lhs *= self.parse_power()?;
                }
                Token::Slash => {
                    self.next();
                    let rhs = self.parse_power()?;
                    if rhs == 0.0 {
                        return None;
                    }
                    lhs /= rhs;
                }
                Token::Percent => {
                    self.next();
                    let rhs = self.parse_power()?;
                    if rhs == 0.0 {
                        return None;
                    }
                    lhs %= rhs;
                }
                _ => break,
            }
        }
        Some(lhs)
    }

    fn parse_power(&mut self) -> Option<f64> {
        let base = self.parse_unary()?;
        if matches!(self.peek(), Some(Token::Caret)) {
            self.next();
            let exp = self.parse_power()?;
            return Some(base.powf(exp));
        }
        Some(base)
    }

    fn parse_unary(&mut self) -> Option<f64> {
        match self.peek() {
            Some(Token::Plus) => {
                self.next();
                self.parse_unary()
            }
            Some(Token::Minus) => {
                self.next();
                Some(-self.parse_unary()?)
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Option<f64> {
        match self.next()? {
            Token::Num(n) => Some(*n),
            Token::LParen => {
                let val = self.parse_expr()?;
                if !matches!(self.next(), Some(Token::RParen)) {
                    return None;
                }
                Some(val)
            }
            Token::Ident(name) => {
                let name = name.clone();
                if matches!(self.peek(), Some(Token::LParen)) {
                    self.next();
                    let a = self.parse_expr()?;
                    let b = if matches!(self.peek(), Some(Token::Comma)) {
                        self.next();
                        Some(self.parse_expr()?)
                    } else {
                        None
                    };
                    if !matches!(self.next(), Some(Token::RParen)) {
                        return None;
                    }
                    match (name.as_str(), b) {
                        ("sqrt", None) => Some(a.sqrt()),
                        ("abs", None) => Some(a.abs()),
                        ("sin", None) => Some(a.sin()),
                        ("cos", None) => Some(a.cos()),
                        ("tan", None) => Some(a.tan()),
                        ("ln", None) => Some(a.ln()),
                        ("log", None) => Some(a.log10()),
                        ("round", None) => Some(a.round()),
                        ("floor", None) => Some(a.floor()),
                        ("ceil", None) => Some(a.ceil()),
                        ("pow", Some(exp)) => Some(a.powf(exp)),
                        _ => None,
                    }
                } else {
                    match name.as_str() {
                        "pi" => Some(std::f64::consts::PI),
                        "e" => Some(std::f64::consts::E),
                        _ => None,
                    }
                }
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_arithmetic() {
        let r = eval_expression("(128 + 64) * 3.5").unwrap();
        assert_eq!(r.formatted, "672");
        assert_eq!(eval_expression("2^10").unwrap().formatted, "1024");
        assert_eq!(eval_expression("sqrt(144) + 8").unwrap().formatted, "20");
    }

    #[test]
    fn hex_and_date_guard() {
        let r = eval_expression("0xff + 1").unwrap();
        assert_eq!(r.formatted, "256");
        assert_eq!(r.hex_repr.as_deref(), Some("0x100"));
        assert!(eval_expression("2026-12-31").is_none());
        assert!(eval_expression("=2026-12-31").is_some());
        assert!(eval_expression("2026").is_none());
    }
}
