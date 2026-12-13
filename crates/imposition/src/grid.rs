//! Grids of finished pages: n-up (different pages) and step & repeat (one page many times).

use crate::geometry::{OPEN, PageGeometry, Placed, Slot, place};
use crate::marks::{Drawn, crop_marks};
use crate::{Common, ImposeError, Imposed, Report, Scale, Sheet, invalid, to_mm};

/// The most columns, or rows, a grid can have.
pub const MAX_GRID: usize = 99;

/// The order pages fill an n-up grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Order {
    /// Left to right, then top to bottom.
    #[default]
    Rows,
    /// Right to left, then top to bottom.
    RowsReversed,
    /// Top to bottom, then left to right.
    Columns,
    /// Top to bottom, then right to left.
    ColumnsReversed,
    /// Each cell holds a run of consecutive pages through the stack of sheets, so cutting the
    /// stack and piling the cells in order gives the pages in order.
    CutStack,
}

/// Turning the finished pages on the sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Rotate {
    /// Upright.
    #[default]
    None,
    /// A quarter turn when that fits more pages (step & repeat) or larger ones (n-up, fit).
    Auto,
    /// This many quarter turns clockwise (1–3).
    Clockwise(u8),
}

/// How a sheet printed both sides is turned over between them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flip {
    /// Turned over side to side, around its vertical centre line (work & turn).
    Turn,
    /// Turned over head to foot, around its horizontal centre line (work & tumble).
    Tumble,
}

/// Different pages in a grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NUp {
    pub cols: usize,
    pub rows: usize,
    pub order: Order,
    /// Gutter between columns and between rows, in points.
    pub gap: (f64, f64),
    pub rotate: Rotate,
    /// Pages in pairs, front and back (1 and 2, 3 and 4…): each sheet is printed both sides, the
    /// order (cut and stack too) placing the pairs, and each back laid out behind its front for
    /// the sheet turned over this way. `None`: one-sided.
    pub duplex: Option<Flip>,
}

impl Default for NUp {
    fn default() -> Self {
        NUp { cols: 2, rows: 2, order: Order::Rows, gap: (0.0, 0.0), rotate: Rotate::None, duplex: None }
    }
}

/// One page repeated over the sheet.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct StepRepeat {
    /// Columns and rows; `None` fits as many as the sheet takes.
    pub cols: Option<usize>,
    pub rows: Option<usize>,
    pub gap: (f64, f64),
    pub rotate: Rotate,
    /// Pages in pairs, front and back: each pair makes two sheet sides, the back laid out to
    /// back up the front after the sheet is turned over this way. `None`: one side a page.
    pub duplex: Option<Flip>,
}

/// A grid of cells on a sheet.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Grid {
    cols: usize,
    rows: usize,
    /// A cell: the trim at the scale, turned.
    cell: (f64, f64),
    gap: (f64, f64),
    /// Bottom-left of the block.
    origin: (f64, f64),
    quarter: u8,
    scale: f64,
    /// Every page scaled to fill its cell.
    fill: bool,
}

impl Grid {
    fn block(&self) -> (f64, f64) {
        (
            self.cols as f64 * self.cell.0 + self.cols.saturating_sub(1) as f64 * self.gap.0,
            self.rows as f64 * self.cell.1 + self.rows.saturating_sub(1) as f64 * self.gap.1,
        )
    }

    /// Cell (`col`, `row`), row 0 at the top.
    fn slot(&self, col: usize, row: usize) -> Slot {
        let (_, bh) = self.block();
        let x0 = self.origin.0 + col as f64 * (self.cell.0 + self.gap.0);
        let y1 = self.origin.1 + bh - row as f64 * (self.cell.1 + self.gap.1);
        let cell = [x0, y1 - self.cell.1, x0 + self.cell.0, y1];
        // Half the gutter to a neighbour; nothing past the outside of the block but the bleed.
        let limit = [
            if col == 0 { -OPEN } else { cell[0] - self.gap.0 / 2.0 },
            if row + 1 == self.rows { -OPEN } else { cell[1] - self.gap.1 / 2.0 },
            if col + 1 == self.cols { OPEN } else { cell[2] + self.gap.0 / 2.0 },
            if row == 0 { OPEN } else { cell[3] + self.gap.1 / 2.0 },
        ];
        Slot { cell, quarter: self.quarter, align: (0.5, 0.5), scale: self.scale, fill: self.fill, limit }
    }
}

