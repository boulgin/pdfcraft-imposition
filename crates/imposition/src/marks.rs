//! Crop and fold marks, in registration colour.

use crate::{ImposeError, invalid, mm};

/// Printer's marks drawn on the press sheet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Marks {
    /// Crop (trim) marks at every corner of every finished page, where no picture is.
    pub crop: bool,
    /// Booklets: a mark at each end of the fold.
    pub fold: bool,
    /// Distance from the trim edge to the start of a mark, in points. Marks never start inside
    /// the bleed, so the larger of this and the bleed is used.
    pub offset: f64,
    /// Length of a mark, in points.
    pub length: f64,
    /// Line weight, in points.
    pub weight: f64,
}

impl Default for Marks {
    fn default() -> Self {
        Marks { crop: true, fold: true, offset: mm(3.0), length: mm(5.0), weight: 0.25 }
    }
}

impl Marks {
    /// No marks at all.
    pub fn none() -> Self {
        Marks { crop: false, fold: false, ..Marks::default() }
    }

    pub(crate) fn check(&self) -> Result<(), ImposeError> {
        if !(self.offset.is_finite() && (0.0..=mm(30.0)).contains(&self.offset)) {
            return Err(invalid("the mark offset must be 0 to 30 mm"));
        }
        if !(self.length.is_finite() && (mm(1.0)..=mm(30.0)).contains(&self.length)) {
            return Err(invalid("the mark length must be 1 to 30 mm"));
        }
        if !(self.weight.is_finite() && (0.05..=4.0).contains(&self.weight)) {
            return Err(invalid("the mark weight must be 0.05 to 4 pt"));
        }
        Ok(())
    }

    pub(crate) fn any(&self) -> bool {
        self.crop || self.fold
    }

    /// How far past the trim the marks and the bleed reach on the sheet, `bleed` being the
    /// bleed there (already scaled with the page).
    pub(crate) fn reach(&self, bleed: f64) -> f64 {
        if self.any() { self.offset.max(bleed) + self.length } else { bleed }
    }

    /// The room the marks need past the trim whatever the bleed, for fitting: the bleed itself
    /// scales with the page and is counted with it.
    pub(crate) fn room(&self) -> f64 {
        if self.any() { self.offset + self.length } else { 0.0 }
    }
}

const EPS: f64 = 0.01;

/// Does the segment `l` run over any of `areas` (edges included)?
fn obstructed(l: [f64; 4], areas: &[[f64; 4]]) -> bool {
    let (x0, x1) = (l[0].min(l[2]), l[0].max(l[2]));
    let (y0, y1) = (l[1].min(l[3]), l[1].max(l[3]));
    areas.iter().any(|r| {
        // Overlap of the segment's span with the area on each axis; a mark touching an area's
        // edge along its length would print on the cut, so edges count.
        let ox = x1.min(r[2] + EPS) - x0.max(r[0] - EPS);
        let oy = y1.min(r[3] + EPS) - y0.max(r[1] - EPS);
        // Along its length it must overlap by more than the tolerance: a mark that only starts
        // where an area ends (its own bleed) is clear of it.
        if x1 - x0 >= y1 - y0 { ox > 2.0 * EPS && oy >= 0.0 } else { oy > 2.0 * EPS && ox >= 0.0 }
    })
}

/// Cut `l` to the sheet; `None` when nothing of it is left. The flag says it was cut.
fn on_sheet(l: [f64; 4], sheet: (f64, f64)) -> Option<([f64; 4], bool)> {
    let c = |v: f64, max: f64| v.clamp(0.0, max);
    let cut = [c(l[0], sheet.0), c(l[1], sheet.1), c(l[2], sheet.0), c(l[3], sheet.1)];
    let len = (cut[2] - cut[0]).abs() + (cut[3] - cut[1]).abs();
    (len > 1.0).then_some((cut, cut != l))
}

/// Marks for a sheet: lines and whether any was cut by the sheet's edge.
#[derive(Default)]
pub(crate) struct Drawn {
    pub lines: Vec<[f64; 4]>,
    pub clipped: bool,
}

impl Drawn {
    fn push(&mut self, l: [f64; 4], visible: &[[f64; 4]], sheet: (f64, f64)) {
        if obstructed(l, visible) {
            return;
        }
        let Some((l, cut)) = on_sheet(l, sheet) else {
            self.clipped = true;
            return;
        };
        self.clipped |= cut;
        let same = |a: &[f64; 4]| a.iter().zip(l.iter()).all(|(p, q)| (p - q).abs() < EPS);
        if !self.lines.iter().any(same) {
            self.lines.push(l);
        }
    }
}

/// Crop marks at the corners of `trims`, kept off every `visible` picture.
pub(crate) fn crop_marks(drawn: &mut Drawn, marks: &Marks, bleed: f64, trims: &[[f64; 4]], visible: &[[f64; 4]], sheet: (f64, f64)) {
    if !marks.crop {
        return;
    }
    let (off, len) = (marks.offset.max(bleed), marks.length);
    for t in trims {
        for (x, dx) in [(t[0], -1.0), (t[2], 1.0)] {
            for (y, dy) in [(t[1], -1.0), (t[3], 1.0)] {
                drawn.push([x + dx * off, y, x + dx * (off + len), y], visible, sheet);
                drawn.push([x, y + dy * off, x, y + dy * (off + len)], visible, sheet);
            }
        }
    }
}

/// Fold marks: a vertical line at `x` above and below `block` (the spread's trim).
pub(crate) fn fold_marks(drawn: &mut Drawn, marks: &Marks, bleed: f64, x: f64, block: [f64; 4], visible: &[[f64; 4]], sheet: (f64, f64)) {
    if !marks.fold {
        return;
    }
    let (off, len) = (marks.offset.max(bleed), marks.length);
    drawn.push([x, block[3] + off, x, block[3] + off + len], visible, sheet);
    drawn.push([x, block[1] - off, x, block[1] - off - len], visible, sheet);
}
