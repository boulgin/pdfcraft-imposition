//! Page boxes in display space, and placing a page's trim box on a sheet.

use pdfcraft_content::Matrix;
use pdfcraft_cos::Document;
use pdfcraft_print::Placement;

/// A source page as imposition sees it, in *display space* (points, origin at the bottom-left of
/// the page as shown, after `/Rotate` and `/UserUnit`, y up).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageGeometry {
    /// The displayed size.
    pub size: (f64, f64),
    /// The finished page: the trim box, or the whole page when it has none.
    pub trim: [f64; 4],
    /// The most picture there is past the trim: the bleed box, or the whole page.
    pub bleed: [f64; 4],
}

impl PageGeometry {
    /// A page with no trim or bleed box: both are the whole page.
    pub fn plain(size: (f64, f64)) -> Self {
        let r = [0.0, 0.0, size.0, size.1];
        PageGeometry { size, trim: r, bleed: r }
    }

    /// The whole displayed page.
    pub fn visible(&self) -> [f64; 4] {
        [0.0, 0.0, self.size.0, self.size.1]
    }

    /// The most bleed the page has past its trim on any side, in points.
    pub fn bleed_available(&self) -> f64 {
        let (b, t) = (self.bleed, self.trim);
        [t[0] - b[0], t[1] - b[1], b[2] - t[2], b[3] - t[3]].into_iter().fold(0.0, f64::max)
    }

    pub fn trim_size(&self) -> (f64, f64) {
        (self.trim[2] - self.trim[0], self.trim[3] - self.trim[1])
    }
}

/// Every page's geometry, in document order.
pub fn page_geometry(doc: &Document) -> Vec<PageGeometry> {
    pdfcraft_model::pages(doc)
        .iter()
        .map(|page| {
            let size = page.display_size(doc);
            let full = [0.0, 0.0, size.0, size.1];
            let to_display = Matrix(page.view_matrix(doc)).invert().unwrap_or_default();
            let read = |key: &[u8]| -> Option<[f64; 4]> {
                let o = doc.resolve(page.dict.get(key)?);
                let a = o.as_array()?;
                let v: Vec<f64> = a.iter().take(4).filter_map(|x| doc.resolve(x).as_f64()).collect();
                let [x0, y0, x1, y1] = v.as_slice() else { return None };
                if ![x0, y0, x1, y1].iter().all(|v| v.is_finite()) {
                    return None;
                }
                let user = [x0.min(*x1), y0.min(*y1), x0.max(*x1), y0.max(*y1)];
                intersect(to_display.bbox(user), full).filter(|r| r[2] - r[0] >= 1.0 && r[3] - r[1] >= 1.0)
            };
            let trim = read(b"TrimBox").unwrap_or(full);
            // The bleed box holds the trim box (ISO 32000-2 §14.11.2); a file where it doesn't
            // still shows its trim.
            let bleed = read(b"BleedBox").map_or(full, |b| union(b, trim));
            PageGeometry { size, trim, bleed }
        })
        .collect()
}

pub(crate) fn intersect(a: [f64; 4], b: [f64; 4]) -> Option<[f64; 4]> {
    let r = [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])];
    (r[2] > r[0] && r[3] > r[1]).then_some(r)
}

pub(crate) fn union(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

/// No limit on a side of [`Slot::limit`].
pub(crate) const OPEN: f64 = f64::INFINITY;

/// Where one finished page goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Slot {
    /// The area (sheet space) the trim box is placed in.
    pub cell: [f64; 4],
    /// Quarter turns counter-clockwise, 0–3.
    pub quarter: u8,
    /// Where in the cell a page smaller than it sits: 0 left/bottom, 0.5 centre, 1 right/top.
    pub align: (f64, f64),
    /// The scale the page is drawn at; a page that would not fit the cell at it is shrunk.
    pub scale: f64,
    /// Scale the page to cover the cell instead (pages of a job made to one size): the sliver
    /// a page of a slightly different shape has past the cell is cut at the cell, as at the trim.
    pub fill: bool,
    /// The visible picture never leaves this (sheet space): half the gutter to a neighbour,
    /// the fold of a spread. [`OPEN`] sides are limited by the bleed alone.
    pub limit: [f64; 4],
}