fn check_gap(gap: (f64, f64)) -> Result<(), ImposeError> {
    if [gap.0, gap.1].iter().all(|g| g.is_finite() && (0.0..=crate::mm(100.0)).contains(g)) {
        Ok(())
    } else {
        Err(invalid("gutters must be 0 to 100 mm"))
    }
}

fn check_count(n: usize, what: &str) -> Result<(), ImposeError> {
    if (1..=MAX_GRID).contains(&n) { Ok(()) } else { Err(invalid(format!("{what} must be 1 to {MAX_GRID}"))) }
}

/// Quarter turns counter-clockwise to try for `rotate`.
fn quarters(rotate: Rotate) -> Result<Vec<u8>, ImposeError> {
    match rotate {
        Rotate::None => Ok(vec![0]),
        Rotate::Auto => Ok(vec![0, 1]),
        Rotate::Clockwise(n @ 1..=3) => Ok(vec![4 - n]),
        Rotate::Clockwise(0) => Ok(vec![0]),
        Rotate::Clockwise(_) => Err(invalid("rotation is 0, 90, 180 or 270 degrees")),
    }
}

/// The printable area of `sheet`: (x, y, width, height).
fn area(c: &Common, sheet: (f64, f64)) -> (f64, f64, f64, f64) {
    let m = c.margins;
    (m.left, m.bottom, sheet.0 - m.left - m.right, sheet.1 - m.bottom - m.top)
}

/// A `cols` × `rows` grid of `trim`-sized pages turned `quarter`, centred on the sheet.
fn fixed_grid(c: &Common, sheet: (f64, f64), trim: (f64, f64), dims: (usize, usize), gap: (f64, f64), quarter: u8) -> Result<Grid, ImposeError> {
    let (cols, rows) = dims;
    let (ax, ay, aw, ah) = area(c, sheet);
    let (rw, rh) = if quarter % 2 == 1 { (trim.1, trim.0) } else { trim };
    let room = c.marks.room();
    let s = match c.scale {
        Scale::Actual => 1.0,
        Scale::Percent(p) => p / 100.0,
        Scale::Fit => {
            // The block and its outer bleed, scaled together, fill the sheet less the marks' room.
            let sx = (aw - 2.0 * room - (cols - 1) as f64 * gap.0) / (cols as f64 * rw + 2.0 * c.bleed);
            let sy = (ah - 2.0 * room - (rows - 1) as f64 * gap.1) / (rows as f64 * rh + 2.0 * c.bleed);
            sx.min(sy)
        }
    };
    if !(s.is_finite() && s > 0.0) {
        return Err(invalid("the grid doesn't fit on the sheet"));
    }
    let mut g = Grid { cols, rows, cell: (rw * s, rh * s), gap, origin: (0.0, 0.0), quarter, scale: s, fill: c.fit_pages };
    let (bw, bh) = g.block();
    if bw > aw + 1e-6 || bh > ah + 1e-6 {
        return Err(invalid(format!(
            "a {cols} × {rows} grid ({:.1} × {:.1} mm) doesn't fit in the sheet's printable area ({:.1} × {:.1} mm)",
            to_mm(bw),
            to_mm(bh),
            to_mm(aw),
            to_mm(ah)
        )));
    }
    g.origin = (ax + (aw - bw) / 2.0, ay + (ah - bh) / 2.0);
    Ok(g)
}

/// How many `size` cells with `gap` between them fit in `avail`.
fn fitting(avail: f64, size: f64, gap: f64) -> usize {
    if size <= 0.0 || avail < size {
        return 0;
    }
    (((avail - size) / (size + gap)).floor() as usize + 1).min(MAX_GRID)
}

/// Lay out one sheet side: place `pages[k]` in `slots[k]` (`None` leaves it blank), then marks.
fn side(geo: &[PageGeometry], items: &[(Option<usize>, Slot)], c: &Common, sheet: (f64, f64), report: &mut Report) -> (Sheet, bool) {
    let mut placed: Vec<Placed> = Vec::new();
    let mut shrunk = false;
    for (page, slot) in items {
        let Some(page) = page else {
            report.blank_slots += 1;
            continue;
        };
        if let Some(p) = geo.get(*page).and_then(|g| place(*page, g, slot, c.bleed)) {
            shrunk |= p.shrunk;
            placed.push(p);
        }
    }
    let visible: Vec<[f64; 4]> = placed.iter().map(|p| p.visible).collect();
    let trims: Vec<[f64; 4]> = placed.iter().map(|p| p.trim).collect();
    let mut drawn = Drawn::default();
    crop_marks(&mut drawn, &c.marks, c.bleed * report.scale, &trims, &visible, sheet);
    if drawn.clipped && !report.warnings.iter().any(|w| w.starts_with("marks")) {
        report.warnings.push("marks run off the sheet: widen the sheet or reduce the margins".into());
    }
    let sheet = Sheet {
        size: sheet,
        placed: placed.iter().map(|p| p.placement).collect(),
        reg_lines: drawn.lines,
        reg_weight: c.marks.weight,
        ..Sheet::default()
    };
    (sheet, shrunk)
}

