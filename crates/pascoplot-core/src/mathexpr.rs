//! TI-84 style mathematical expression parser and evaluator.
//!
//! Supports:
//! - Single-variable (`x` / `t`) evaluation for Custom Function simulated sensors
//! - Multi-variable evaluation (`evaluate_vars`) for Live Calculated Columns referencing real
//!   sensor quantities (e.g. `0.5 * 0.25 * Velocity^2`, `Voltage * Current`, `Force1 - Force2`)
//! - Implicit multiplication (`2x`, `3sin(2x)`, `(x+1)(x-1)`, `2e^(-0.3x)cos(3x)`)
//! - TI-84 precedence (`-x^2 == -(x^2)`, right-associative `^`, unary exponent `e^-x`)
//! - Unicode math symbols (`π`, `√`, `²`, `³`, `×`, `÷`, `−`)
//! - Functions: `sin`, `cos`, `tan`, `asin`/`arcsin`, `acos`/`arccos`, `atan`/`arctan`,
//!   `sinh`, `cosh`, `tanh`, `sqrt`, `cbrt`, `abs`, `ln`, `log`/`log10`, `log2`, `exp`,
//!   `floor`, `ceil`, `round`

use std::collections::HashMap;
use std::f64::consts::{E, PI};

/// Compiled mathematical expression AST.
#[derive(Debug, Clone)]
pub struct MathExpr {
    source: String,
    root: Node,
}

#[derive(Debug, Clone)]
enum Node {
    Constant(f64),
    Variable(String),
    Negate(Box<Node>),
    Add(Box<Node>, Box<Node>),
    Sub(Box<Node>, Box<Node>),
    Mul(Box<Node>, Box<Node>),
    Div(Box<Node>, Box<Node>),
    Pow(Box<Node>, Box<Node>),
    Call(Func, Box<Node>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Func {
    Sin,
    Cos,
    Tan,
    Asin,
    Acos,
    Atan,
    Sinh,
    Cosh,
    Tanh,
    Sqrt,
    Cbrt,
    Abs,
    Ln,
    Log10,
    Log2,
    Exp,
    Floor,
    Ceil,
    Round,
}

impl Func {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "sin" => Some(Self::Sin),
            "cos" => Some(Self::Cos),
            "tan" => Some(Self::Tan),
            "asin" | "arcsin" => Some(Self::Asin),
            "acos" | "arccos" => Some(Self::Acos),
            "atan" | "arctan" => Some(Self::Atan),
            "sinh" => Some(Self::Sinh),
            "cosh" => Some(Self::Cosh),
            "tanh" => Some(Self::Tanh),
            "sqrt" => Some(Self::Sqrt),
            "cbrt" => Some(Self::Cbrt),
            "abs" => Some(Self::Abs),
            "ln" => Some(Self::Ln),
            "log" | "log10" => Some(Self::Log10),
            "log2" => Some(Self::Log2),
            "exp" => Some(Self::Exp),
            "floor" => Some(Self::Floor),
            "ceil" => Some(Self::Ceil),
            "round" => Some(Self::Round),
            _ => None,
        }
    }

    fn apply(self, a: f64) -> f64 {
        match self {
            Self::Sin => a.sin(),
            Self::Cos => a.cos(),
            Self::Tan => a.tan(),
            Self::Asin => a.asin(),
            Self::Acos => a.acos(),
            Self::Atan => a.atan(),
            Self::Sinh => a.sinh(),
            Self::Cosh => a.cosh(),
            Self::Tanh => a.tanh(),
            Self::Sqrt => {
                if a < 0.0 {
                    f64::NAN
                } else {
                    a.sqrt()
                }
            }
            Self::Cbrt => a.cbrt(),
            Self::Abs => a.abs(),
            Self::Ln => {
                if a <= 0.0 {
                    f64::NAN
                } else {
                    a.ln()
                }
            }
            Self::Log10 => {
                if a <= 0.0 {
                    f64::NAN
                } else {
                    a.log10()
                }
            }
            Self::Log2 => {
                if a <= 0.0 {
                    f64::NAN
                } else {
                    a.log2()
                }
            }
            Self::Exp => a.exp(),
            Self::Floor => a.floor(),
            Self::Ceil => a.ceil(),
            Self::Round => a.round(),
        }
    }
}

