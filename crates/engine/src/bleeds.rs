//! Bleeds (fork feature): give pages a bleed area around their finished size, written as page
//! boxes so any PDF reader and prepress tool sees it — `/TrimBox` the finished page, `/BleedBox`
//! the trim plus the bleed, and the crop and media boxes widened to show it. Remove takes it away
//! again. Sizes are given per side as the page is displayed (after `/Rotate`), in points; pages
//! with a `/UserUnit` get them converted. One undo step.
//!
//! The new area shows what the page's content already has past its old edge; asked to, it is
//! filled with the page's edge mirrored across the trim instead (`Edit::MirrorBleed`).

use crate::{BoxSpec, Document, Edit, PageBox};

/// The edit's name in the history ("Undo Set bleeds"), one of [`crate::BATCH_LABELS`].
pub const LABEL: &str = "Set bleeds";

/// The most bleed on a side, in points (50 mm).
pub const MAX_BLEED: f64 = 141.732;

/// The edge a booklet is bound on: the fold of its pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FoldEdge {
    /// Left binding: right-hand (odd) pages fold on their left, even pages on their right.
    #[default]
    Left,
    Right,
}

/// Which sides get bleed, and how much (points).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BleedSides {
    /// The same on every side.
    All(f64),
    /// The same on the three sides that are trimmed; none at the fold.
    ExceptFold(f64, FoldEdge),
    /// A size per side as displayed: left, bottom, right, top.
    Each([f64; 4]),
    /// Take the bleed away: the page shows its trim again.
    Remove,
}

/// Which pages, by their numbers counted from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Parity {
    #[default]
    All,
    Even,
    Odd,
}

impl Parity {
    pub fn takes(self, page: usize) -> bool {
        match self {
            Parity::All => true,
            Parity::Even => (page + 1) % 2 == 0,
            Parity::Odd => (page + 1) % 2 == 1,
        }
    }
}

/// What bleeds needs of a page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageFrame {
    /// Media, crop, bleed, trim, art (as `Document::page_boxes`), in user space.
    pub boxes: [[f64; 4]; 5],
    /// Clockwise display rotation: 0, 90, 180 or 270.
    pub rotation: i64,
    /// Points per user-space unit.
    pub user_unit: f64,
}

impl PageFrame {
    /// The finished page: the trim box (the crop box when it has none).
    pub fn trim(&self) -> [f64; 4] {
        self.boxes[3]
    }

    /// The bleed it has now on each displayed side (left, bottom, right, top), in points.
    pub fn current_bleed(&self) -> [f64; 4] {
        let (b, t) = (self.boxes[2], self.boxes[3]);
        let user = [t[0] - b[0], t[1] - b[1], b[2] - t[2], b[3] - t[3]].map(|v| v.max(0.0) * self.user_unit);
        to_display(user, self.rotation)
    }
}

/// Every page's frame.
pub fn frames(doc: &Document) -> Vec<PageFrame> {
    let boxes = doc.page_boxes();
    let units = doc.page_user_units();
    let rotations: Vec<i64> =
        doc.editor.as_ref().map(|e| pdfcraft_model::pages(&e.cos).iter().map(|p| p.rotation(&e.cos)).collect()).unwrap_or_default();
    boxes
        .into_iter()
        .enumerate()
        .map(|(i, boxes)| PageFrame { boxes, rotation: rotations.get(i).copied().unwrap_or(0), user_unit: units.get(i).copied().unwrap_or(1.0) })
        .collect()
}

/// Sides as displayed (left, bottom, right, top) to user space for a page turned `rotation`
/// clockwise: turning the user space a quarter clockwise brings its left edge to the top.
fn to_user(d: [f64; 4], rotation: i64) -> [f64; 4] {
    let [l, b, r, t] = d;
    match rotation.rem_euclid(360) {
        90 => [t, l, b, r],
        180 => [r, t, l, b],
        270 => [b, r, t, l],
        _ => d,
    }
}

fn to_display(u: [f64; 4], rotation: i64) -> [f64; 4] {
    let [l, b, r, t] = u;
    match rotation.rem_euclid(360) {
        90 => [b, r, t, l],
        180 => [r, t, l, b],
        270 => [t, l, b, r],
        _ => u,
    }
}