fn largest_trim(geo: &[PageGeometry], pages: &[usize]) -> (f64, f64) {
    pages.iter().map(|&p| geo[p].trim_size()).fold((0.0f64, 0.0f64), |a, s| (a.0.max(s.0), a.1.max(s.1)))
}

pub(crate) fn nup(geo: &[PageGeometry], pages: &[usize], c: &Common, sheet: (f64, f64), n: &NUp) -> Result<Imposed, ImposeError> {
    check_count(n.cols, "columns")?;
    check_count(n.rows, "rows")?;
    check_gap(n.gap)?;
    let trim = largest_trim(geo, pages);
    let mut best: Option<Grid> = None;
    let mut error = None;
    for q in quarters(n.rotate)? {
        match fixed_grid(c, sheet, trim, (n.cols, n.rows), n.gap, q) {
            Ok(g) if best.is_none_or(|b| g.scale > b.scale + 1e-9) => best = Some(g),
            Ok(_) => {}
            Err(e) => {
                error.get_or_insert(e);
            }
        }
    }
    let g = match (best, error) {
        (Some(g), _) => g,
        (None, Some(e)) => return Err(e),
        (None, None) => return Err(invalid("the grid doesn't fit on the sheet")),
    };
    let per = n.cols * n.rows;
    // What fills a cell: a page, or with two sides a pair (front, back).
    let items: Vec<(usize, Option<usize>)> = match n.duplex {
        None => pages.iter().map(|&p| (p, None)).collect(),
        Some(_) => pages.chunks(2).map(|pair| (pair[0], pair.get(1).copied())).collect(),
    };
    let count = items.len().div_ceil(per);
    if count > crate::MAX_SHEETS {
        return Err(invalid("too many sheets"));
    }
    let mut report = Report { sheet, slots_per_side: per, scale: g.scale, rotated: g.quarter % 2 == 1, ..Report::default() };
    if n.duplex.is_some() && pages.len() % 2 == 1 {
        report.warnings.push("an odd number of pages: the last front has a blank back".into());
    }
    let mut sheets = Vec::with_capacity(count * if n.duplex.is_some() { 2 } else { 1 });
    let mut shrunk = false;
    for s in 0..count {
        // Cell k of sheet s: which item, and where.
        let cells: Vec<(Option<(usize, Option<usize>)>, Slot)> = (0..per)
            .map(|k| {
                let index = if n.order == Order::CutStack { k * count + s } else { s * per + k };
                let (col, row) = match n.order {
                    Order::Rows | Order::CutStack => (k % n.cols, k / n.cols),
                    Order::RowsReversed => (n.cols - 1 - k % n.cols, k / n.cols),
                    Order::Columns => (k / n.rows, k % n.rows),
                    Order::ColumnsReversed => (n.cols - 1 - k / n.rows, k % n.rows),
                };
                (items.get(index).copied(), g.slot(col, row))
            })
            .collect();
        let front: Vec<(Option<usize>, Slot)> = cells.iter().map(|(item, slot)| (item.map(|i| i.0), *slot)).collect();
        let (side_sheet, sh) = side(geo, &front, c, sheet, &mut report);
        shrunk |= sh;
        sheets.push(side_sheet);
        if let Some(flip) = n.duplex {
            // Each back behind its own front once the sheet is turned over.
            let back: Vec<(Option<usize>, Slot)> =
                cells.iter().map(|(item, slot)| (item.and_then(|i| i.1), slot.mirrored(sheet, flip == Flip::Tumble))).collect();
            let (side_sheet, sh) = side(geo, &back, c, sheet, &mut report);
            shrunk |= sh;
            sheets.push(side_sheet);
        }
    }
    if shrunk {
        report.warnings.push("some pages are larger than the grid's cells and were shrunk to fit".into());
    }
    Ok(Imposed { sheets, report })
}