impl Node {
    fn eval(&self, lookup: &impl Fn(&str) -> f64) -> f64 {
        match self {
            Self::Constant(v) => *v,
            Self::Variable(name) => lookup(name),
            Self::Negate(n) => -n.eval(lookup),
            Self::Add(l, r) => l.eval(lookup) + r.eval(lookup),
            Self::Sub(l, r) => l.eval(lookup) - r.eval(lookup),
            Self::Mul(l, r) => l.eval(lookup) * r.eval(lookup),
            Self::Div(l, r) => {
                let d = r.eval(lookup);
                if d.abs() <= 1e-15 {
                    f64::NAN
                } else {
                    l.eval(lookup) / d
                }
            }
            Self::Pow(l, r) => l.eval(lookup).powf(r.eval(lookup)),
            Self::Call(f, arg) => f.apply(arg.eval(lookup)),
        }
    }

    fn collect_vars(&self, out: &mut Vec<String>) {
        match self {
            Self::Constant(_) => {}
            Self::Variable(name) => {
                if !out.iter().any(|v| v == name) {
                    out.push(name.clone());
                }
            }
            Self::Negate(n) | Self::Call(_, n) => n.collect_vars(out),
            Self::Add(l, r)
            | Self::Sub(l, r)
            | Self::Mul(l, r)
            | Self::Div(l, r)
            | Self::Pow(l, r) => {
                l.collect_vars(out);
                r.collect_vars(out);
            }
        }
    }
}

impl MathExpr {
    /// Compile a single-variable TI-84 expression (`x` or `t` only).
    pub fn compile(source: &str) -> Result<Self, String> {
        Self::compile_inner(source, false)
    }

    /// Compile a multi-variable calculated-column expression (accepts arbitrary identifier names
    /// such as `Velocity`, `Force`, `Voltage`, `Current`, `t`, etc., case-insensitively).
    pub fn compile_multi_var(source: &str) -> Result<Self, String> {
        Self::compile_inner(source, true)
    }

    fn compile_inner(source: &str, allow_arbitrary_vars: bool) -> Result<Self, String> {
        let trimmed = source.trim();
        if trimmed.is_empty() {
            return Err("Expression is empty".into());
        }
        let tokens = tokenize(trimmed, allow_arbitrary_vars)?;
        let mut parser = Parser {
            tokens: &tokens,
            pos: 0,
        };
        let root = parser.parse()?;
        Ok(Self {
            source: trimmed.to_string(),
            root,
        })
    }

    /// Original trimmed expression source string.
    #[must_use]
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Names of all variables referenced by this expression (lowercased).
    #[must_use]
    pub fn referenced_vars(&self) -> Vec<String> {
        let mut vars = Vec::new();
        self.root.collect_vars(&mut vars);
        vars
    }

    /// Evaluate a single-variable expression at `x`. Returns `NaN` if non-finite.
    #[must_use]
    pub fn evaluate(&self, x: f64) -> f64 {
        let v = self.root.eval(&|_| x);
        if v.is_finite() { v } else { f64::NAN }
    }

    /// Evaluate a multi-variable expression using a case-insensitive variable map.
    #[must_use]
    pub fn evaluate_vars(&self, vars: &HashMap<String, f64>) -> f64 {
        let v = self
            .root
            .eval(&|name| vars.get(name).copied().unwrap_or(f64::NAN));
        if v.is_finite() { v } else { f64::NAN }
    }
}

#[derive(Debug, Clone)]
enum TokKind {
    Number(f64),
    Variable(String),
    Constant(f64),
    Function(Func, String),
    Plus,
    Minus,
    Mul,
    Div,
    Pow,
    LParen,
    RParen,
    End,
}

fn ends_value(k: &TokKind) -> bool {
    matches!(
        k,
        TokKind::Number(_) | TokKind::Variable(_) | TokKind::Constant(_) | TokKind::RParen
    )
}

fn starts_value(k: &TokKind) -> bool {
    matches!(
        k,
        TokKind::Variable(_) | TokKind::Constant(_) | TokKind::Function(_, _) | TokKind::LParen
    )
}

