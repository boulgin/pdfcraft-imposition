//! pdfcraft-imposition — prepress imposition (layer L4, beside `pdfcraft-print`).
//!
//! Where `pdfcraft-print` lays pages out the way a desktop Print dialog does (fit to the paper,
//! a fixed unprintable margin), this crate lays out *finished pages* on *press sheets*:
//!
//! - [`Booklet`]: saddle-stitched booklets and perfect-bound books in signatures, left or right
//!   binding, creep compensation and a spine gap;
//! - [`NUp`]: different pages in a grid (cols × rows), five page orders including cut & stack;
//! - [`StepRepeat`]: one page repeated to fill the sheet (business cards, labels), optionally
//!   front and back for work & turn or work & tumble.
//!
//! Every layout positions each page's **trim box** exactly, shows up to [`Common::bleed`] of the
//! picture past it (never over a neighbour), and can draw crop and fold marks in registration
//! colour. The sheets are written with [`pdfcraft_print::write_sheets`], so the pages are
//! placed as vector forms, never rasterised.
//!
//! All lengths are PDF points (1/72 in); [`mm`] converts.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod booklet;
mod geometry;
mod grid;
mod marks;
mod paper;

pub use booklet::{Booklet, BookletMethod, MAX_SHEETS_PER_SIGNATURE};
pub use geometry::{PageGeometry, page_geometry};
pub use grid::{Flip, NUp, Order, Rotate, StepRepeat};
pub use marks::Marks;
pub use paper::{SHEETS, parse_length, sheet_size};
pub use pdfcraft_print::{Binding, Content, Orientation, Placement, Sheet};

use pdfcraft_cos::Document;

/// Millimetres to points.
pub fn mm(v: f64) -> f64 {
    v * 72.0 / 25.4
}

/// Points to millimetres.
pub fn to_mm(pt: f64) -> f64 {
    pt * 25.4 / 72.0
}

/// The most sheets one job may produce.
pub const MAX_SHEETS: usize = 20_000;
/// The largest sheet side, in points (PDF's own limit, 200 in).
pub const MAX_SHEET_SIDE: f64 = 14_400.0;

#[derive(Debug, thiserror::Error)]
pub enum ImposeError {
    #[error("{0}")]
    Invalid(String),
    #[error("no pages to impose")]
    NoPages,
    #[error(transparent)]
    Print(#[from] pdfcraft_print::PrintError),
}

fn invalid(msg: impl Into<String>) -> ImposeError {
    ImposeError::Invalid(msg.into())
}

/// Margins of the press sheet that nothing is printed in (gripper, tail, sides), in points.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Margins {
    pub left: f64,
    pub bottom: f64,
    pub right: f64,
    pub top: f64,
}

impl Margins {
    pub fn all(v: f64) -> Self {
        Margins { left: v, bottom: v, right: v, top: v }
    }
}

/// How the finished pages are sized on the sheet.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub enum Scale {
    /// 100%: the finished size is the trim size (the prepress default).
    #[default]
    Actual,
    /// A percentage of the trim size.
    Percent(f64),
    /// As large as the layout allows on the sheet's printable area, leaving room for bleed and
    /// marks.
    Fit,
}

/// Settings every layout shares.
#[derive(Clone, Debug, PartialEq)]
pub struct Common {
    /// 0-based source pages, in reading order; empty means every page.
    pub pages: Vec<usize>,
    /// The press sheet, (width, height) in points, as given; see [`Common::orientation`].
    pub sheet: (f64, f64),
    /// `Auto` tries the sheet both ways and keeps the one the layout fits best;
    /// `Portrait`/`Landscape` turn it so its long side is vertical/horizontal.
    pub orientation: Orientation,
    pub margins: Margins,
    /// The most bleed shown past each trim edge, in points: limited by the pages' bleed boxes
    /// (room is kept only for bleed they have) and by half the gutter to a neighbour. 0 places
    /// the pages without bleed.
    pub bleed: f64,
    pub scale: Scale,
    pub marks: Marks,
    /// Position pages by their trim box (`true`, the default) or by the whole visible page.
    pub use_trim_box: bool,
    /// Scale every page to the job's common size (the largest page's), so pages a little smaller
    /// or larger than the rest fill their place instead of leaving white round them.
    pub fit_pages: bool,
    /// Which annotations print, as in `pdfcraft-print`.
    pub content: Content,
}

