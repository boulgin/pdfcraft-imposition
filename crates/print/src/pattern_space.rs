//! Pattern fills redrawn where the current space is the pattern's base space (fork feature).
//!
//! A pattern's matrix maps pattern space to the default space of the page, or of the form it is
//! drawn in (ISO 32000-2 §8.7.2), whatever the current transformation is when the fill paints.
//! Windows' own PDF renderer, which Windows printing draws the job with, maps it from the current
//! space instead: WeasyPrint draws a page background as a tiling pattern filled under
//! `0.75 0 0 0.75 0 0 cm` and a flip, and it printed at 0.75 × 0.75 of the sheet, an A5 picture on
//! an A4 page. In the print-ready copy each such fill is redrawn so it paints with the current
//! space back at the base space: the path is made the clip, the inverse of the current
//! transformation is applied, and a rectangle over the path is filled. Both readings then draw
//! the same thing, the one the file means.

use pdfcraft_content::{Matrix, Op};

use super::{Dict, Document, Object, Stream};

/// The largest form content stream rewritten.
const MAX_FORM: usize = 64 << 20;
/// How far the filled rectangle reaches past the path's bounds, in base units: the clip is what
/// limits it, this only keeps antialiased edges covered.
const MARGIN: f64 = 1.0;

/// The graphics state this pass follows.
#[derive(Clone, Copy)]
struct State {
    ctm: Matrix,
    /// The fill colour space is a pattern space.
    pattern_space: bool,
    /// The fill colour is a pattern.
    pattern: bool,
}

fn is_pattern_space(doc: &Document, resources: &Dict, name: &[u8]) -> bool {
    if name == b"Pattern" {
        return true;
    }
    let Some(spaces) = resources.get(b"ColorSpace").map(|o| doc.resolve(o)) else { return false };
    let Some(space) = spaces.as_dict().and_then(|d| d.get(name)).map(|o| doc.resolve(o)) else { return false };
    match space.as_ref() {
        Object::Name(n) => n.as_slice() == b"Pattern",
        Object::Array(a) => a.first().is_some_and(|first| doc.resolve(first).as_name() == Some(b"Pattern".as_slice())),
        _ => false,
    }
}

