//! Mirror into the bleed (fork feature): fill the band between a page's trim box and bleed box
//! with the page's own picture reflected across the trim edges, as prepress tools make bleed for a
//! layout that has none. The page's content is drawn once more per side (and corner) as a form
//! XObject, reflected and clipped to that band; nothing inside the trim changes.

use pdfcraft_cos::{Dict, Document, Object, Stream};

use crate::boxes::page_boxes;
use crate::{OrganizeError, check, walk};

/// How far a band reaches past its edges, in user-space units.
const SEAM: f64 = 0.3;

fn real(v: f64) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

/// The bands of the bleed round `trim` within `bleed`, each with the reflection that fills it:
/// (clip rectangle, matrix), in user space.
pub(crate) fn bands(trim: [f64; 4], bleed: [f64; 4]) -> Vec<([f64; 4], [f64; 6])> {
    let [t0, t1, t2, t3] = trim;
    let [b0, b1, b2, b3] = bleed;
    let x = |at: f64| [-1.0, 0.0, 0.0, 1.0, 2.0 * at, 0.0];
    let y = |at: f64| [1.0, 0.0, 0.0, -1.0, 0.0, 2.0 * at];
    let xy = |ax: f64, ay: f64| [-1.0, 0.0, 0.0, -1.0, 2.0 * ax, 2.0 * ay];
    let all = [
        ([b0, t1, t0, t3], x(t0)),
        ([t2, t1, b2, t3], x(t2)),
        ([t0, b1, t2, t1], y(t1)),
        ([t0, t3, t2, b3], y(t3)),
        ([b0, b1, t0, t1], xy(t0, t1)),
        ([t2, b1, b2, t1], xy(t2, t1)),
        ([b0, t3, t0, b3], xy(t0, t3)),
        ([t2, t3, b2, b3], xy(t2, t3)),
    ];
    // Each band reaches a hair (0.3 pt) past its edges: the reflection there matches what it
    // covers, and abutting clips would otherwise leave a light seam on the cut line.
    all.into_iter()
        .filter(|(r, _)| r[2] - r[0] > 0.001 && r[3] - r[1] > 0.001)
        .map(|(r, m)| ([r[0] - SEAM, r[1] - SEAM, r[2] + SEAM, r[3] + SEAM], m))
        .collect()
}

/// Fill the bleed of `pages` (0-based) with their picture mirrored across the trim edges. A page
/// whose bleed box is its trim box is left as it is.
pub fn mirror_bleed(doc: &mut Document, pages: &[usize]) -> Result<(), OrganizeError> {
    let all = walk(doc)?;
    check(pages, all.len())?;
    let boxes = page_boxes(doc)?;
    for &i in pages {
        let [_, _, bleed, trim, _] = boxes[i];
        let bands = bands(trim, bleed);
        if bands.is_empty() {
            continue;
        }
        let (page, inherited) = all[i].clone();
        let own = doc.get(page).as_dict().cloned().unwrap_or_default();
        let content = match own.get(b"Contents") {
            Some(c) => crate::prune::content_bytes(doc, c).map_err(|e| OrganizeError::Invalid(format!("page {} content: {e}", i + 1)))?.0,
            None => continue,
        };
        // The page's resources as it uses them (its own or inherited), shallow: the entries keep
        // referring to the same fonts and images.
        let resources = inherited.get(b"Resources").map(|r| doc.resolve(r).as_dict().cloned().unwrap_or_default()).unwrap_or_default();
        let mut fd = Dict::new();
        fd.set(b"Type".to_vec(), Object::name("XObject"));
        fd.set(b"Subtype".to_vec(), Object::name("Form"));
        // Only the finished page is reflected, never what lies outside it.
        fd.set(b"BBox".to_vec(), Object::Array(trim.iter().map(|v| Object::Real(*v)).collect()));
        fd.set(b"Resources".to_vec(), Object::Dict(resources.clone()));
        let form = doc.add(Object::Stream(Stream::flate(fd, &content)));
        let name = format!("PCBleed{}", form.num);
        let mut ops = String::from("Q\nq\n");
        for (r, m) in &bands {
            ops.push_str(&format!(
                "q {} {} {} {} re W n {} {} {} {} {} {} cm /{name} Do Q\n",
                real(r[0]),
                real(r[1]),
                real(r[2] - r[0]),
                real(r[3] - r[1]),
                real(m[0]),
                real(m[1]),
                real(m[2]),
                real(m[3]),
                real(m[4]),
                real(m[5])
            ));
        }
        ops.push_str("Q\n");
        // The page's own content runs inside q … Q, so whatever state it leaves the reflections
        // start clean.
        let open = doc.add(Object::Stream(Stream::flate(Dict::new(), b"q\n")));
        let close = doc.add(Object::Stream(Stream::flate(Dict::new(), ops.as_bytes())));
        let mut contents = vec![Object::Ref(open)];
        match own.get(b"Contents").map(|c| doc.resolve(c)) {
            Some(c) if c.as_array().is_some() => contents.extend(c.as_array().cloned().unwrap_or_default()),
            _ => {
                if let Some(c) = own.get(b"Contents") {
                    contents.push(c.clone());
                }
            }
        }
        contents.push(Object::Ref(close));
        let mut xobjects = resources.get(b"XObject").map(|x| doc.resolve(x).as_dict().cloned().unwrap_or_default()).unwrap_or_default();
        xobjects.set(name.into_bytes(), Object::Ref(form));
        let mut page_resources = resources;
        page_resources.set(b"XObject".to_vec(), Object::Dict(xobjects));
        doc.update_dict(page, |d| {
            d.set(b"Contents".to_vec(), Object::Array(contents));
            d.set(b"Resources".to_vec(), Object::Dict(page_resources));
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(m: [f64; 6], p: (f64, f64)) -> (f64, f64) {
        (m[0] * p.0 + m[2] * p.1 + m[4], m[1] * p.0 + m[3] * p.1 + m[5])
    }

    #[test]
    fn each_band_shows_the_picture_just_inside_its_edge() {
        let trim = [10.0, 10.0, 110.0, 210.0];
        let bleed = [0.0, 0.0, 120.0, 220.0];
        let bands = bands(trim, bleed);
        assert_eq!(bands.len(), 8, "four sides and four corners");
        for (r, m) in bands {
            // The middle of the band maps inside the trim, as far in as it lies out.
            let r = [r[0] + SEAM, r[1] + SEAM, r[2] - SEAM, r[3] - SEAM];
            let mid = ((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0);
            let (x, y) = apply(m, mid);
            assert!(x > trim[0] && x < trim[2] && y > trim[1] && y < trim[3], "{r:?} mirrors to ({x}, {y})");
            let inside = |v: f64, lo: f64, hi: f64| (v - lo).min(hi - v);
            assert!(inside(x, trim[0], trim[2]).min(inside(y, trim[1], trim[3])) <= 10.0 + 1e-9, "it reflects the edge, not the middle");
        }
        assert!(super::bands(trim, trim).is_empty(), "no bleed, nothing to fill");
    }
}