/// The grid for repeating one `trim`-sized page.
fn repeat_grid(c: &Common, sheet: (f64, f64), trim: (f64, f64), sr: &StepRepeat) -> Result<Grid, ImposeError> {
    let mut best: Option<Grid> = None;
    let mut error = None;
    for q in quarters(sr.rotate)? {
        let attempt = match (sr.cols, sr.rows) {
            (Some(cols), Some(rows)) => fixed_grid(c, sheet, trim, (cols, rows), sr.gap, q),
            _ => auto_grid(c, sheet, trim, sr, q),
        };
        match attempt {
            Ok(g) if best.is_none_or(|b| g.cols * g.rows > b.cols * b.rows || (g.cols * g.rows == b.cols * b.rows && g.scale > b.scale + 1e-9)) => {
                best = Some(g);
            }
            Ok(_) => {}
            Err(e) => {
                error.get_or_insert(e);
            }
        }
    }
    match (best, error) {
        (Some(g), _) => Ok(g),
        (None, Some(e)) => Err(e),
        (None, None) => Err(invalid("the page doesn't fit on the sheet")),
    }
}

/// As many as fit across, down or both, with room for the bleed and marks round the block.
fn auto_grid(c: &Common, sheet: (f64, f64), trim: (f64, f64), sr: &StepRepeat, quarter: u8) -> Result<Grid, ImposeError> {
    if c.scale == Scale::Fit {
        return Err(invalid("scale fit needs both cols and rows: with either left out, the page repeats at its size as often as it fits"));
    }
    let s = match c.scale {
        Scale::Percent(p) => p / 100.0,
        _ => 1.0,
    };
    let (_, _, aw, ah) = area(c, sheet);
    let reach = c.marks.reach(c.bleed * s);
    let (rw, rh) = if quarter % 2 == 1 { (trim.1 * s, trim.0 * s) } else { (trim.0 * s, trim.1 * s) };
    let cols = sr.cols.unwrap_or_else(|| fitting(aw - 2.0 * reach, rw, sr.gap.0));
    let rows = sr.rows.unwrap_or_else(|| fitting(ah - 2.0 * reach, rh, sr.gap.1));
    if cols == 0 || rows == 0 {
        return Err(invalid(format!(
            "the page ({:.1} × {:.1} mm with bleed and marks) doesn't fit in the sheet's printable area ({:.1} × {:.1} mm)",
            to_mm(rw + 2.0 * reach),
            to_mm(rh + 2.0 * reach),
            to_mm(aw),
            to_mm(ah)
        )));
    }
    fixed_grid(c, sheet, trim, (cols, rows), sr.gap, quarter)
}

pub(crate) fn step_repeat(geo: &[PageGeometry], pages: &[usize], c: &Common, sheet: (f64, f64), sr: &StepRepeat) -> Result<Imposed, ImposeError> {
    for (n, what) in [(sr.cols, "columns"), (sr.rows, "rows")] {
        if let Some(n) = n {
            check_count(n, what)?;
        }
    }
    check_gap(sr.gap)?;
    // A job is laid out on one grid, for the largest page, so every sheet cuts the same way.
    let g = repeat_grid(c, sheet, largest_trim(geo, pages), sr)?;
    let per = g.cols * g.rows;
    let mut report = Report { sheet, slots_per_side: per, scale: g.scale, rotated: g.quarter % 2 == 1, ..Report::default() };
    let slots: Vec<Slot> = (0..g.rows).flat_map(|row| (0..g.cols).map(move |col| (col, row))).map(|(col, row)| g.slot(col, row)).collect();
    let mut sheets = Vec::new();
    let mut shrunk = false;
    let mut push = |items: Vec<(Option<usize>, Slot)>, report: &mut Report| {
        let (s, sh) = side(geo, &items, c, sheet, report);
        shrunk |= sh;
        sheets.push(s);
    };
    match sr.duplex {
        None => {
            for &p in pages {
                push(slots.iter().map(|s| (Some(p), *s)).collect(), &mut report);
            }
        }
        Some(flip) => {
            if pages.len() % 2 == 1 {
                report.warnings.push("an odd number of pages: the last front has a blank back".into());
            }
            for pair in pages.chunks(2) {
                let front = pair.first().copied();
                let back = pair.get(1).copied();
                push(slots.iter().map(|s| (front, *s)).collect(), &mut report);
                let tumble = flip == Flip::Tumble;
                push(slots.iter().map(|s| (back, s.mirrored(sheet, tumble))).collect(), &mut report);
            }
        }
    }
    if shrunk {
        report.warnings.push("some pages are larger than the others and were shrunk to fit the grid".into());
    }
    if sheets.len() > crate::MAX_SHEETS {
        return Err(invalid("too many sheets"));
    }
    Ok(Imposed { sheets, report })
}
