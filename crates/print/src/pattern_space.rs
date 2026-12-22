//! Pattern fills drawn out as what they paint (fork feature).
//!
//! A pattern's matrix maps pattern space to the default space of the page, or of the form it is
//! drawn in (ISO 32000-2 §8.7.2), whatever the current transformation is when the fill paints.
//! Windows' own PDF renderer, which Windows printing draws the job with, does not place patterns
//! that way: WeasyPrint draws a page background as a tiling pattern filled under
//! `0.75 0 0 0.75 0 0 cm` and a flip, and it printed as an A5 picture on an A4 page.
//!
//! In the print-ready copy each coloured tiling pattern and shading pattern a path is filled with
//! is drawn out: the path becomes the clip, the current transformation is undone and the
//! pattern's matrix applied, and the pattern cell is drawn as a form (repeated over the path) or
//! the shading painted with `sh`. No pattern is left for a renderer to place.

use std::collections::HashMap;

use pdfcraft_content::{Matrix, Op};

use super::{Dict, Document, Object, Stream};

/// The largest form content stream rewritten.
const MAX_FORM: usize = 64 << 20;
/// The most cells one fill is drawn out with; a finer pattern is left as it is.
const MAX_TILES: i64 = 256;
/// How far, in cells, a cell must reach into the path's box to be drawn.
const EDGE: f64 = 1e-6;

/// The graphics state this pass follows.
#[derive(Clone)]
struct State {
    ctm: Matrix,
    /// The fill colour space is a pattern space.
    pattern_space: bool,
    /// The fill colour is this pattern.
    pattern: Option<Vec<u8>>,
}

/// What a pattern paints, ready to be drawn in pattern space.
enum Paint {
    /// A cell: the form resource holding it, its bounding box and its steps.
    Tiles { name: Vec<u8>, bbox: [f64; 4], step: (f64, f64) },
    /// A shading resource.
    Shading { name: Vec<u8> },
}