fn tokenize(src: &str, allow_arbitrary_vars: bool) -> Result<Vec<TokKind>, String> {
    let chars: Vec<char> = src.chars().collect();
    let n = chars.len();
    let mut raw = Vec::new();
    let mut i = 0;

    while i < n {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_digit() || c == '.' {
            let start = i;
            let mut saw_dot = false;
            while i < n && (chars[i].is_ascii_digit() || (chars[i] == '.' && !saw_dot)) {
                if chars[i] == '.' {
                    saw_dot = true;
                }
                i += 1;
            }
            // Scientific notation only when followed by optional +/- and digit, so `2e^x` stays `2 * e ^ x`.
            if i < n && (chars[i] == 'e' || chars[i] == 'E') {
                let mut j = i + 1;
                if j < n && (chars[j] == '+' || chars[j] == '-') {
                    j += 1;
                }
                if j < n && chars[j].is_ascii_digit() {
                    i = j;
                    while i < n && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            let num_str: String = chars[start..i].iter().collect();
            let val = num_str
                .parse::<f64>()
                .map_err(|_| format!("Invalid number: {num_str}"))?;
            raw.push(TokKind::Number(val));
            continue;
        }
        match c {
            'π' => {
                raw.push(TokKind::Constant(PI));
                i += 1;
                continue;
            }
            '√' => {
                raw.push(TokKind::Function(Func::Sqrt, "sqrt".into()));
                i += 1;
                continue;
            }
            '²' => {
                raw.push(TokKind::Pow);
                raw.push(TokKind::Number(2.0));
                i += 1;
                continue;
            }
            '³' => {
                raw.push(TokKind::Pow);
                raw.push(TokKind::Number(3.0));
                i += 1;
                continue;
            }
            '+' => {
                raw.push(TokKind::Plus);
                i += 1;
                continue;
            }
            '-' | '−' => {
                raw.push(TokKind::Minus);
                i += 1;
                continue;
            }
            '*' if i + 1 < n && chars[i + 1] == '*' => {
                raw.push(TokKind::Pow);
                i += 2;
                continue;
            }
            '*' | '×' => {
                raw.push(TokKind::Mul);
                i += 1;
                continue;
            }
            '/' | '÷' => {
                raw.push(TokKind::Div);
                i += 1;
                continue;
            }
            '^' => {
                raw.push(TokKind::Pow);
                i += 1;
                continue;
            }
            '(' => {
                raw.push(TokKind::LParen);
                i += 1;
                continue;
            }
            ')' => {
                raw.push(TokKind::RParen);
                i += 1;
                continue;
            }
            _ => {}
        }

        if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while i < n && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect::<String>().to_lowercase();
            if word == "pi" {
                raw.push(TokKind::Constant(PI));
            } else if word == "e" {
                raw.push(TokKind::Constant(E));
            } else if let Some(f) = Func::from_name(&word) {
                raw.push(TokKind::Function(f, word));
            } else if word == "x" || word == "t" {
                raw.push(TokKind::Variable(word));
            } else if let Some(rest) = word.strip_prefix("pi")
                && (rest == "x" || rest == "t")
            {
                raw.push(TokKind::Constant(PI));
                raw.push(TokKind::Variable(rest.to_string()));
            } else if allow_arbitrary_vars {
                raw.push(TokKind::Variable(word));
            } else {
                return Err(format!("Unknown identifier: {word}"));
            }
            continue;
        }

        return Err(format!("Unexpected character: {c}"));
    }

    // Insert TI-84 implicit multiplication.
    let mut out = Vec::with_capacity(raw.len() * 2 + 1);
    for (idx, tok) in raw.iter().enumerate() {
        if idx > 0 {
            let prev = &raw[idx - 1];
            if ends_value(prev)
                && (starts_value(tok)
                    || (matches!(prev, TokKind::RParen) && matches!(tok, TokKind::Number(_))))
            {
                out.push(TokKind::Mul);
            }
        }
        out.push(tok.clone());
    }
    out.push(TokKind::End);
    Ok(out)
}

struct Parser<'a> {
    tokens: &'a [TokKind],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> &TokKind {
        &self.tokens[self.pos]
    }

    fn consume(&mut self) -> TokKind {
        let t = self.tokens[self.pos].clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        t
    }

    fn parse(&mut self) -> Result<Node, String> {
        let node = self.parse_expr()?;
        if !matches!(self.peek(), TokKind::End) {
            return Err(format!("Unexpected token: {:?}", self.peek()));
        }
        Ok(node)
    }

    fn parse_expr(&mut self) -> Result<Node, String> {
        let mut lhs = self.parse_term()?;
        loop {
            match self.peek() {
                TokKind::Plus => {
                    self.consume();
                    let rhs = self.parse_term()?;
                    lhs = Node::Add(Box::new(lhs), Box::new(rhs));
                }
                TokKind::Minus => {
                    self.consume();
                    let rhs = self.parse_term()?;
                    lhs = Node::Sub(Box::new(lhs), Box::new(rhs));
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    fn parse_term(&mut self) -> Result<Node, String> {
        let mut lhs = self.parse_unary()?;
        loop {
            match self.peek() {
                TokKind::Mul => {
                    self.consume();
                    let rhs = self.parse_unary()?;
                    lhs = Node::Mul(Box::new(lhs), Box::new(rhs));
                }
                TokKind::Div => {
                    self.consume();
                    let rhs = self.parse_unary()?;
                    lhs = Node::Div(Box::new(lhs), Box::new(rhs));
                }
                _ => break,
            }
        }
        Ok(lhs)
    }

    // Unary minus below power so `-x^2 == -(x^2)` like a TI-84.
    fn parse_unary(&mut self) -> Result<Node, String> {
        match self.peek() {
            TokKind::Plus => {
                self.consume();
                self.parse_unary()
            }
            TokKind::Minus => {
                self.consume();
                Ok(Node::Negate(Box::new(self.parse_unary()?)))
            }
            _ => self.parse_power(),
        }
    }

    fn parse_power(&mut self) -> Result<Node, String> {
        let base = self.parse_primary()?;
        if matches!(self.peek(), TokKind::Pow) {
            self.consume();
            let exp = self.parse_unary()?;
            Ok(Node::Pow(Box::new(base), Box::new(exp)))
        } else {
            Ok(base)
        }
    }

    fn parse_primary(&mut self) -> Result<Node, String> {
        match self.consume() {
            TokKind::Number(v) | TokKind::Constant(v) => Ok(Node::Constant(v)),
            TokKind::Variable(name) => Ok(Node::Variable(name)),
            TokKind::Function(f, name) => {
                if !matches!(self.peek(), TokKind::LParen) {
                    return Err(format!("Expected '(' after {name}"));
                }
                self.consume();
                let arg = self.parse_expr()?;
                if !matches!(self.peek(), TokKind::RParen) {
                    return Err(format!("Missing ')' after {name}(...)"));
                }
                self.consume();
                Ok(Node::Call(f, Box::new(arg)))
            }
            TokKind::LParen => {
                let inner = self.parse_expr()?;
                if !matches!(self.peek(), TokKind::RParen) {
                    return Err("Missing closing ')'".into());
                }
                self.consume();
                Ok(inner)
            }
            TokKind::End => Err("Unexpected end of expression".into()),
            other => Err(format!("Unexpected token: {other:?}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ti84_precedence_and_implicit_mul() {
        let e = MathExpr::compile("-x^2 + 2x + 1").unwrap();
        assert!((e.evaluate(3.0) - (-9.0 + 6.0 + 1.0)).abs() < 1e-9);

        let e2 = MathExpr::compile("5e^(-0.3x)cos(3x)").unwrap();
        let expected = 5.0 * (-0.3f64 * 2.0).exp() * (6.0f64).cos();
        assert!((e2.evaluate(2.0) - expected).abs() < 1e-9);

        let e3 = MathExpr::compile("(x+1)(x-1)").unwrap();
        assert!((e3.evaluate(4.0) - 15.0).abs() < 1e-9);

        let e4 = MathExpr::compile("2πx²").unwrap();
        assert!((e4.evaluate(2.0) - (2.0 * PI * 4.0)).abs() < 1e-9);
    }

    #[test]
    fn multi_variable_calculated_columns() {
        let ke = MathExpr::compile_multi_var("0.5 * 0.25 * Velocity^2").unwrap();
        assert_eq!(ke.referenced_vars(), vec!["velocity"]);
        let mut vars = HashMap::new();
        vars.insert("velocity".into(), 4.0);
        assert!((ke.evaluate_vars(&vars) - 2.0).abs() < 1e-9);

        let pwr = MathExpr::compile_multi_var("Voltage * Current").unwrap();
        vars.insert("voltage".into(), 12.0);
        vars.insert("current".into(), 1.5);
        assert!((pwr.evaluate_vars(&vars) - 18.0).abs() < 1e-9);
    }
}
