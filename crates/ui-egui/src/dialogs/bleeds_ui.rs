//! File ▸ Bleeds… (fork feature): mark the bleed already on the pages (the page keeps its size),
//! or add mirrored bleed round them, written as their trim and bleed boxes
//! (`pdfcraft_engine::bleeds`) so Imposition and any other prepress tool finds it; or remove it.
//! The dialog draws the current page with the bleed it will get in translucent blue, and the view
//! shades every page's bleed the same way while View ▸ Show bleed area is on. Sizes are millimetres.

use craft::ui::contract::Bind;
use craft::ui::dialog::dialog_id;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind};
use craft::ui::runtime::env::Label;
use craft::ui::runtime::memory::SaveKey;
use egui::{Color32, CornerRadius, Stroke, StrokeKind, pos2, vec2};
use pdfcraft_engine::bleeds::{self, BleedAction, BleedSides, FoldEdge, PageFrame, Parity};
use pdfcraft_engine::imposition::{mm, to_mm};

use crate::PdfCraftApp;

/// The dialog's key, the command's id.
const KEY: &str = "page.bleeds";

/// The shade of a bleed area: translucent blue, on the page and in the dialog.
pub(crate) const BLEED_SHADE: Color32 = Color32::from_rgb(70, 150, 255);

/// The side rows' keys, as the engine takes them: left, bottom, right, top.
const SIDES: [&str; 4] = ["left", "bottom", "right", "top"];