impl Slot {
    /// The slot as it lands after the sheet is turned over: mirrored across the sheet's
    /// vertical centre line (`tumble` false) or its horizontal one, turned half a turn.
    pub fn mirrored(&self, sheet: (f64, f64), tumble: bool) -> Slot {
        let m = |r: [f64; 4]| if tumble { [r[0], sheet.1 - r[3], r[2], sheet.1 - r[1]] } else { [sheet.0 - r[2], r[1], sheet.0 - r[0], r[3]] };
        let align = if tumble { (self.align.0, 1.0 - self.align.1) } else { (1.0 - self.align.0, self.align.1) };
        Slot {
            cell: m(self.cell),
            quarter: if tumble { (self.quarter + 2) % 4 } else { self.quarter },
            // Alignment is in sheet space, so it mirrors as the cell does; the half turn of a
            // tumbled page doesn't change where its trim box sits.
            align,
            limit: m(self.limit),
            ..*self
        }
    }
}

/// A page as placed: what the sheet draws, where its trim landed and how much shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Placed {
    pub placement: Placement,
    /// The trim box on the sheet.
    pub trim: [f64; 4],
    /// The part of the picture that shows, on the sheet.
    pub visible: [f64; 4],
    /// The page was shrunk to fit its cell.
    pub shrunk: bool,
}

/// Place `g`'s trim box in `slot`, showing up to `bleed` past it: page units, so on the sheet it
/// is scaled with the page and a fitted page keeps its bleed's proportion.
pub(crate) fn place(page: usize, g: &PageGeometry, slot: &Slot, bleed: f64) -> Option<Placed> {
    let t = g.trim;
    let (w, h) = (t[2] - t[0], t[3] - t[1]);
    if !(w > 0.0 && h > 0.0) {
        return None;
    }
    let (rw, rh) = if slot.quarter % 2 == 1 { (h, w) } else { (w, h) };
    let c = slot.cell;
    let (cw, ch) = (c[2] - c[0], c[3] - c[1]);
    let fit = (cw / rw).min(ch / rh);
    let cover = (cw / rw).max(ch / rh);
    // A hair of tolerance, so a page exactly the cell's size isn't reported as shrunk.
    let shrunk = !slot.fill && slot.scale > fit * (1.0 + 1e-6);
    let s = if slot.fill {
        cover
    } else if shrunk {
        fit
    } else {
        slot.scale
    };
    if !(s.is_finite() && s > 0.0) {
        return None;
    }
    let (pw, ph) = (rw * s, rh * s);
    let x = c[0] + (cw - pw) * slot.align.0.clamp(0.0, 1.0);
    let y = c[1] + (ch - ph) * slot.align.1.clamp(0.0, 1.0);
    let [a, b, cc, d, e, f] = match slot.quarter % 4 {
        0 => [s, 0.0, 0.0, s, x, y],
        1 => [0.0, s, -s, 0.0, x + pw, y],
        2 => [-s, 0.0, 0.0, -s, x + pw, y + ph],
        _ => [0.0, -s, s, 0.0, x, y + ph],
    };
    // Move the trim's corner to the origin first.
    let matrix = Matrix([a, b, cc, d, e - a * t[0] - cc * t[1], f - b * t[0] - d * t[1]]);
    // A covering page's finished area is the cell itself.
    let trim = if slot.fill { c } else { [x, y, x + pw, y + ph] };
    let bleed = bleed * s;
    let wanted = [trim[0] - bleed, trim[1] - bleed, trim[2] + bleed, trim[3] + bleed];
    let limited = intersect(wanted, slot.limit)?;
    // What the page has of it: its bleed box, mapped to the sheet.
    let available = matrix.bbox(g.bleed);
    let visible = intersect(limited, available)?;
    let clip = matrix.invert()?.bbox(visible);
    Some(Placed { placement: Placement { page, matrix, clip }, trim, visible, shrunk })
}
