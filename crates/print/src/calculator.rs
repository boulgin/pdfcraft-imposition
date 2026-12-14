//! PostScript calculator functions (PDF type 4, ISO 32000-2 §7.10.5) made sampled (type 0) in the
//! print-ready copy (fork feature). Windows' own PDF renderer, which Windows printing draws the
//! job with, leaves out shadings whose colours a type 4 function computes: a gradient background
//! printed white while it showed on screen. A sampled function of the same colours prints
//! everywhere; only one-input functions (shadings' colour ramps, tint transforms of one colorant)
//! are converted, at [`SAMPLES`] points.

use pdfcraft_cos::{Dict, Document, Object, Stream};

/// Samples per converted function: finer than a 16-bit colour step across any printed gradient.
pub(crate) const SAMPLES: usize = 1024;
/// The most outputs a converted function may have (colour spaces stop well short of it).
const MAX_OUTPUTS: usize = 32;
/// Work limits for one evaluation, so a hostile program can't hang the print.
const MAX_STEPS: usize = 20_000;
const MAX_STACK: usize = 100;
/// The longest program converted.
const MAX_PROGRAM: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq)]
enum Op {
    Num(f64),
    Int(i64),
    Bool(bool),
    Name(String),
    If(Vec<Op>),
    IfElse(Vec<Op>, Vec<Op>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Value {
    Int(i64),
    Real(f64),
    Bool(bool),
}

impl Value {
    fn num(self) -> Option<f64> {
        match self {
            Value::Int(i) => Some(i as f64),
            Value::Real(r) => Some(r),
            Value::Bool(_) => None,
        }
    }
}

fn tokens(code: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(code);
    let mut out = Vec::new();
    let mut word = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' | '}' => {
                if !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
                out.push(c.to_string());
            }
            '%' => {
                // A comment, to the end of the line.
                for d in chars.by_ref() {
                    if d == '\n' || d == '\r' {
                        break;
                    }
                }
            }
            c if c.is_whitespace() => {
                if !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
            }
            c => word.push(c),
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

/// Parses `{ … }`: the whole program is one procedure.
fn parse(code: &[u8]) -> Option<Vec<Op>> {
    let toks = tokens(code);
    let mut at = 0;
    if toks.first().map(String::as_str) != Some("{") {
        return None;
    }
    at += 1;
    let body = block(&toks, &mut at, 0)?;
    (at == toks.len()).then_some(body)
}

/// The operators of a procedure, up to its closing brace (consumed).
fn block(toks: &[String], at: &mut usize, depth: usize) -> Option<Vec<Op>> {
    if depth > 64 {
        return None;
    }
    let mut ops = Vec::new();
    while let Some(t) = toks.get(*at) {
        *at += 1;
        match t.as_str() {
            "}" => return Some(ops),
            "{" => {
                let first = block(toks, at, depth + 1)?;
                // A procedure is only ever the operand of if or ifelse.
                match toks.get(*at).map(String::as_str) {
                    Some("if") => {
                        *at += 1;
                        ops.push(Op::If(first));
                    }
                    Some("{") => {
                        *at += 1;
                        let second = block(toks, at, depth + 1)?;
                        if toks.get(*at).map(String::as_str) != Some("ifelse") {
                            return None;
                        }
                        *at += 1;
                        ops.push(Op::IfElse(first, second));
                    }
                    _ => return None,
                }
            }
            "true" => ops.push(Op::Bool(true)),
            "false" => ops.push(Op::Bool(false)),
            word => {
                if let Ok(i) = word.parse::<i64>() {
                    ops.push(Op::Int(i));
                } else if let Ok(r) = word.parse::<f64>() {
                    ops.push(Op::Num(r));
                } else if word.chars().all(|c| c.is_ascii_alphabetic()) {
                    ops.push(Op::Name(word.to_string()));
                } else {
                    return None;
                }
            }
        }
    }
    None
}

struct Machine {
    stack: Vec<Value>,
    steps: usize,
}

impl Machine {
    fn pop(&mut self) -> Option<Value> {
        self.stack.pop()
    }

    fn num(&mut self) -> Option<f64> {
        self.pop()?.num()
    }

    fn int(&mut self) -> Option<i64> {
        match self.pop()? {
            Value::Int(i) => Some(i),
            _ => None,
        }
    }

    fn push(&mut self, v: Value) -> Option<()> {
        if self.stack.len() >= MAX_STACK {
            return None;
        }
        self.stack.push(v);
        Some(())
    }

    fn real(&mut self, v: f64) -> Option<()> {
        v.is_finite().then_some(())?;
        self.push(Value::Real(v))
    }