fn number(v: f64) -> String {
    let s = format!("{v:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" || s.is_empty() { "0".into() } else { s.into() }
}

fn is_identity(m: &Matrix) -> bool {
    m.0.iter().zip(Matrix::IDENTITY.0).all(|(a, b)| (a - b).abs() < 1e-9)
}

/// The points a path operator names (`re` by two corners, which bound it under any transform
/// with the other two: all four are given).
fn points(op: &Op) -> Option<Vec<(f64, f64)>> {
    let n: Vec<f64> = op.operands.iter().map(Object::as_f64).collect::<Option<_>>()?;
    Some(match op.op.as_slice() {
        b"re" if n.len() == 4 => {
            let [x, y, w, h] = [n[0], n[1], n[2], n[3]];
            vec![(x, y), (x + w, y), (x, y + h), (x + w, y + h)]
        }
        b"m" | b"l" | b"c" | b"v" | b"y" if n.len() % 2 == 0 => n.chunks(2).map(|p| (p[0], p[1])).collect(),
        b"h" => Vec::new(),
        _ => return None,
    })
}

/// The replacement for a path filled with a pattern under `ctm`: `None` when it is drawn as it
/// should be already (the current space is the base space) or can't be redrawn.
fn redraw(data: &[u8], path: &[&Op], paint: &[u8], clip: Option<&[u8]>, ctm: &Matrix) -> Option<Vec<u8>> {
    if is_identity(ctm) {
        return None;
    }
    let inverse = ctm.invert()?;
    let mut bounds = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for op in path {
        for (x, y) in points(op)? {
            let (x, y) = ctm.apply(x, y);
            bounds = [bounds[0].min(x), bounds[1].min(y), bounds[2].max(x), bounds[3].max(y)];
        }
    }
    if !bounds.iter().all(|v| v.is_finite()) || bounds[0] > bounds[2] {
        return None;
    }
    let mut text = Vec::new();
    for op in path {
        text.extend_from_slice(data.get(op.span.clone())?);
        text.push(b'\n');
    }
    let even_odd = paint.ends_with(b"*");
    let rule: &[u8] = if even_odd { b"W*" } else { b"W" };
    let mut out = b"q\n".to_vec();
    out.extend_from_slice(&text);
    out.extend_from_slice(rule);
    out.extend_from_slice(b" n\n");
    let m: Vec<String> = inverse.0.iter().map(|v| number(*v)).collect();
    out.extend_from_slice(format!("{} cm\n", m.join(" ")).as_bytes());
    let [x0, y0, x1, y1] = [bounds[0] - MARGIN, bounds[1] - MARGIN, bounds[2] + MARGIN, bounds[3] + MARGIN];
    out.extend_from_slice(format!("{} {} {} {} re f\nQ\n", number(x0), number(y0), number(x1 - x0), number(y1 - y0)).as_bytes());
    // Fill and stroke: the stroke as the file draws it, after the fill.
    match paint {
        b"B" | b"B*" => {
            out.extend_from_slice(&text);
            out.extend_from_slice(b"S\n");
        }
        b"b" | b"b*" => {
            out.extend_from_slice(&text);
            out.extend_from_slice(b"s\n");
        }
        _ => {}
    }
    // A clip set with the fill applies after it.
    if let Some(clip) = clip {
        out.extend_from_slice(&text);
        out.extend_from_slice(clip);
        out.extend_from_slice(b" n\n");
    }
    Some(out)
}

/// Content stream `data` (resources `resources`) with each pattern fill redrawn at the base
/// space, or `None` when it has none to redraw.
pub(crate) fn rebase(doc: &Document, resources: &Dict, data: &[u8]) -> Option<Vec<u8>> {
    if !data.windows(3).any(|w| w == b"scn") {
        return None;
    }
    let parsed = pdfcraft_content::parse(data);
    // Where the reader can't tell where an inline image ends, the operators after it may not be
    // the ones the page draws: leave such a stream as it is.
    if parsed.ambiguous_images > 0 {
        return None;
    }
    let mut stack: Vec<State> = Vec::new();
    let mut state = State { ctm: Matrix::IDENTITY, pattern_space: false, pattern: false };
    let mut path: Vec<&Op> = Vec::new();
    let mut start = 0usize;
    let mut clip: Option<&[u8]> = None;
    // Something other than path construction came inside the path: leave that path alone.
    let mut tangled = false;
    let mut edits: Vec<(std::ops::Range<usize>, Vec<u8>)> = Vec::new();
    for op in &parsed.ops {
        match op.op.as_slice() {
            b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" => {
                if path.is_empty() {
                    start = op.span.start;
                    tangled = false;
                }
                path.push(op);
                continue;
            }
            b"W" | b"W*" => {
                clip = Some(op.op.as_slice());
                continue;
            }
            b"f" | b"F" | b"f*" | b"B" | b"B*" | b"b" | b"b*" => {
                if state.pattern
                    && !tangled
                    && !path.is_empty()
                    && let Some(text) = redraw(data, &path, op.op.as_slice(), clip, &state.ctm)
                {
                    edits.push((start..op.span.end, text));
                }
                path.clear();
                clip = None;
                continue;
            }
            b"S" | b"s" | b"n" => {
                path.clear();
                clip = None;
                continue;
            }
            b"q" => stack.push(state),
            b"Q" => {
                if let Some(saved) = stack.pop() {
                    state = saved;
                }
            }
            b"cm" => {
                if let Some(m) = Matrix::from_operands(&op.operands) {
                    state.ctm = m.then(&state.ctm);
                }
            }
            b"cs" => {
                state.pattern_space = op.last_name().is_some_and(|n| is_pattern_space(doc, resources, n));
                state.pattern = false;
            }
            b"scn" => state.pattern = state.pattern_space && op.last_name().is_some(),
            b"sc" => state.pattern = false,
            b"g" | b"rg" | b"k" => {
                state.pattern_space = false;
                state.pattern = false;
            }
            _ => {}
        }
        if !path.is_empty() {
            tangled = true;
        }
    }
    if edits.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(data.len() + edits.len() * 128);
    let mut at = 0usize;
    for (range, text) in edits {
        out.extend_from_slice(data.get(at..range.start)?);
        out.push(b'\n');
        out.extend_from_slice(&text);
        at = range.end;
    }
    out.extend_from_slice(data.get(at..)?);
    Some(out)
}

