//! Booklets: saddle stitch (one nested signature) and perfect binding (signatures gathered in
//! order), two pages a sheet side, printed both sides and turned on the short edge.

use crate::geometry::{OPEN, PageGeometry, Placed, Slot, place};
use crate::marks::{Drawn, crop_marks, fold_marks};
use crate::{Binding, Common, ImposeError, Imposed, Report, Scale, Sheet, invalid, to_mm};

/// The most sheets folded into one signature.
pub const MAX_SHEETS_PER_SIGNATURE: usize = 32;
/// The most creep per sheet, in points (a few tenths of a millimetre is usual).
pub const MAX_CREEP: f64 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BookletMethod {
    /// Every sheet nested into one signature and stitched through the fold.
    #[default]
    Saddle,
    /// Signatures of this many sheets (4 pages each), gathered in order and glued at the spine.
    Perfect { sheets_per_signature: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Booklet {
    pub method: BookletMethod,
    pub binding: Binding,
    /// Points each sheet's pages move toward the fold per sheet from the outside of its
    /// signature, so the fore-edge margins match after trimming.
    pub creep: f64,
    /// Space between the two pages of a spread, in points: 0 for a saddle stitch, the grind-off
    /// for a perfect binding.
    pub spine_gap: f64,
}

/// Spread order for one signature of `n` pages (a multiple of 4): each sheet's front and back,
/// as (left, right) 0-based positions in the signature, left binding.
pub(crate) fn signature_sides(n: usize) -> Vec<[(usize, usize); 2]> {
    (0..n / 4).map(|k| [(n - 1 - 2 * k, 2 * k), (2 * k + 1, n - 2 - 2 * k)]).collect()
}

/// The page count of each signature, padded with blanks.
fn signatures(method: BookletMethod, pages: usize) -> Result<Vec<usize>, ImposeError> {
    let padded = pages.div_ceil(4) * 4;
    match method {
        BookletMethod::Saddle => Ok(vec![padded]),
        BookletMethod::Perfect { sheets_per_signature: s } => {
            if !(1..=MAX_SHEETS_PER_SIGNATURE).contains(&s) {
                return Err(invalid(format!("a signature has 1 to {MAX_SHEETS_PER_SIGNATURE} sheets")));
            }
            let full = s * 4;
            let mut out = vec![full; padded / full];
            if padded % full != 0 {
                out.push(padded % full);
            }
            Ok(out)
        }
    }
}

pub(crate) fn layout(geo: &[PageGeometry], pages: &[usize], c: &Common, sheet: (f64, f64), b: &Booklet) -> Result<Imposed, ImposeError> {
    if !(b.creep.is_finite() && (0.0..=MAX_CREEP).contains(&b.creep)) {
        return Err(invalid("creep must be 0 to 10 pt (3.5 mm) a sheet"));
    }
    if !(b.spine_gap.is_finite() && (0.0..=crate::mm(50.0)).contains(&b.spine_gap)) {
        return Err(invalid("the spine gap must be 0 to 50 mm"));
    }
    let sigs = signatures(b.method, pages.len())?;
    // Every page is placed in a cell the size of the largest trim.
    let (w, h) = pages.iter().map(|&p| geo[p].trim_size()).fold((0.0f64, 0.0f64), |a, s| (a.0.max(s.0), a.1.max(s.1)));
    let m = c.margins;
    let (aw, ah) = (sheet.0 - m.left - m.right, sheet.1 - m.bottom - m.top);
    let room = c.marks.room();
    let s = match c.scale {
        Scale::Actual => 1.0,
        Scale::Percent(p) => p / 100.0,
        // The spread and its outer bleed, scaled together, fill the sheet less the marks' room.
        Scale::Fit => ((aw - 2.0 * room - b.spine_gap) / (2.0 * (w + c.bleed))).min((ah - 2.0 * room) / (h + 2.0 * c.bleed)),
    };
    if !(s.is_finite() && s > 0.0) {
        return Err(invalid("the spread doesn't fit on the sheet"));
    }
    let (pw, ph) = (w * s, h * s);
    let (spread_w, spread_h) = (2.0 * pw + b.spine_gap, ph);
    if spread_w > aw + 1e-6 || spread_h > ah + 1e-6 {
        return Err(invalid(format!(
            "the spread ({:.1} × {:.1} mm) doesn't fit in the sheet's printable area ({:.1} × {:.1} mm): choose a larger sheet, smaller margins or scale fit",
            to_mm(spread_w),
            to_mm(spread_h),
            to_mm(aw),
            to_mm(ah)
        )));
    }
    let x0 = m.left + (aw - spread_w) / 2.0;
    let y0 = m.bottom + (ah - spread_h) / 2.0;
    let fold = x0 + pw + b.spine_gap / 2.0;
    let block = [x0, y0, x0 + spread_w, y0 + spread_h];
    let innermost = sigs.iter().map(|n| n / 4).max().unwrap_or(1).saturating_sub(1) as f64 * b.creep;
    if innermost >= pw / 4.0 {
        return Err(invalid("the creep moves the innermost pages more than a quarter of their width"));
    }
    let left =
        Slot { cell: [x0, y0, x0 + pw, y0 + ph], quarter: 0, align: (1.0, 0.5), scale: s, fill: c.fit_pages, limit: [-OPEN, -OPEN, fold, OPEN] };
    let right = Slot { cell: [x0 + pw + b.spine_gap, y0, x0 + spread_w, y0 + ph], align: (0.0, 0.5), limit: [fold, -OPEN, OPEN, OPEN], ..left };

    let mut report = Report { sheet, slots_per_side: 2, scale: s, signatures: sigs.len(), ..Report::default() };
    let mut sheets = Vec::new();
    let mut base = 0;
    let mut shrunk = false;
    for n in sigs {
        for (k, sides) in signature_sides(n).into_iter().enumerate() {
            let shift = k as f64 * b.creep;
            for (l, r) in sides {
                let (l, r) = if b.binding == Binding::Right { (r, l) } else { (l, r) };
                let mut placed: Vec<Placed> = Vec::new();
                for (pos, slot, toward) in [(l, left, 1.0), (r, right, -1.0)] {
                    let Some(&page) = pages.get(base + pos) else {
                        report.blank_slots += 1;
                        continue;
                    };
                    let moved = Slot { cell: [slot.cell[0] + toward * shift, slot.cell[1], slot.cell[2] + toward * shift, slot.cell[3]], ..slot };
                    if let Some(p) = place(page, &geo[page], &moved, c.bleed) {
                        shrunk |= p.shrunk;
                        placed.push(p);
                    }
                }
                sheets.push(finish(sheet, &placed, c, fold, block, &mut report));
            }
        }
        base += n;
    }
    if shrunk {
        report.warnings.push("some pages are larger than the others and were shrunk to fit their place on the spread".into());
    }
    Ok(Imposed { sheets, report })
}

fn finish(sheet: (f64, f64), placed: &[Placed], c: &Common, fold: f64, block: [f64; 4], report: &mut Report) -> Sheet {
    let visible: Vec<[f64; 4]> = placed.iter().map(|p| p.visible).collect();
    // Crop marks go around the spread's outer corners: the fold isn't cut.
    let mut drawn = Drawn::default();
    let bleed = c.bleed * report.scale;
    crop_marks(&mut drawn, &c.marks, bleed, &[block], &visible, sheet);
    fold_marks(&mut drawn, &c.marks, bleed, fold, block, &visible, sheet);
    if drawn.clipped && !report.warnings.iter().any(|w| w.starts_with("marks")) {
        report.warnings.push("marks run off the sheet: widen the sheet or reduce the margins".into());
    }
    Sheet {
        size: sheet,
        placed: placed.iter().map(|p| p.placement).collect(),
        reg_lines: drawn.lines,
        reg_weight: c.marks.weight,
        ..Sheet::default()
    }
}