    fn run(&mut self, ops: &[Op]) -> Option<()> {
        for op in ops {
            self.steps += 1;
            if self.steps > MAX_STEPS {
                return None;
            }
            match op {
                Op::Num(v) => self.real(*v)?,
                Op::Int(i) => self.push(Value::Int(*i))?,
                Op::Bool(b) => self.push(Value::Bool(*b))?,
                Op::If(proc) => {
                    if let Value::Bool(b) = self.pop()? {
                        if b {
                            self.run(proc)?;
                        }
                    } else {
                        return None;
                    }
                }
                Op::IfElse(yes, no) => match self.pop()? {
                    Value::Bool(true) => self.run(yes)?,
                    Value::Bool(false) => self.run(no)?,
                    _ => return None,
                },
                Op::Name(name) => self.operator(name)?,
            }
        }
        Some(())
    }

    /// Two numbers, kept integer when both are.
    fn arith(&mut self, int: fn(i64, i64) -> Option<i64>, real: fn(f64, f64) -> f64) -> Option<()> {
        let (b, a) = (self.pop()?, self.pop()?);
        match (a, b) {
            (Value::Int(x), Value::Int(y)) => match int(x, y) {
                Some(v) => self.push(Value::Int(v)),
                None => self.real(real(x as f64, y as f64)),
            },
            _ => self.real(real(a.num()?, b.num()?)),
        }
    }

    fn compare(&mut self, f: fn(f64, f64) -> bool) -> Option<()> {
        let (b, a) = (self.pop()?, self.pop()?);
        let v = match (a, b) {
            (Value::Bool(x), Value::Bool(y)) => f(f64::from(u8::from(x)), f64::from(u8::from(y))),
            _ => f(a.num()?, b.num()?),
        };
        self.push(Value::Bool(v))
    }

    fn logic(&mut self, bools: fn(bool, bool) -> bool, ints: fn(i64, i64) -> i64) -> Option<()> {
        let (b, a) = (self.pop()?, self.pop()?);
        match (a, b) {
            (Value::Bool(x), Value::Bool(y)) => self.push(Value::Bool(bools(x, y))),
            (Value::Int(x), Value::Int(y)) => self.push(Value::Int(ints(x, y))),
            _ => None,
        }
    }