/// [`rebase`] for every form XObject of `doc`, in place (the same object numbers). Returns how
/// many were rewritten.
pub(crate) fn rebase_forms(doc: &mut Document) -> usize {
    let found: Vec<_> = doc
        .scan_objects()
        .filter_map(|(r, o)| {
            let Object::Stream(s) = o.as_ref() else { return None };
            let subtype = s.dict.get(b"Subtype").map(|v| doc.resolve(v));
            if subtype.as_ref().and_then(|v| v.as_name()) != Some(b"Form".as_slice()) {
                return None;
            }
            let resources = s.dict.get(b"Resources").and_then(|v| doc.resolve(v).as_dict().cloned()).unwrap_or_default();
            let data = s.decoded_within(MAX_FORM).ok()?;
            let new = rebase(doc, &resources, &data)?;
            let mut dict = s.dict.clone();
            dict.remove(b"Length");
            Some((r, Stream::flate(dict, &new)))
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

    fn run(content: &str) -> Option<String> {
        rebase(&Document::new_empty(), &Dict::new(), content.as_bytes()).map(|v| String::from_utf8(v).unwrap())
    }

    /// The transformation in effect at each `re f` of `content`, and that rectangle in base space.
    fn fills(content: &str) -> Vec<[f64; 4]> {
        let mut ctm = Matrix::IDENTITY;
        let mut stack = Vec::new();
        let mut rect = None;
        let mut out = Vec::new();
        for op in pdfcraft_content::parse(content.as_bytes()).ops {
            match op.op.as_slice() {
                b"q" => stack.push(ctm),
                b"Q" => ctm = stack.pop().unwrap(),
                b"cm" => ctm = Matrix::from_operands(&op.operands).unwrap().then(&ctm),
                b"re" => rect = op.nums::<4>(),
                b"f" => {
                    let [x, y, w, h] = rect.take().unwrap();
                    out.push(ctm.bbox([x, y, x + w, y + h]));
                }
                _ => {}
            }
        }
        out
    }

    /// WeasyPrint's page background, as in the poster that printed at A5 on A4.
    const WEASY: &str = "1 0 0 -1 0 841.889764 cm\nq\n0.75 0 0 0.75 0 0 cm\nq\n0 0 793.700787 1122.519685 re\nW\nn\nq\n/Pattern cs\n/p0 scn\n0 0 793.700787 1122.519685 re\nf\nQ\nQ\nQ\n0 0 1 rg 10 10 20 20 re f\n";

    #[test]
    fn a_pattern_fill_paints_at_the_base_space_over_the_same_area() {
        let out = run(WEASY).expect("rewritten");
        let original = fills(WEASY);
        let redrawn = fills(&out);
        assert_eq!(original.len(), redrawn.len(), "{out}");
        // The page background: the fill now covers (a margin past) the area the path covered,
        // with the current space the base space, where a pattern's matrix is read.
        let (was, now) = (original[0], redrawn[0]);
        assert!(now[0] < was[0] && now[1] < was[1] && now[2] > was[2] && now[3] > was[3], "{was:?} {now:?}");
        assert!(now.iter().zip(was).all(|(a, b)| (a - b).abs() <= MARGIN + 1e-6), "{was:?} {now:?}");
        assert!(out.contains("W n"), "the path clips the fill: {out}");
        // The plain blue square after it is untouched.
        assert_eq!(original[1], redrawn[1]);
        assert!(out.ends_with("0 0 1 rg 10 10 20 20 re f\n"), "{out}");
    }

    #[test]
    fn other_fills_are_left_as_they_are() {
        // Not a pattern, or a pattern already at the base space.
        assert_eq!(run("2 0 0 2 0 0 cm 1 0 0 rg 0 0 10 10 re f"), None);
        assert_eq!(run("/Pattern cs /p0 scn 0 0 10 10 re f"), None);
        // The pattern colour ends with its q block.
        assert_eq!(run("2 0 0 2 0 0 cm q /Pattern cs /p0 scn Q 0 0 10 10 re f"), None);
    }

    #[test]
    fn fill_and_stroke_and_clip_keep_their_parts() {
        let out = run("2 0 0 2 5 5 cm /Pattern cs /p0 scn 0 0 10 10 re W* B*").expect("rewritten");
        assert!(out.contains("W* n"), "{out}");
        assert!(out.contains("re\nS\n"), "the stroke after the fill: {out}");
        assert!(out.trim_end().ends_with("W* n"), "the clip after the paint: {out}");
    }
}