impl Default for Common {
    fn default() -> Self {
        Common {
            pages: Vec::new(),
            sheet: (mm(320.0), mm(450.0)),
            orientation: Orientation::Auto,
            margins: Margins::all(mm(5.0)),
            bleed: mm(3.0),
            scale: Scale::Actual,
            marks: Marks::default(),
            use_trim_box: true,
            fit_pages: false,
            content: Content::Document,
        }
    }
}

/// One imposition.
#[derive(Clone, Debug, PartialEq)]
pub enum Job {
    Booklet(Booklet),
    NUp(NUp),
    StepRepeat(StepRepeat),
}

/// What a layout made, for the caller to show or report.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Report {
    /// Sheet sides in the output (each a PDF page).
    pub sheets: usize,
    /// The sheet as laid out, after orientation, in points.
    pub sheet: (f64, f64),
    /// Page positions on one sheet side.
    pub slots_per_side: usize,
    /// Positions left blank (padding to whole signatures or sheets).
    pub blank_slots: usize,
    /// The scale the finished pages print at (1 = 100%).
    pub scale: f64,
    /// Booklets: the number of signatures.
    pub signatures: usize,
    /// Whether the pages were turned a quarter turn to fit.
    pub rotated: bool,
    /// Things the user should know: shrunk pages, marks cut off by the sheet edge…
    pub warnings: Vec<String>,
}

/// Sheets and their report.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Imposed {
    pub sheets: Vec<Sheet>,
    pub report: Report,
}

/// Lay out `job` for pages of the given geometry (see [`page_geometry`]).
pub fn layout(pages: &[PageGeometry], common: &Common, job: &Job) -> Result<Imposed, ImposeError> {
    check_common(common)?;
    let selected = selected(common, pages.len())?;
    let pages: Vec<PageGeometry> =
        if common.use_trim_box { pages.to_vec() } else { pages.iter().map(|p| PageGeometry { trim: p.visible(), ..*p }).collect() };
    // Room is kept only for bleed the pages have: asking for 3 mm on pages with none would leave
    // a white frame round every page.
    let available = selected.iter().filter_map(|&p| pages.get(p)).map(PageGeometry::bleed_available).fold(0.0f64, f64::max);
    let common = &Common { bleed: common.bleed.min(available), ..common.clone() };
    let candidates = sheet_candidates(common.sheet, common.orientation, job);
    let mut best: Option<Imposed> = None;
    let mut first_error = None;
    for sheet in candidates {
        let attempt = match job {
            Job::Booklet(b) => booklet::layout(&pages, &selected, common, sheet, b),
            Job::NUp(n) => grid::nup(&pages, &selected, common, sheet, n),
            Job::StepRepeat(s) => grid::step_repeat(&pages, &selected, common, sheet, s),
        };
        match attempt {
            Ok(imposed) => {
                // More pages a side, then fewer sheets, then the first orientation tried.
                let better = best.as_ref().is_none_or(|b| {
                    imposed.report.slots_per_side > b.report.slots_per_side
                        || (imposed.report.slots_per_side == b.report.slots_per_side && imposed.report.scale > b.report.scale + 1e-9)
                });
                if better {
                    best = Some(imposed);
                }
            }
            Err(e) => {
                first_error.get_or_insert(e);
            }
        }
    }
    let mut imposed = match (best, first_error) {
        (Some(b), _) => b,
        (None, Some(e)) => return Err(e),
        (None, None) => return Err(ImposeError::NoPages),
    };
    if imposed.sheets.len() > MAX_SHEETS {
        return Err(invalid(format!("the imposition would make more than {MAX_SHEETS} sheets")));
    }
    imposed.report.sheets = imposed.sheets.len();
    if let Some(w) = size_warning(&pages, &selected, common.fit_pages) {
        imposed.report.warnings.insert(0, w);
    }
    Ok(imposed)
}

/// Impose `doc` and write the press sheets as a new PDF. Encryption is not carried over;
/// callers check the print permission first.
pub fn impose(doc: &Document, common: &Common, job: &Job) -> Result<(Vec<u8>, Report), ImposeError> {
    let geometry = page_geometry(doc);
    let imposed = layout(&geometry, common, job)?;
    let bytes = pdfcraft_print::write_sheets(doc, &imposed.sheets, common.content)?;
    Ok((bytes, imposed.report))
}