    fn operator(&mut self, name: &str) -> Option<()> {
        match name {
            "add" => self.arith(i64::checked_add, |a, b| a + b),
            "sub" => self.arith(i64::checked_sub, |a, b| a - b),
            "mul" => self.arith(i64::checked_mul, |a, b| a * b),
            "div" => {
                let (b, a) = (self.num()?, self.num()?);
                (b != 0.0).then_some(())?;
                self.real(a / b)
            }
            "idiv" => {
                let (b, a) = (self.int()?, self.int()?);
                self.push(Value::Int(a.checked_div(b)?))
            }
            "mod" => {
                let (b, a) = (self.int()?, self.int()?);
                self.push(Value::Int(a.checked_rem(b)?))
            }
            "neg" => match self.pop()? {
                Value::Int(i) => self.push(Value::Int(i.checked_neg()?)),
                v => self.real(-v.num()?),
            },
            "abs" => match self.pop()? {
                Value::Int(i) => self.push(Value::Int(i.checked_abs()?)),
                v => self.real(v.num()?.abs()),
            },
            "ceiling" | "floor" | "round" | "truncate" => match self.pop()? {
                Value::Int(i) => self.push(Value::Int(i)),
                v => {
                    let x = v.num()?;
                    // PostScript rounds halves up.
                    let r = match name {
                        "ceiling" => x.ceil(),
                        "floor" => x.floor(),
                        "round" => (x + 0.5).floor(),
                        _ => x.trunc(),
                    };
                    self.real(r)
                }
            },
            "sqrt" => {
                let x = self.num()?;
                (x >= 0.0).then_some(())?;
                self.real(x.sqrt())
            }
            "sin" => {
                let x = self.num()?;
                self.real(x.to_radians().sin())
            }
            "cos" => {
                let x = self.num()?;
                self.real(x.to_radians().cos())
            }
            "atan" => {
                let (den, num) = (self.num()?, self.num()?);
                let a = num.atan2(den).to_degrees();
                self.real(if a < 0.0 { a + 360.0 } else { a })
            }
            "exp" => {
                let (e, b) = (self.num()?, self.num()?);
                self.real(b.powf(e))
            }
            "ln" => {
                let x = self.num()?;
                (x > 0.0).then_some(())?;
                self.real(x.ln())
            }
            "log" => {
                let x = self.num()?;
                (x > 0.0).then_some(())?;
                self.real(x.log10())
            }
            "cvi" => {
                let x = self.num()?.trunc();
                (x.abs() < 9.0e18).then_some(())?;
                self.push(Value::Int(x as i64))
            }
            "cvr" => {
                let x = self.num()?;
                self.real(x)
            }
            "eq" => self.compare(|a, b| a == b),
            "ne" => self.compare(|a, b| a != b),
            "gt" => self.compare(|a, b| a > b),
            "ge" => self.compare(|a, b| a >= b),
            "lt" => self.compare(|a, b| a < b),
            "le" => self.compare(|a, b| a <= b),
            "and" => self.logic(|a, b| a && b, |a, b| a & b),
            "or" => self.logic(|a, b| a || b, |a, b| a | b),
            "xor" => self.logic(|a, b| a ^ b, |a, b| a ^ b),
            "not" => match self.pop()? {
                Value::Bool(b) => self.push(Value::Bool(!b)),
                Value::Int(i) => self.push(Value::Int(!i)),
                Value::Real(_) => None,
            },
            "bitshift" => {
                let (shift, v) = (self.int()?, self.int()?);
                let r = if shift >= 0 { v.checked_shl(u32::try_from(shift).ok()?)? } else { v.checked_shr(u32::try_from(-shift).ok()?)? };
                self.push(Value::Int(r))
            }
            "dup" => {
                let v = *self.stack.last()?;
                self.push(v)
            }
            "pop" => self.pop().map(|_| ()),
            "exch" => {
                let (b, a) = (self.pop()?, self.pop()?);
                self.push(b)?;
                self.push(a)
            }
            "copy" => {
                let n = usize::try_from(self.int()?).ok()?;
                let len = self.stack.len();
                (n <= len).then_some(())?;
                for i in len - n..len {
                    let v = self.stack[i];
                    self.push(v)?;
                }
                Some(())
            }
            "index" => {
                let n = usize::try_from(self.int()?).ok()?;
                let len = self.stack.len();
                (n < len).then_some(())?;
                let v = self.stack[len - 1 - n];
                self.push(v)
            }
            "roll" => {
                let (j, n) = (self.int()?, usize::try_from(self.int()?).ok()?);
                let len = self.stack.len();
                (n <= len).then_some(())?;
                if n > 0 {
                    let shift = usize::try_from(j.rem_euclid(n as i64)).ok()?;
                    self.stack[len - n..].rotate_right(shift);
                }
                Some(())
            }
            _ => None,
        }
    }
}

/// Runs `program` on `inputs`; its top `outputs` values, bottom first.
fn eval(program: &[Op], inputs: &[f64], outputs: usize) -> Option<Vec<f64>> {
    let mut m = Machine { stack: inputs.iter().map(|v| Value::Real(*v)).collect(), steps: 0 };
    m.run(program)?;
    let len = m.stack.len();
    (len >= outputs).then_some(())?;
    m.stack[len - outputs..].iter().map(|v| v.num()).collect()
}

fn numbers(doc: &Document, dict: &Dict, key: &[u8]) -> Option<Vec<f64>> {
    let o = doc.resolve(dict.get(key)?);
    o.as_array()?.iter().map(|v| doc.resolve(v).as_f64()).collect()
}

/// The sampled function a one-input type 4 function becomes, or `None` when it can't be
/// converted (it is then left as it is).
pub(crate) fn sampled(doc: &Document, stream: &Stream) -> Option<Stream> {
    let d = &stream.dict;
    if doc.resolve(d.get(b"FunctionType")?).as_f64()? != 4.0 {
        return None;
    }
    let domain = numbers(doc, d, b"Domain")?;
    let range = numbers(doc, d, b"Range")?;
    let [d0, d1] = domain.as_slice() else { return None };
    let outputs = range.len() / 2;
    if range.len() % 2 != 0 || outputs == 0 || outputs > MAX_OUTPUTS || !(d1 > d0) || range.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let code = stream.decoded_within(MAX_PROGRAM).ok()?;
    let program = parse(&code)?;
    let mut data = Vec::with_capacity(SAMPLES * outputs * 2);
    for i in 0..SAMPLES {
        let x = d0 + (d1 - d0) * i as f64 / (SAMPLES - 1) as f64;
        let y = eval(&program, &[x], outputs)?;
        for (j, v) in y.iter().enumerate() {
            let (lo, hi) = (range[2 * j], range[2 * j + 1]);
            let t = if hi > lo { ((v.clamp(lo, hi) - lo) / (hi - lo)).clamp(0.0, 1.0) } else { 0.0 };
            data.extend_from_slice(&((t * 65535.0).round() as u16).to_be_bytes());
        }
    }
    let reals = |v: &[f64]| Object::Array(v.iter().map(|x| Object::Real(*x)).collect());
    let mut fd = Dict::new();
    fd.set(b"FunctionType".to_vec(), Object::Int(0));
    fd.set(b"Domain".to_vec(), reals(&domain));
    fd.set(b"Range".to_vec(), reals(&range));
    fd.set(b"Size".to_vec(), Object::Array(vec![Object::Int(SAMPLES as i64)]));
    fd.set(b"BitsPerSample".to_vec(), Object::Int(16));
    fd.set(b"Encode".to_vec(), reals(&[0.0, (SAMPLES - 1) as f64]));
    fd.set(b"Decode".to_vec(), reals(&range));
    Some(Stream::flate(fd, &data))
}

/// Converts every one-input type 4 function of `doc` in place (the same object numbers, so what
/// refers to them is unchanged). Returns how many were converted.
pub(crate) fn sample_calculator_functions(doc: &mut Document) -> usize {
    let found: Vec<_> = doc
        .scan_objects()
        .filter_map(|(r, o)| match o.as_ref() {
            Object::Stream(s) => sampled(doc, s).map(|new| (r, new)),
            _ => None,
        })
        .collect();
    let n = found.len();
    for (r, new) in found {
        doc.set(r, Object::Stream(new));
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(code: &str, inputs: &[f64], outputs: usize) -> Option<Vec<f64>> {
        eval(&parse(code.as_bytes())?, inputs, outputs)
    }

    #[test]
    fn a_gradient_ramp_evaluates_like_the_file_that_printed_white() {
        // The colour ramp of a background that Windows printing left out (Pdftools SDK output).
        let ramp = "{  0.741176 exch 0.831373 exch 0.901961 exch dup 0.000000 gt { exch pop exch pop exch pop dup 0.000000 sub 0.258824 mul 0.741176 add exch dup 0.000000 sub 0.168627 mul 0.831373 add exch dup 0.000000 sub 0.098039 mul 0.901961 add exch } if dup 1.000000 gt { exch pop exch pop exch pop 1.000000 exch 1.000000 exch 1.000000 exch } if pop }";
        let at = |t: f64| run(ramp, &[t], 3).unwrap();
        let start = at(0.0);
        let end = at(1.0);
        let mid = at(0.5);
        assert!((start[0] - 0.741176).abs() < 1e-6 && (start[2] - 0.901961).abs() < 1e-6, "{start:?}");
        assert!(end.iter().all(|v| (v - 1.0).abs() < 1e-5), "{end:?}");
        assert!(mid.iter().zip(&start).zip(&end).all(|((m, s), e)| m > s && m < e), "between its ends: {mid:?}");
    }

    #[test]
    fn operators_follow_postscript() {
        assert_eq!(run("{ 2 3 add 4 mul }", &[], 1), Some(vec![20.0]));
        assert_eq!(run("{ 7 2 idiv 7 2 mod }", &[], 2), Some(vec![3.0, 1.0]));
        assert_eq!(run("{ 1 2 3 3 1 roll }", &[], 3), Some(vec![3.0, 1.0, 2.0]));
        assert_eq!(run("{ 5 6 1 index }", &[], 3), Some(vec![5.0, 6.0, 5.0]));
        assert_eq!(run("{ 0.5 gt { 1 } { 0 } ifelse }", &[0.7], 1), Some(vec![1.0]));
        assert_eq!(run("{ 0.5 gt { 1 } { 0 } ifelse }", &[0.2], 1), Some(vec![0.0]));
        assert_eq!(run("{ 2.5 round -2.5 round }", &[], 2), Some(vec![3.0, -2.0]));
        assert_eq!(run("{ 1 4 bitshift 16 -2 bitshift }", &[], 2), Some(vec![16.0, 4.0]));
        let a = run("{ 0 1 atan 90 sin }", &[], 2).unwrap();
        assert!((a[0] - 0.0).abs() < 1e-9 && (a[1] - 1.0).abs() < 1e-9);
    }

    #[test]
    fn hostile_programs_are_refused_not_run_forever() {
        assert_eq!(run("{ 1 0 div }", &[], 1), None);
        assert_eq!(run("{ pop pop }", &[], 1), None, "stack underflow");
        assert_eq!(run("{ unknownop }", &[], 1), None);
        assert_eq!(run("{ 1 { 2 } }", &[], 1), None, "a procedure without if");
        assert!(parse(b"1 2 add").is_none(), "not a procedure");
        let deep = format!("{{ {} }}", "dup ".repeat(200));
        assert_eq!(run(&deep, &[1.0], 1), None, "the stack has a bound");
        let nested = format!("{{ {}{} }}", "true { ".repeat(100), "} if ".repeat(100));
        assert!(parse(nested.as_bytes()).is_none(), "nesting has a bound");
    }
}