/// A pattern drawn out: its matrix and what it paints.
struct Drawn {
    matrix: Matrix,
    paint: Paint,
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

fn numbers<const N: usize>(doc: &Document, dict: &Dict, key: &[u8]) -> Option<[f64; N]> {
    let value = doc.resolve(dict.get(key)?);
    let array = value.as_array()?;
    if array.len() != N {
        return None;
    }
    let mut out = [0.0; N];
    for (o, v) in out.iter_mut().zip(array) {
        *o = doc.resolve(v).as_f64().filter(|x| x.is_finite())?;
    }
    Some(out)
}

fn int(doc: &Document, dict: &Dict, key: &[u8]) -> Option<i64> {
    match doc.resolve(dict.get(key)?).as_ref() {
        Object::Int(i) => Some(*i),
        _ => None,
    }
}

fn number(v: f64) -> String {
    let s = format!("{v:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" || s.is_empty() { "0".into() } else { s.into() }
}

fn matrix_text(m: &Matrix) -> String {
    let v: Vec<String> = m.0.iter().map(|x| number(*x)).collect();
    format!("{} cm\n", v.join(" "))
}

/// A resource name not yet used in `kind` of `resources`.
fn fresh_name(doc: &Document, resources: &Dict, kind: &[u8], stem: &str) -> Vec<u8> {
    let taken = resources.get(kind).map(|o| doc.resolve(o)).and_then(|o| o.as_dict().cloned()).unwrap_or_default();
    (0usize..).map(|i| format!("{stem}{i}").into_bytes()).find(|n| taken.get(n).is_none()).unwrap_or_else(|| stem.as_bytes().to_vec())
}

/// Add `value` to the `kind` subdictionary of `resources` (made direct) as `name`.
fn add_resource(doc: &Document, resources: &mut Dict, kind: &[u8], name: Vec<u8>, value: Object) {
    let mut sub = resources.get(kind).map(|o| doc.resolve(o)).and_then(|o| o.as_dict().cloned()).unwrap_or_default();
    sub.set(name, value);
    resources.set(kind.to_vec(), Object::Dict(sub));
}

/// Pattern `name` of `resources` drawn out, its resources added to `resources`: `None` for an
/// uncoloured or unreadable pattern, which is left as it is.
fn draw_out(doc: &mut Document, resources: &mut Dict, name: &[u8]) -> Option<Drawn> {
    let patterns = doc.resolve(resources.get(b"Pattern")?);
    let pattern = doc.resolve(patterns.as_dict()?.get(name)?);
    match pattern.as_ref() {
        Object::Stream(s) => {
            let d = &s.dict;
            // A coloured tiling pattern: an uncoloured one paints with a colour this can't carry.
            if int(doc, d, b"PatternType") != Some(1) || int(doc, d, b"PaintType") != Some(1) {
                return None;
            }
            let bbox = numbers::<4>(doc, d, b"BBox")?;
            let step = (doc.resolve(d.get(b"XStep")?).as_f64()?.abs(), doc.resolve(d.get(b"YStep")?).as_f64()?.abs());
            if !(step.0 > 0.0 && step.1 > 0.0 && step.0.is_finite() && step.1.is_finite()) {
                return None;
            }
            let matrix = numbers::<6>(doc, d, b"Matrix").map(Matrix).unwrap_or_default();
            let mut form = Dict::new();
            form.set(b"Type".to_vec(), Object::name("XObject"));
            form.set(b"Subtype".to_vec(), Object::name("Form"));
            form.set(b"BBox".to_vec(), Object::Array(bbox.iter().map(|v| Object::Real(*v)).collect()));
            for key in [b"Resources".as_slice(), b"Filter", b"DecodeParms"] {
                if let Some(v) = d.get(key) {
                    form.set(key.to_vec(), v.clone());
                }
            }
            let cell = doc.add(Object::Stream(Stream { dict: form, raw: s.raw.clone() }));
            let name = fresh_name(doc, resources, b"XObject", "PcCell");
            add_resource(doc, resources, b"XObject", name.clone(), Object::Ref(cell));
            Some(Drawn { matrix, paint: Paint::Tiles { name, bbox, step } })
        }
        Object::Dict(d) => {
            if int(doc, d, b"PatternType") != Some(2) {
                return None;
            }
            let shading = d.get(b"Shading")?.clone();
            let matrix = numbers::<6>(doc, d, b"Matrix").map(Matrix).unwrap_or_default();
            let name = fresh_name(doc, resources, b"Shading", "PcShade");
            add_resource(doc, resources, b"Shading", name.clone(), shading);
            Some(Drawn { matrix, paint: Paint::Shading { name } })
        }
        _ => None,
    }
}

/// The points a path operator names (`re` by its four corners).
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

/// The source text of `path`, one operator a line.
fn path_text(data: &[u8], path: &[&Op]) -> Option<Vec<u8>> {
    let mut text = Vec::new();
    for op in path {
        text.extend_from_slice(data.get(op.span.clone())?);
        text.push(b'\n');
    }
    Some(text)
}

/// What follows the fill of `paint`: the stroke of a fill-and-stroke, and a clip set with it.
fn after_fill(text: &[u8], paint: &[u8], clip: Option<&[u8]>) -> Vec<u8> {
    let mut out = Vec::new();
    match paint {
        b"B" | b"B*" => {
            out.extend_from_slice(text);
            out.extend_from_slice(b"S\n");
        }
        b"b" | b"b*" => {
            out.extend_from_slice(text);
            out.extend_from_slice(b"s\n");
        }
        _ => {}
    }
    if let Some(clip) = clip {
        out.extend_from_slice(text);
        out.extend_from_slice(clip);
        out.extend_from_slice(b" n\n");
    }
    out
}

/// The replacement for `path` filled (`paint`) with pattern `drawn` under `ctm`.
fn redraw(data: &[u8], path: &[&Op], paint: &[u8], clip: Option<&[u8]>, ctm: &Matrix, drawn: &Drawn) -> Option<Vec<u8>> {
    let inverse = ctm.invert()?;
    let to_pattern = ctm.then(&drawn.matrix.invert()?);
    let mut bounds = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for op in path {
        for (x, y) in points(op)? {
            let (x, y) = to_pattern.apply(x, y);
            bounds = [bounds[0].min(x), bounds[1].min(y), bounds[2].max(x), bounds[3].max(y)];
        }
    }
    if !bounds.iter().all(|v| v.is_finite()) || bounds[0] > bounds[2] {
        return None;
    }
    let text = path_text(data, path)?;
    let mut body = String::new();
    match &drawn.paint {
        Paint::Shading { name } => body.push_str(&format!("/{} sh\n", String::from_utf8_lossy(name))),
        Paint::Tiles { name, bbox, step } => {
            let name = String::from_utf8_lossy(name);
            // The cells (i, j), at (i·XStep, j·YStep), whose box overlaps the path's (not those
            // that only touch it: a background's cell is exactly the page).
            let range = |lo: f64, hi: f64, b0: f64, b1: f64, s: f64| (((lo - b1) / s + EDGE).ceil(), ((hi - b0) / s - EDGE).floor());
            let (i0, i1) = range(bounds[0], bounds[2], bbox[0].min(bbox[2]), bbox[0].max(bbox[2]), step.0);
            let (j0, j1) = range(bounds[1], bounds[3], bbox[1].min(bbox[3]), bbox[1].max(bbox[3]), step.1);
            if (i1 - i0 + 1.0) * (j1 - j0 + 1.0) > MAX_TILES as f64 {
                return None;
            }
            // A path that meets no cell is filled with nothing.
            if i1 >= i0 && j1 >= j0 {
                for i in i0 as i64..=i1 as i64 {
                    for j in j0 as i64..=j1 as i64 {
                        if i == 0 && j == 0 {
                            body.push_str(&format!("/{name} Do\n"));
                        } else {
                            let (x, y) = (number(i as f64 * step.0), number(j as f64 * step.1));
                            body.push_str(&format!("q 1 0 0 1 {x} {y} cm /{name} Do Q\n"));
                        }
                    }
                }
            }
        }
    }
    let rule: &[u8] = if paint.ends_with(b"*") { b"W*" } else { b"W" };
    let mut out = b"q\n".to_vec();
    out.extend_from_slice(&text);
    out.extend_from_slice(rule);
    out.extend_from_slice(b" n\n");
    out.extend_from_slice(matrix_text(&inverse).as_bytes());
    out.extend_from_slice(matrix_text(&drawn.matrix).as_bytes());
    out.extend_from_slice(body.as_bytes());
    out.extend_from_slice(b"Q\n");
    out.extend_from_slice(&after_fill(&text, paint, clip));
    Some(out)
}

/// Content stream `data` with each fill by a coloured tiling or shading pattern of `resources`
/// drawn out, the resources it needs added to `resources`; `None` when it has no such fill.
pub(crate) fn rebase(doc: &mut Document, resources: &mut Dict, data: &[u8]) -> Option<Vec<u8>> {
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
    let mut state = State { ctm: Matrix::IDENTITY, pattern_space: false, pattern: None };
    let mut drawn: HashMap<Vec<u8>, Option<Drawn>> = HashMap::new();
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
                if let Some(name) = &state.pattern
                    && !tangled
                    && !path.is_empty()
                {
                    let pattern = drawn.entry(name.clone()).or_insert_with(|| draw_out(doc, resources, name));
                    if let Some(pattern) = pattern
                        && let Some(text) = redraw(data, &path, op.op.as_slice(), clip, &state.ctm, pattern)
                    {
                        edits.push((start..op.span.end, text));
                    }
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
            b"q" => stack.push(state.clone()),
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
                state.pattern = None;
            }
            b"scn" => state.pattern = op.last_name().filter(|_| state.pattern_space).map(<[u8]>::to_vec),
            b"sc" => state.pattern = None,
            b"g" | b"rg" | b"k" => {
                state.pattern_space = false;
                state.pattern = None;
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

/// [`rebase`] for every form XObject of `doc`, in place (the same object numbers; a form's
/// resources become its own). Returns how many were rewritten.
pub(crate) fn rebase_forms(doc: &mut Document) -> usize {
    let forms: Vec<_> = doc
        .scan_objects()
        .filter_map(|(r, o)| {
            let Object::Stream(s) = o.as_ref() else { return None };
            let subtype = s.dict.get(b"Subtype").map(|v| doc.resolve(v));
            (subtype.as_ref().and_then(|v| v.as_name()) == Some(b"Form".as_slice())).then(|| (r, s.clone()))
        })
        .collect();
    let mut n = 0;
    for (r, s) in forms {
        let Ok(data) = s.decoded_within(MAX_FORM) else { continue };
        let mut resources = s.dict.get(b"Resources").and_then(|v| doc.resolve(v).as_dict().cloned()).unwrap_or_default();
        let Some(new) = rebase(doc, &mut resources, &data) else { continue };
        let mut dict = s.dict.clone();
        dict.remove(b"Length");
        dict.set(b"Resources".to_vec(), Object::Dict(resources));
        doc.set(r, Object::Stream(Stream::flate(dict, &new)));
        n += 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A document whose resources hold `/p0`, a coloured tiling pattern with matrix `matrix`, a
    /// 100 x 50 cell and steps `step`, and `/u0`, an uncoloured one.
    fn setup(matrix: &str, step: (f64, f64)) -> (Document, Dict) {
        let mut doc = Document::new_empty();
        let mut d = Dict::new();
        d.set(b"PatternType".to_vec(), Object::Int(1));
        d.set(b"PaintType".to_vec(), Object::Int(1));
        d.set(b"BBox".to_vec(), Object::Array([0.0, 0.0, 100.0, 50.0].iter().map(|v| Object::Real(*v)).collect()));
        d.set(b"XStep".to_vec(), Object::Real(step.0));
        d.set(b"YStep".to_vec(), Object::Real(step.1));
        let m: Vec<Object> = matrix.split_whitespace().map(|v| Object::Real(v.parse().unwrap())).collect();
        d.set(b"Matrix".to_vec(), Object::Array(m));
        let mut u = d.clone();
        u.set(b"PaintType".to_vec(), Object::Int(2));
        let p0 = doc.add(Object::Stream(Stream::flate(d, b"1 0 0 rg 0 0 100 50 re f")));
        let u0 = doc.add(Object::Stream(Stream::flate(u, b"0 0 100 50 re f")));
        let mut patterns = Dict::new();
        patterns.set(b"p0".to_vec(), Object::Ref(p0));
        patterns.set(b"u0".to_vec(), Object::Ref(u0));
        let mut resources = Dict::new();
        resources.set(b"Pattern".to_vec(), Object::Dict(patterns));
        (doc, resources)
    }

    fn run(doc: &mut Document, resources: &mut Dict, content: &str) -> Option<String> {
        rebase(doc, resources, content.as_bytes()).map(|v| String::from_utf8(v).unwrap())
    }

    /// The transformation at each `Do` of `content`.
    fn placements(content: &str) -> Vec<Matrix> {
        let mut ctm = Matrix::IDENTITY;
        let mut stack = Vec::new();
        let mut out = Vec::new();
        for op in pdfcraft_content::parse(content.as_bytes()).ops {
            match op.op.as_slice() {
                b"q" => stack.push(ctm),
                b"Q" => ctm = stack.pop().unwrap(),
                b"cm" => ctm = Matrix::from_operands(&op.operands).unwrap().then(&ctm),
                b"Do" => out.push(ctm),
                _ => {}
            }
        }
        out
    }

    fn close(a: &Matrix, b: &Matrix) -> bool {
        a.0.iter().zip(b.0).all(|(x, y)| (x - y).abs() < 1e-4)
    }

    #[test]
    fn a_background_pattern_is_drawn_where_its_matrix_puts_it() {
        // WeasyPrint's page background: a cell the size of the fill, filled under a scale and a
        // flip, the pattern's matrix putting it back on the whole page.
        let (mut doc, mut resources) = setup("0.5 0 0 -0.5 0 100", (100.0, 50.0));
        let content = "1 0 0 -1 0 100 cm 0.5 0 0 0.5 0 0 cm q /Pattern cs /p0 scn 0 0 100 50 re f Q 0 0 1 rg 1 1 2 2 re f";
        let out = run(&mut doc, &mut resources, content).expect("drawn out");
        let at = placements(&out);
        assert_eq!(at.len(), 1, "one cell covers the fill: {out}");
        assert!(
            close(&at[0], &Matrix([0.5, 0.0, 0.0, -0.5, 0.0, 100.0])),
            "the cell at the pattern's matrix, not under the page's scale: {:?}",
            at[0]
        );
        assert!(out.contains("W n"), "the path clips the cell: {out}");
        assert!(out.ends_with("0 0 1 rg 1 1 2 2 re f"), "the rest is untouched: {out}");
        let xobjects = resources.get(b"XObject").and_then(|x| x.as_dict()).expect("the cell is a resource");
        let cell = xobjects.iter().next().map(|(_, v)| doc.resolve(v)).unwrap();
        let Object::Stream(s) = cell.as_ref() else { panic!("{cell:?}") };
        assert_eq!(s.decoded().unwrap(), b"1 0 0 rg 0 0 100 50 re f", "the cell keeps its content");
    }

    #[test]
    fn a_fill_wider_than_the_cell_repeats_it() {
        let (mut doc, mut resources) = setup("1 0 0 1 0 0", (100.0, 50.0));
        let out = run(&mut doc, &mut resources, "/Pattern cs /p0 scn 0 0 250 50 re f").expect("drawn out");
        let xs: Vec<f64> = placements(&out).iter().map(|m| m.0[4]).collect();
        assert!(xs.len() >= 3, "cells across 250 points: {out}");
        assert!(xs.iter().any(|x| *x >= 200.0) && xs.iter().any(|x| *x <= 0.0), "{xs:?}");
    }

    #[test]
    fn other_fills_are_left_as_they_are() {
        let (mut doc, mut resources) = setup("1 0 0 1 0 0", (100.0, 50.0));
        // A colour, an uncoloured pattern, and a pattern colour that ended with its q block.
        assert_eq!(run(&mut doc, &mut resources, "2 0 0 2 0 0 cm 1 0 0 rg 0 0 10 10 re f"), None);
        assert_eq!(run(&mut doc, &mut resources, "/Pattern cs 1 0 0 /u0 scn 0 0 10 10 re f"), None);
        assert_eq!(run(&mut doc, &mut resources, "q /Pattern cs /p0 scn Q 0 0 10 10 re f"), None);
    }

    #[test]
    fn fill_and_stroke_and_clip_keep_their_parts() {
        let (mut doc, mut resources) = setup("1 0 0 1 0 0", (100.0, 50.0));
        let out = run(&mut doc, &mut resources, "2 0 0 2 5 5 cm /Pattern cs /p0 scn 0 0 10 10 re W* B*").expect("drawn out");
        assert!(out.contains("W* n"), "{out}");
        assert!(out.contains("re\nS\n"), "the stroke after the fill: {out}");
        assert!(out.trim_end().ends_with("W* n"), "the clip after the paint: {out}");
    }
}