/// The bleed `sides` gives page `page` (0-based), on its displayed sides, in points.
pub fn bleed_for(sides: BleedSides, page: usize) -> [f64; 4] {
    match sides {
        BleedSides::All(v) => [v; 4],
        BleedSides::ExceptFold(v, edge) => {
            let right_hand = page % 2 == 0;
            let fold_on_left = right_hand == (edge == FoldEdge::Left);
            if fold_on_left { [0.0, v, v, v] } else { [v, v, 0.0, v] }
        }
        BleedSides::Each(v) => v,
        BleedSides::Remove => [0.0; 4],
    }
}

/// The edit giving `pages` (0-based, before `parity`) their bleed, as one undo step; with
/// `mirror`, the new bleed is filled with each page's edge mirrored across its trim.
pub fn bleed_edit(frames: &[PageFrame], pages: &[usize], sides: BleedSides, parity: Parity, mirror: bool) -> Result<Edit, String> {
    let check = |v: f64| v.is_finite() && (0.0..=MAX_BLEED).contains(&v);
    let ok = match sides {
        BleedSides::All(v) | BleedSides::ExceptFold(v, _) => check(v),
        BleedSides::Each(v) => v.iter().all(|x| check(*x)),
        BleedSides::Remove => true,
    };
    if !ok {
        return Err("bleed must be 0 to 50 mm".into());
    }
    let chosen: Vec<usize> = pages.iter().copied().filter(|p| parity.takes(*p)).collect();
    if chosen.is_empty() {
        return Err("no pages to change".into());
    }
    // Edits grouped by box and rectangle, so a document of same-sized pages takes a few steps.
    let mut groups: Vec<(PageBox, Option<[f64; 4]>, Vec<usize>)> = Vec::new();
    let mut add = |which: PageBox, rect: Option<[f64; 4]>, page: usize| {
        let same = |a: &Option<[f64; 4]>| match (a, &rect) {
            (Some(x), Some(y)) => x.iter().zip(y).all(|(p, q)| (p - q).abs() < 1e-6),
            (None, None) => true,
            _ => false,
        };
        match groups.iter_mut().find(|(w, r, _)| *w == which && same(r)) {
            Some((.., v)) => v.push(page),
            None => groups.push((which, rect, vec![page])),
        }
    };
    for &p in &chosen {
        let Some(f) = frames.get(p) else { return Err(format!("page {} is not in the document", p + 1)) };
        let trim = f.trim();
        let amounts = bleed_for(sides, p);
        if sides == BleedSides::Remove || amounts.iter().all(|v| *v <= 0.0) {
            // Back to the finished page: it shows its trim, and the boxes that only repeated it go.
            add(PageBox::Crop, Some(trim), p);
            add(PageBox::Bleed, None, p);
            add(PageBox::Trim, None, p);
            continue;
        }
        let u = to_user(amounts.map(|v| v / f.user_unit.max(1.0)), f.rotation);
        let bleed = [trim[0] - u[0], trim[1] - u[1], trim[2] + u[2], trim[3] + u[3]];
        let media = f.boxes[0];
        let wider = [media[0].min(bleed[0]), media[1].min(bleed[1]), media[2].max(bleed[2]), media[3].max(bleed[3])];
        // The media box first: the others are clipped to it as they are set.
        if wider != media {
            add(PageBox::Media, Some(wider), p);
        }
        add(PageBox::Crop, Some(bleed), p);
        add(PageBox::Bleed, Some(bleed), p);
        add(PageBox::Trim, Some(trim), p);
    }
    // Media boxes before the rest, whatever order the pages were met in.
    groups.sort_by_key(|(w, ..)| *w != PageBox::Media);
    let mut edits: Vec<Edit> =
        groups.into_iter().map(|(which, rect, pages)| Edit::SetPageBox { pages, which, spec: rect.map_or(BoxSpec::Remove, BoxSpec::Rect) }).collect();
    if mirror && sides != BleedSides::Remove {
        edits.push(Edit::MirrorBleed { pages: chosen });
    }
    Ok(Edit::Batch { label: LABEL.into(), edits })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(rotation: i64) -> PageFrame {
        let page = [0.0, 0.0, 400.0, 600.0];
        PageFrame { boxes: [page; 5], rotation, user_unit: 1.0 }
    }

    fn rect_of(edit: &Edit, which: PageBox, page: usize) -> Option<BoxSpec> {
        let Edit::Batch { edits, .. } = edit else { return None };
        edits.iter().find_map(|e| match e {
            Edit::SetPageBox { pages, which: w, spec } if *w == which && pages.contains(&page) => Some(*spec),
            _ => None,
        })
    }

    #[test]
    fn bleed_widens_the_page_around_an_unchanged_trim() {
        let frames = [frame(0)];
        let edit = bleed_edit(&frames, &[0], BleedSides::All(9.0), Parity::All, false).unwrap();
        let Some(BoxSpec::Rect(b)) = rect_of(&edit, PageBox::Bleed, 0) else { panic!("no bleed box") };
        let Some(BoxSpec::Rect(t)) = rect_of(&edit, PageBox::Trim, 0) else { panic!("no trim box") };
        assert!(b[0] < t[0] && b[1] < t[1] && b[2] > t[2] && b[3] > t[3], "the bleed box surrounds the trim");
        assert_eq!(t, frames[0].trim(), "the finished size stays");
        assert!(rect_of(&edit, PageBox::Media, 0).is_some(), "the media box grows to hold it");
    }

    #[test]
    fn three_sides_leave_the_fold_alone_on_facing_pages() {
        for edge in [FoldEdge::Left, FoldEdge::Right] {
            let (first, second) = (bleed_for(BleedSides::ExceptFold(9.0, edge), 0), bleed_for(BleedSides::ExceptFold(9.0, edge), 1));
            assert_eq!(first.iter().filter(|v| **v == 0.0).count(), 1);
            // Facing pages fold on opposite sides.
            assert!((first[0] == 0.0) != (second[0] == 0.0));
        }
        assert_eq!(bleed_for(BleedSides::ExceptFold(9.0, FoldEdge::Left), 0)[0], 0.0, "page 1 of a left-bound book folds on its left");
    }

    #[test]
    fn sides_follow_the_page_as_displayed() {
        // A page turned a quarter: the side shown on the left is user space's bottom.
        for rotation in [0, 90, 180, 270] {
            let d = [1.0, 2.0, 3.0, 4.0];
            assert_eq!(to_display(to_user(d, rotation), rotation), d, "{rotation}");
        }
        let frames = [frame(90)];
        let edit = bleed_edit(&frames, &[0], BleedSides::Each([5.0, 0.0, 0.0, 0.0]), Parity::All, false).unwrap();
        let Some(BoxSpec::Rect(b)) = rect_of(&edit, PageBox::Bleed, 0) else { panic!() };
        assert!(b[1] < 0.0 && b[0] == 0.0, "left as shown is the bottom in user space: {b:?}");
    }

    #[test]
    fn parity_and_remove() {
        let frames = [frame(0), frame(0), frame(0)];
        let edit = bleed_edit(&frames, &[0, 1, 2], BleedSides::All(9.0), Parity::Even, false).unwrap();
        assert!(rect_of(&edit, PageBox::Bleed, 1).is_some() && rect_of(&edit, PageBox::Bleed, 0).is_none());
        let removed = bleed_edit(&frames, &[0], BleedSides::Remove, Parity::All, false).unwrap();
        assert_eq!(rect_of(&removed, PageBox::Bleed, 0), Some(BoxSpec::Remove));
        assert!(bleed_edit(&frames, &[0], BleedSides::All(f64::NAN), Parity::All, false).is_err());
        assert!(bleed_edit(&frames, &[0], BleedSides::All(9.0), Parity::Even, false).is_err(), "page 1 is odd: nothing to change");
        let mirrored = bleed_edit(&frames, &[0], BleedSides::All(9.0), Parity::All, true).unwrap();
        let Edit::Batch { edits, .. } = mirrored else { panic!() };
        assert!(matches!(edits.last(), Some(Edit::MirrorBleed { .. })), "the fill comes after the boxes it fills");
    }
}