fn options(list: &[(&str, &'static str)]) -> Vec<(String, Label)> {
    list.iter().map(|(id, label)| ((*id).to_string(), Label::from(tl!(*label)))).collect()
}

fn mm_row(key: &str, label: &'static str, default: f64) -> Param {
    Param::number(key, tl!(label), default, 0.5, 2).bounds(Some(0.0), Some(50.0))
}

fn params() -> Vec<Param> {
    let sized = ["inside", "outside"];
    vec![
        Param::new(
            "action",
            tl!("Action"),
            ParamKind::choice(
                options(&[
                    ("inside", "Set the bleed box inside the page"),
                    ("outside", "Add mirrored bleed outside the page"),
                    ("remove", "Remove the bleed and trim boxes"),
                    ("crop", "Crop pages to the trim"),
                ]),
                Some("inside".to_string()),
            ),
        ),
        Param::new(
            "mode",
            tl!("Sides"),
            ParamKind::choice(
                options(&[("all", "Every side"), ("three", "Three sides, not the fold"), ("each", "A size for each side")]),
                Some("all".to_string()),
            ),
        )
        .enabled_when_in("action", sized),
        mm_row("size", "Bleed, mm", 3.0).enabled_when_in("mode", ["all", "three"]),
        Param::new(
            "fold",
            tl!("Fold on"),
            ParamKind::choice(
                options(&[("left", "Left (book bound on the left)"), ("right", "Right (bound on the right)")]),
                Some("left".to_string()),
            ),
        )
        .enabled_when("mode", "three"),
        mm_row("left", "Left, mm", 3.0).enabled_when("mode", "each"),
        mm_row("top", "Top, mm", 3.0).enabled_when("mode", "each"),
        mm_row("right", "Right, mm", 3.0).enabled_when("mode", "each"),
        mm_row("bottom", "Bottom, mm", 3.0).enabled_when("mode", "each"),
        Param::new(
            "apply",
            tl!("Apply to"),
            ParamKind::choice(options(&[("all", "All pages"), ("even", "Even pages only"), ("odd", "Odd pages only")]), Some("all".to_string())),
        ),
    ]
}

fn sides_of(f: &DialogFields) -> BleedSides {
    let size = mm(f.number("size").unwrap_or(3.0).max(0.0));
    match f.text("mode").unwrap_or("all") {
        "three" => BleedSides::ExceptFold(size, if f.text("fold") == Some("right") { FoldEdge::Right } else { FoldEdge::Left }),
        "each" => BleedSides::Each(SIDES.map(|k| mm(f.number(k).unwrap_or(3.0).max(0.0)))),
        _ => BleedSides::All(size),
    }
}

/// The action and pages the values ask for.
fn spec(f: &DialogFields) -> (BleedAction, Parity) {
    let action = match f.text("action").unwrap_or("inside") {
        "outside" => BleedAction::Outside(sides_of(f), true),
        "remove" => BleedAction::Remove,
        "crop" => BleedAction::CropToTrim,
        _ => BleedAction::Inside(sides_of(f)),
    };
    let parity = match f.text("apply") {
        Some("even") => Parity::Even,
        Some("odd") => Parity::Odd,
        _ => Parity::All,
    };
    (action, parity)
}

/// The preview's fixed size, so the dialog keeps its own.
const PREVIEW: egui::Vec2 = vec2(300.0, 220.0);

/// The current page as it will be: its finished area white, the bleed shaded round it (inside
/// the page's edge or past it), and the finished size under it.
fn draw_page(ui: &mut egui::Ui, frame: &PageFrame, page: usize, f: &DialogFields) {
    let (area, _) = ui.allocate_exact_size(vec2(PREVIEW.x, PREVIEW.y + 22.0), egui::Sense::hover());
    let p = ui.painter_at(area);
    let (action, parity) = spec(f);
    let shown = |r: [f64; 4]| {
        let (mut w, mut h) = ((r[2] - r[0]) * frame.user_unit, (r[3] - r[1]) * frame.user_unit);
        if frame.rotation % 180 == 90 {
            std::mem::swap(&mut w, &mut h);
        }
        (w, h)
    };
    // The page's outline (w, h) and the bleed on each side (left, bottom, right, top).
    let now = frame.current_bleed();
    let ((w, h), b) = match (action, parity.takes(page)) {
        (BleedAction::Inside(sides), true) => (shown(frame.boxes[1]), bleeds::bleed_for(sides, page)),
        (BleedAction::Outside(sides, _), true) => {
            let (tw, th) = shown(frame.trim());
            let b = bleeds::bleed_for(sides, page);
            ((tw + b[0] + b[2], th + b[1] + b[3]), b)
        }
        (BleedAction::Remove, true) => (shown(frame.boxes[1]), [0.0; 4]),
        (BleedAction::CropToTrim, true) => (shown(frame.trim()), [0.0; 4]),
        _ => (shown(frame.boxes[1]), now),
    };
    let s = (PREVIEW.x / w.max(1.0) as f32).min(PREVIEW.y / h.max(1.0) as f32) * 0.92;
    let full = egui::Rect::from_center_size(egui::Rect::from_min_size(area.min, PREVIEW).center(), vec2(w as f32 * s, h as f32 * s));
    let trim = egui::Rect::from_min_max(
        pos2(full.left() + b[0] as f32 * s, full.top() + b[3] as f32 * s),
        pos2(full.right() - b[2] as f32 * s, full.bottom() - b[1] as f32 * s),
    );
    p.rect_filled(full, CornerRadius::ZERO, BLEED_SHADE.gamma_multiply(0.45));
    p.rect_filled(trim, CornerRadius::ZERO, Color32::WHITE);
    p.rect_stroke(full, CornerRadius::ZERO, Stroke::new(1.0, Color32::from_gray(140)), StrokeKind::Outside);
    p.text(trim.center(), egui::Align2::CENTER_CENTER, fmt_page(page), egui::FontId::proportional(13.0), Color32::from_rgb(30, 50, 80));
    let finished = (w - b[0] - b[2], h - b[1] - b[3]);
    let line = crate::i18n::fmt(
        tl!("Finished {w} × {h} mm, bleed {l} / {t} / {r} / {b} mm"),
        &[
            ("w", &format!("{:.1}", to_mm(finished.0))),
            ("h", &format!("{:.1}", to_mm(finished.1))),
            ("l", &format!("{:.1}", to_mm(b[0]))),
            ("t", &format!("{:.1}", to_mm(b[3]))),
            ("r", &format!("{:.1}", to_mm(b[2]))),
            ("b", &format!("{:.1}", to_mm(b[1]))),
        ],
    );
    p.text(
        pos2(area.center().x, area.top() + PREVIEW.y + 4.0),
        egui::Align2::CENTER_TOP,
        line,
        egui::FontId::proportional(11.0),
        ui.visuals().weak_text_color(),
    );
}

fn fmt_page(page: usize) -> String {
    crate::i18n::fmt(tl!("Page {n}"), &[("n", &(page + 1).to_string())])
}

impl PdfCraftApp {
    /// Opens Bleeds over the active document, on `action` (inside, outside) when given.
    pub(crate) fn open_bleeds(&mut self, ctx: &egui::Context, action: Option<&str>) {
        let Some((i, id)) = self.active_ids() else { return };
        let current = self.views[i].current();
        let Some(doc) = self.session.get(id) else { return };
        let frames = bleeds::frames(doc);
        let Some(frame) = frames.get(current).copied() else { return };
        let mut dialog = HostedParamDialog::new(ctx, KEY, DialogFields::new(), move |fields| {
            ParamDialog::new(KEY, tl!("Bleeds"), params())
                .values(Bind::bound(fields))
                .remember(SaveKey::new("pdfcraft.bleeds"))
                .closable(true)
                .ok_label(Label::from(tl!("Apply")))
                .below(move |ui: &mut egui::Ui, f: &DialogFields| draw_page(ui, &frame, current, f))
        });
        if let Some(action) = action {
            dialog.set_field("action", FieldValue::from(action));
        }
        crate::dialogs::host::open(self, dialog);
    }

    /// Sets the bleed when the dialog was answered with Apply.
    pub(crate) fn bleeds_pass(&mut self, ctx: &egui::Context) {
        let Some(answer) = self.dialogs.take_by_id::<HostedParamDialog>(dialog_id(KEY)) else { return };
        let Some(result) = answer.ok() else { return };
        let Some((_, id)) = self.active_ids() else { return };
        let Some(doc) = self.session.get(id) else { return };
        let frames = bleeds::frames(doc);
        let pages: Vec<usize> = (0..frames.len()).collect();
        let (action, parity) = spec(&result.fields);
        match bleeds::bleed_edit(&frames, &pages, action, parity) {
            Ok(edit) => {
                result.remember(ctx);
                self.apply_edit(ctx, edit);
            }
            Err(e) => self.notify_fmt("Couldn't set the bleed: {e}", &[("e", &e)]),
        }
    }

    /// Shades the active document's bleed areas (bleed box past the trim box) while View ▸ Show
    /// bleed area is on.
    pub(crate) fn bleed_marks_pass(&mut self) {
        let Some((i, id)) = self.active_ids() else { return };
        let marks = match (self.show_bleed, self.session.get(id)) {
            (true, Some(doc)) => bleed_bands(&doc.page_boxes()),
            _ => Vec::new(),
        };
        if let Some(v) = self.views.get_mut(i) {
            v.session.bleed_marks = marks;
        }
    }
}

/// The bands between each page's trim and bleed boxes, within what the page shows, in user space.
fn bleed_bands(boxes: &[[[f64; 4]; 5]]) -> Vec<(usize, [f32; 4], Color32)> {
    let mut out = Vec::new();
    for (page, b) in boxes.iter().enumerate() {
        let (crop, bleed, trim) = (b[1], b[2], b[3]);
        let outer = [bleed[0].max(crop[0]), bleed[1].max(crop[1]), bleed[2].min(crop[2]), bleed[3].min(crop[3])];
        let bands = [
            [outer[0], outer[1], trim[0], outer[3]],
            [trim[2], outer[1], outer[2], outer[3]],
            [trim[0], outer[1], trim[2], trim[1]],
            [trim[0], trim[3], trim[2], outer[3]],
        ];
        for r in bands {
            if r[2] - r[0] > 0.01 && r[3] - r[1] > 0.01 {
                out.push((page, r.map(|v| v as f32), BLEED_SHADE));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bands_cover_the_bleed_and_only_the_bleed() {
        let page = [0.0, 0.0, 120.0, 220.0];
        let trim = [10.0, 10.0, 110.0, 210.0];
        let bands = bleed_bands(&[[page, page, page, trim, page]]);
        assert_eq!(bands.len(), 4, "one band a side");
        let area: f32 = bands.iter().map(|(_, r, _)| (r[2] - r[0]) * (r[3] - r[1])).sum();
        assert!((area - (120.0 * 220.0 - 100.0 * 200.0)).abs() < 0.5, "they cover the page less its trim: {area}");
        assert!(bleed_bands(&[[page; 5]]).is_empty(), "a page without bleed has none");
    }
}