/// Pages whose finished size differs from the largest by more than this are named (half a
/// millimetre: export rounding is not a different size).
const SIZE_TOLERANCE: f64 = 72.0 / 25.4 * 0.5;

/// Names the pages (1-based) smaller than the job's largest, which is the size every place on
/// the sheet is made for.
fn size_warning(pages: &[PageGeometry], selected: &[usize], fitted: bool) -> Option<String> {
    let largest =
        selected.iter().filter_map(|&p| pages.get(p)).map(PageGeometry::trim_size).fold((0.0f64, 0.0f64), |a, s| (a.0.max(s.0), a.1.max(s.1)));
    let odd: Vec<usize> = selected
        .iter()
        .filter(|&&p| {
            pages.get(p).is_some_and(|g| {
                let (w, h) = g.trim_size();
                largest.0 - w > SIZE_TOLERANCE || largest.1 - h > SIZE_TOLERANCE
            })
        })
        .map(|p| p + 1)
        .collect();
    if odd.is_empty() {
        return None;
    }
    let mut names: Vec<String> = odd.iter().take(12).map(usize::to_string).collect();
    if odd.len() > 12 {
        names.push(format!("… ({} in all)", odd.len()));
    }
    let size = format!("{:.1} × {:.1} mm", to_mm(largest.0), to_mm(largest.1));
    Some(if fitted {
        format!("Pages of different sizes: {} were scaled to the common size, {size}", names.join(", "))
    } else {
        format!(
            "Pages of different sizes: {} are smaller than the others ({size}) and get white round them; tick \"Scale pages to a common size\" to fill",
            names.join(", ")
        )
    })
}

fn check_common(c: &Common) -> Result<(), ImposeError> {
    let (w, h) = c.sheet;
    if !(w.is_finite() && h.is_finite() && w >= 72.0 && h >= 72.0 && w <= MAX_SHEET_SIDE && h <= MAX_SHEET_SIDE) {
        return Err(invalid("the sheet must be 1 to 200 inches a side"));
    }
    let m = c.margins;
    if [m.left, m.right, m.top, m.bottom].iter().any(|v| !v.is_finite() || *v < 0.0) {
        return Err(invalid("margins must be 0 or more"));
    }
    if m.left + m.right >= w.min(h) || m.top + m.bottom >= w.min(h) {
        return Err(invalid("the margins leave no room on the sheet"));
    }
    if !(c.bleed.is_finite() && (0.0..=mm(20.0)).contains(&c.bleed)) {
        return Err(invalid("bleed must be 0 to 20 mm"));
    }
    match c.scale {
        Scale::Percent(p) if !(p.is_finite() && (1.0..=1000.0).contains(&p)) => return Err(invalid("scale must be 1% to 1000%")),
        _ => {}
    }
    c.marks.check()
}

fn selected(c: &Common, count: usize) -> Result<Vec<usize>, ImposeError> {
    if count == 0 {
        return Err(ImposeError::NoPages);
    }
    if c.pages.is_empty() {
        return Ok((0..count).collect());
    }
    if let Some(p) = c.pages.iter().find(|p| **p >= count) {
        return Err(invalid(format!("page {} is not in the document ({count} pages)", p + 1)));
    }
    Ok(c.pages.clone())
}

/// The sheet sizes to try for `orientation`. Auto tries the sheet as given first.
fn sheet_candidates(sheet: (f64, f64), orientation: Orientation, job: &Job) -> Vec<(f64, f64)> {
    let (short, long) = (sheet.0.min(sheet.1), sheet.0.max(sheet.1));
    match orientation {
        Orientation::Portrait => vec![(short, long)],
        Orientation::Landscape => vec![(long, short)],
        Orientation::Auto if (sheet.0 - sheet.1).abs() < 1e-6 => vec![sheet],
        Orientation::Auto => {
            // A booklet's spread is wide: try landscape first, so a tie keeps it.
            if matches!(job, Job::Booklet(_)) { vec![(long, short), (short, long)] } else { vec![sheet, (sheet.1, sheet.0)] }
        }
    }
}

#[cfg(test)]
mod tests;
