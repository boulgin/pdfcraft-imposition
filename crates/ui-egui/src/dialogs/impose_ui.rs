//! File ▸ Imposition… (fork feature): booklets, n-up and step & repeat on press sheets
//! (`pdfcraft-imposition`). The dialog lays the job out on every change and draws the first sheet
//! (and its back) under the rows; OK writes the press sheets and opens them as a new document,
//! which Save As keeps. Lengths are millimetres.

use std::sync::Arc;

use craft::pages::PageRange;
use craft::pages::ui::{PageRangeChoices, PageRangeOptions};
use craft::ui::contract::Bind;
use craft::ui::dialog::{DialogResult, dialog_id};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamTab};
use craft::ui::runtime::env::Label;
use craft::ui::runtime::memory::SaveKey;
use craft::ui::runtime::requests::PathKind;
use egui::{Color32, CornerRadius, Stroke, StrokeKind, pos2, vec2};
use pdfcraft_engine::ImposeBackground;
use pdfcraft_engine::imposition::{
    self as imp, Binding, Booklet, BookletMethod, Common, Content, Flip, Imposed, Job, Margins, Marks, NUp, Order, Orientation, PageGeometry, Rotate,
    Scale, StepRepeat,
};

use crate::PdfCraftApp;
use crate::i18n::fmt;
use crate::workflows::files::strip_pdf;

/// The dialog's key, the command's id.
const KEY: &str = "prepress.impose";

/// What the dialog knows of the document it was opened on.
#[derive(Clone)]
struct Facts {
    geometry: Arc<Vec<PageGeometry>>,
    current: usize,
}

fn options(list: &[(&str, &'static str)]) -> Vec<(String, Label)> {
    list.iter().map(|(id, label)| ((*id).to_string(), Label::from(tl!(*label)))).collect()
}

fn choice(key: &str, label: &'static str, list: &[(&str, &'static str)], default: &str) -> Param {
    Param::new(key, tl!(label), ParamKind::choice(options(list), Some(default.to_string())))
}

/// A length row in millimetres.
fn mm_row(key: &str, label: &'static str, default: f64, max: f64) -> Param {
    Param::number(key, tl!(label), default, 0.1, 2).bounds(Some(0.0), Some(max))
}

fn count_row(key: &str, label: &'static str, min: i64, default: i64) -> Param {
    Param::new(key, tl!(label), ParamKind::int(Some(min), Some(99), default))
}

const ROTATIONS: &[(&str, &str)] =
    &[("none", "Upright"), ("auto", "Turn to fit more"), ("90", "90° clockwise"), ("180", "180°"), ("270", "90° counter-clockwise")];

/// The tabs. Each layout shows the same number of rows on the Layout tab, and the other rows
/// grey out rather than hide, so the dialog keeps its size as the values change.
fn tabs(count: usize, current: usize) -> Vec<ParamTab> {
    let mut sheets: Vec<(&str, &'static str)> = imp::SHEETS.iter().map(|(name, ..)| (*name, *name)).collect();
    sheets.push(("custom", "Custom size"));
    let layout = vec![
        choice("mode", "Layout", &[("booklet", "Booklet"), ("nup", "N-up pages"), ("step", "Step and repeat")], "booklet"),
        // Booklet: five rows.
        choice("method", "Binding", &[("saddle", "Saddle stitch"), ("perfect", "Perfect binding (signatures)")], "saddle")
            .visible_when("mode", "booklet"),
        Param::new("sig_sheets", tl!("Sheets per signature"), ParamKind::int(Some(1), Some(imp::MAX_SHEETS_PER_SIGNATURE as i64), 4))
            .visible_when("mode", "booklet")
            .enabled_when("method", "perfect"),
        choice("binding", "Binding edge", &[("left", "Left"), ("right", "Right")], "left").visible_when("mode", "booklet"),
        mm_row("creep", "Creep per sheet, mm", 0.0, 3.5).visible_when("mode", "booklet"),
        mm_row("spine_gap", "Spine gap, mm", 0.0, 50.0).visible_when("mode", "booklet"),
        // N-up: five rows.
        count_row("cols", "Columns", 1, 2).visible_when("mode", "nup"),
        count_row("rows", "Rows", 1, 2).visible_when("mode", "nup"),
        choice(
            "order",
            "Page order",
            &[
                ("rows", "Across, then down"),
                ("rows-reversed", "Across from the right, then down"),
                ("columns", "Down, then across"),
                ("columns-reversed", "Down, then across from the right"),
                ("cut-stack", "Cut and stack"),
            ],
            "rows",
        )
        .visible_when("mode", "nup"),
        mm_row("gap", "Gutter, mm", 0.0, 100.0).visible_when("mode", "nup"),
        choice("rotate", "Rotate pages", ROTATIONS, "none").visible_when("mode", "nup"),
        choice(
            "nup_duplex",
            "Sides",
            &[("none", "One-sided"), ("turn", "Two-sided, pages in pairs, work and turn"), ("tumble", "Two-sided, pages in pairs, work and tumble")],
            "none",
        )
        .visible_when("mode", "nup"),
        // Step and repeat: five rows.
        count_row("step_cols", "Columns (0 fits as many as possible)", 0, 0).visible_when("mode", "step"),
        count_row("step_rows", "Rows (0 fits as many as possible)", 0, 0).visible_when("mode", "step"),
        mm_row("step_gap", "Gutter, mm", 0.0, 100.0).visible_when("mode", "step"),
        choice("step_rotate", "Rotate pages", ROTATIONS, "auto").visible_when("mode", "step"),
        choice(
            "duplex",
            "Back side",
            &[("none", "None: one sheet a page"), ("turn", "Pages in pairs, work and turn"), ("tumble", "Pages in pairs, work and tumble")],
            "none",
        )
        .visible_when("mode", "step"),
    ];
    let sheet = vec![
        choice("sheet", "Sheet", &sheets, "SRA3"),
        mm_row("sheet_w", "Width, mm", 320.0, 5080.0).enabled_when("sheet", "custom"),
        mm_row("sheet_h", "Height, mm", 450.0, 5080.0).enabled_when("sheet", "custom"),
        choice("orientation", "Orientation", &[("auto", "Best fit"), ("portrait", "Portrait"), ("landscape", "Landscape")], "auto"),
        mm_row("margin", "Unprinted margin, mm", 0.0, 200.0),
        Param::new("use_bleed", tl!("Use the pages' bleed"), ParamKind::bool(true)),
    ];
    let pages = vec![
        PageRangeOptions::param("range", tl!("Pages"), count, current, PageRangeChoices::FromTo),
        choice("scale", "Size", &[("actual", "Actual size (100%)"), ("percent", "Percentage"), ("fit", "Fit to the sheet")], "actual"),
        Param::number("percent", tl!("Percentage"), 100.0, 1.0, 1).bounds(Some(1.0), Some(1000.0)).enabled_when("scale", "percent"),
        Param::new("trim", tl!("Place pages by their trim box"), ParamKind::bool(true)),
        Param::new("fit_pages", tl!("Scale pages to a common size"), ParamKind::bool(false)),
        Param::new("crop", tl!("Crop marks"), ParamKind::bool(false)),
        Param::new("fold", tl!("Fold marks"), ParamKind::bool(false)).enabled_when("mode", "booklet"),
    ];
    let background = vec![
        choice("bg", "Background", &[("none", "None"), ("same", "One page behind every page"), ("each", "Page by page")], "none"),
        Param::new("bg.path", tl!("PDF file"), ParamKind::text(""))
            .browse(PathKind::open_file(&["pdf"]))
            .hint(tl!("No file chosen"))
            .enabled_when_in("bg", ["same", "each"]),
        Param::new("bg.page", tl!("Its page"), ParamKind::int(Some(1), Some(99_999), 1)).enabled_when("bg", "same"),
    ];
    vec![
        ParamTab::new(tl!("Layout"), layout),
        ParamTab::new(tl!("Press sheet"), sheet),
        ParamTab::new(tl!("Pages and marks"), pages),
        ParamTab::new(tl!("Background"), background),
    ]
}

/// The job the values describe, or why there is none.
fn plan(f: &DialogFields, facts: &Facts) -> Result<(Common, Job), String> {
    let text = |key: &str, default: &str| f.text(key).unwrap_or(default).to_string();
    let num = |key: &str, default: f64| f.number(key).unwrap_or(default);
    let int = |key: &str, default: i64| f.int(key).unwrap_or(default).max(0) as usize;
    let count = facts.geometry.len();
    if text("bg", "none") != "none" && f.text("bg.path").is_none_or(str::is_empty) {
        return Err(tl!("Choose the PDF to put behind the pages (Background tab)").to_string());
    }
    let range = PageRangeOptions::value(f, "range").unwrap_or_default();
    let pages = range.pages(count, facts.current, &[]);
    if pages.is_empty() {
        return Err(tl!("No pages in the range").to_string());
    }
    let sheet = match text("sheet", "SRA3").as_str() {
        "custom" => (imp::mm(num("sheet_w", 320.0)), imp::mm(num("sheet_h", 450.0))),
        name => imp::sheet_size(name).map_err(|e| e.to_string())?,
    };
    let marks = Marks { crop: f.bool("crop").unwrap_or(false), fold: f.bool("fold").unwrap_or(false), ..Marks::default() };
    let common = Common {
        pages,
        sheet,
        orientation: match text("orientation", "auto").as_str() {
            "portrait" => Orientation::Portrait,
            "landscape" => Orientation::Landscape,
            _ => Orientation::Auto,
        },
        margins: Margins::all(imp::mm(num("margin", 0.0))),
        // The bleed comes from the document (File ▸ Bleeds… sets it): all of it shows, up to
        // the imposition's limit, or none.
        bleed: if f.bool("use_bleed").unwrap_or(true) { imp::mm(20.0) } else { 0.0 },
        scale: match text("scale", "actual").as_str() {
            "fit" => Scale::Fit,
            "percent" => Scale::Percent(num("percent", 100.0)),
            _ => Scale::Actual,
        },
        marks,
        use_trim_box: f.bool("trim").unwrap_or(true),
        fit_pages: f.bool("fit_pages").unwrap_or(false),
        content: Content::Document,
    };
    let rotate = |key: &str, default: &str| match text(key, default).as_str() {
        "auto" => Rotate::Auto,
        "90" => Rotate::Clockwise(1),
        "180" => Rotate::Clockwise(2),
        "270" => Rotate::Clockwise(3),
        _ => Rotate::None,
    };
    let job = match text("mode", "booklet").as_str() {
        "nup" => Job::NUp(NUp {
            cols: int("cols", 2).max(1),
            rows: int("rows", 2).max(1),
            order: match text("order", "rows").as_str() {
                "rows-reversed" => Order::RowsReversed,
                "columns" => Order::Columns,
                "columns-reversed" => Order::ColumnsReversed,
                "cut-stack" => Order::CutStack,
                _ => Order::Rows,
            },
            gap: (imp::mm(num("gap", 0.0)), imp::mm(num("gap", 0.0))),
            rotate: rotate("rotate", "none"),
            duplex: match text("nup_duplex", "none").as_str() {
                "turn" => Some(Flip::Turn),
                "tumble" => Some(Flip::Tumble),
                _ => None,
            },
        }),
        "step" => {
            let auto = |n: usize| (n > 0).then_some(n);
            Job::StepRepeat(StepRepeat {
                cols: auto(int("step_cols", 0)),
                rows: auto(int("step_rows", 0)),
                gap: (imp::mm(num("step_gap", 0.0)), imp::mm(num("step_gap", 0.0))),
                rotate: rotate("step_rotate", "auto"),
                duplex: match text("duplex", "none").as_str() {
                    "turn" => Some(Flip::Turn),
                    "tumble" => Some(Flip::Tumble),
                    _ => None,
                },
            })
        }
        _ => Job::Booklet(Booklet {
            method: if text("method", "saddle") == "perfect" {
                BookletMethod::Perfect { sheets_per_signature: int("sig_sheets", 4).max(1) }
            } else {
                BookletMethod::Saddle
            },
            binding: if text("binding", "left") == "right" { Binding::Right } else { Binding::Left },
            creep: imp::mm(num("creep", 0.0)),
            spine_gap: imp::mm(num("spine_gap", 0.0)),
        }),
    };
    Ok((common, job))
}

/// The layout of the values, for the preview and the footer.
fn preview(f: &DialogFields, facts: &Facts) -> Result<Imposed, String> {
    let (common, job) = plan(f, facts)?;
    imp::layout(&facts.geometry, &common, &job).map_err(|e| e.to_string())
}

/// One line saying what OK will make.
fn summary(imposed: &Imposed) -> String {
    let r = &imposed.report;
    let size = format!("{:.0} × {:.0}", imp::to_mm(r.sheet.0), imp::to_mm(r.sheet.1));
    let mut line = fmt(
        tl!("{sides} sheet sides, {per} pages a side, sheet {size} mm, {scale}%"),
        &[
            ("sides", &imposed.sheets.len().to_string()),
            ("per", &r.slots_per_side.to_string()),
            ("size", &size),
            ("scale", &format!("{:.0}", r.scale * 100.0)),
        ],
    );
    if r.blank_slots > 0 {
        line.push_str(&fmt(tl!(", {n} blank"), &[("n", &r.blank_slots.to_string())]));
    }
    line
}

/// The preview's size in points of the screen: fixed, so the dialog keeps its size.
const PREVIEW: egui::Vec2 = egui::vec2(440.0, 230.0);
/// Room under the sheets for their captions and the status lines (the summary and a warning).
const STATUS: f32 = 84.0;

/// Draws the first sheet side and, when there is one, the second, in a fixed area, with what OK
/// will make (or why it can't) under them.
fn draw_preview(ui: &mut egui::Ui, laid: &Result<Imposed, String>, geometry: &[PageGeometry]) {
    let (area, _) = ui.allocate_exact_size(vec2(PREVIEW.x, PREVIEW.y + STATUS), egui::Sense::hover());
    let p = ui.painter_at(area);
    let weak = ui.visuals().weak_text_color();
    let status = match laid {
        Ok(imposed) => {
            draw_sheets(&p, egui::Rect::from_min_size(area.min, PREVIEW), imposed, geometry, weak);
            // The summary, then what the user should know (pages of different sizes first).
            std::iter::once(summary(imposed)).chain(imposed.report.warnings.iter().cloned()).collect::<Vec<_>>().join("\n")
        }
        Err(e) => e.clone(),
    };
    let ink = if laid.is_ok() { ui.visuals().text_color() } else { ui.visuals().error_fg_color };
    let galley = p.layout(status, egui::FontId::proportional(12.0), ink, PREVIEW.x);
    p.galley(pos2(area.left(), area.top() + PREVIEW.y + 18.0), galley, ink);
}

fn draw_sheets(p: &egui::Painter, area: egui::Rect, imposed: &Imposed, geometry: &[PageGeometry], weak: Color32) {
    let shown: Vec<_> = imposed.sheets.iter().take(2).collect();
    let Some(first) = shown.first() else { return };
    let (w, h) = (first.size.0 as f32, first.size.1 as f32);
    let n = shown.len() as f32;
    let gap = 16.0;
    let s = ((area.width() - gap * (n - 1.0)) / (w * n)).min(area.height() / h);
    let x0 = area.left() + (area.width() - (w * s * n + gap * (n - 1.0))) / 2.0;
    for (k, sheet) in shown.iter().enumerate() {
        let left = x0 + k as f32 * (w * s + gap);
        let top = area.top();
        let at = |x: f64, y: f64| pos2(left + x as f32 * s, top + (h - y as f32) * s);
        let rect = |r: [f64; 4]| egui::Rect::from_two_pos(at(r[0], r[1]), at(r[2], r[3]));
        p.rect_filled(rect([0.0, 0.0, sheet.size.0, sheet.size.1]), CornerRadius::ZERO, Color32::WHITE);
        p.rect_stroke(rect([0.0, 0.0, sheet.size.0, sheet.size.1]), CornerRadius::ZERO, Stroke::new(1.0, Color32::GRAY), StrokeKind::Inside);
        for pl in &sheet.placed {
            let picture = rect(pl.matrix.bbox(pl.clip));
            p.rect_filled(picture, CornerRadius::ZERO, Color32::from_rgb(214, 160, 190));
            if let Some(g) = geometry.get(pl.page) {
                let trim = rect(pl.matrix.bbox(g.trim));
                p.rect_filled(trim, CornerRadius::ZERO, Color32::from_rgb(200, 222, 242));
                p.rect_stroke(trim, CornerRadius::ZERO, Stroke::new(1.0, Color32::from_rgb(40, 90, 140)), StrokeKind::Inside);
                let size = (trim.height().min(trim.width()) * 0.4).clamp(6.0, 22.0);
                p.text(
                    trim.center(),
                    egui::Align2::CENTER_CENTER,
                    (pl.page + 1).to_string(),
                    egui::FontId::proportional(size),
                    Color32::from_rgb(30, 50, 80),
                );
            }
        }
        for l in &sheet.reg_lines {
            p.line_segment([at(l[0], l[1]), at(l[2], l[3])], Stroke::new(1.0, Color32::BLACK));
        }
        let caption = if k == 0 { tl!("Sheet 1, front") } else { tl!("Second side") };
        p.text(pos2(left + w * s / 2.0, top + h * s + 2.0), egui::Align2::CENTER_TOP, caption, egui::FontId::proportional(11.0), weak);
    }
}

impl PdfCraftApp {
    /// Opens Imposition over the active document, on `mode` (booklet, nup, step) when given.
    pub(crate) fn open_impose(&mut self, ctx: &egui::Context, mode: Option<&str>) {
        let Some((i, id)) = self.active_ids() else { return };
        let geometry = match self.session.imposition_pages(id) {
            Ok(g) if !g.is_empty() => Arc::new(g),
            Ok(_) => return,
            Err(e) => {
                self.notify_fmt("Couldn't impose: {e}", &[("e", &e.to_string())]);
                return;
            }
        };
        let current = self.views[i].current();
        let count = geometry.len();
        let facts = Facts { geometry, current };
        let mut dialog = HostedParamDialog::new(ctx, KEY, DialogFields::new(), move |fields| {
            let laid = preview(fields, &facts);
            let geometry = Arc::clone(&facts.geometry);
            let reason = laid.as_ref().err().cloned();
            let mut dialog = ParamDialog::new(KEY, tl!("Imposition"), Vec::<Param>::new())
                .tabs(tabs(count, facts.current))
                .values(Bind::bound(fields))
                // v2: the defaults became edge to edge (no margin, no marks); values remembered
                // under the old key would keep the 5 mm margin.
                .remember(SaveKey::new("pdfcraft.impose.v2"))
                .closable(true)
                .ok_label(Label::from(tl!("Impose")))
                .ok_enabled(laid.is_ok())
                .shaped(|d| d.resizable(true))
                .below(move |ui: &mut egui::Ui, _: &DialogFields| draw_preview(ui, &laid, &geometry));
            if let Some(reason) = reason {
                dialog = dialog.ok_reason(Label::from(reason));
            }
            dialog
        });
        // Every document starts on all of its pages; the rest is remembered. The background's
        // name shows only while its file is still in hand.
        dialog.set_field("range", PageRangeOptions::field_value(&PageRange::default()));
        let chosen = self.impose_background.as_ref().map(|(name, _)| name.clone()).unwrap_or_default();
        dialog.set_field("bg.path", FieldValue::Text(chosen));
        if let Some(mode) = mode {
            dialog.set_field("mode", FieldValue::from(mode));
        }
        crate::dialogs::host::open(self, dialog);
    }

    /// Imposes the active document when the dialog was answered with Impose, and opens the result.
    pub(crate) fn impose_pass(&mut self, ctx: &egui::Context) {
        let dialog = dialog_id(KEY);
        // Browse on the Background tab: pick the PDF through the host's file service.
        if self.dialogs.get_mut_by_id::<HostedParamDialog>(dialog).and_then(|d| d.pick_path()).is_some() {
            let serial = self.dialogs.open_serial(dialog);
            let pick = craft::host::PickRequest::open("impose-background").filter(tl!("PDF files"), &["pdf"]);
            let target = self.pick_target(self.active_ids().map(|(_, doc)| doc));
            self.pick_file(pick, target, move |app: &mut PdfCraftApp, _: &egui::Context, picked| {
                match app.read_picked(picked).map(|files| files.into_iter().next()) {
                    Ok(Some((name, bytes))) => app.impose_background_picked(serial, name, bytes),
                    Ok(None) => {}
                    Err((name, e)) => app.notify_fmt("Couldn't read {name}: {e}", &[("name", &name), ("e", &e)]),
                }
            });
        }
        let Some(answer) = self.dialogs.take_by_id::<HostedParamDialog>(dialog) else { return };
        let DialogResult::Ok(result) = answer else { return };
        let Some((i, id)) = self.active_ids() else { return };
        let geometry = match self.session.imposition_pages(id) {
            Ok(g) => Arc::new(g),
            Err(e) => {
                self.notify_fmt("Couldn't impose: {e}", &[("e", &e.to_string())]);
                return;
            }
        };
        let facts = Facts { geometry, current: self.views[i].current() };
        let (common, job) = match plan(&result.fields, &facts) {
            Ok(p) => p,
            Err(e) => {
                self.notify_fmt("Couldn't impose: {e}", &[("e", &e)]);
                return;
            }
        };
        let f = &result.fields;
        let background = match (f.text("bg").unwrap_or("none"), &self.impose_background) {
            ("none", _) | (_, None) => None,
            (mode, Some((name, bytes))) => Some(ImposeBackground {
                name: name.clone(),
                bytes: Arc::clone(bytes),
                page: (mode == "same").then(|| f.int("bg.page").unwrap_or(1).max(1) as usize - 1),
            }),
        };
        match self.session.impose_pdf_with(id, &common, &job, background.as_ref()) {
            Ok((bytes, report)) => {
                result.remember(ctx);
                let stem = self.session.get(id).map(|d| strip_pdf(&d.name).to_string()).unwrap_or_default();
                for w in &report.warnings {
                    self.notify(w.clone());
                }
                let message = fmt(tl!("Imposed on {n} sheet sides"), &[("n", &report.sheets.to_string())]);
                self.open_created(&format!("{stem} (imposed).pdf"), Arc::new(bytes), &message);
            }
            Err(e) => self.notify_fmt("Couldn't impose: {e}", &[("e", &e.to_string())]),
        }
    }
}

impl PdfCraftApp {
    /// The PDF Browse chose for the background, if the same dialog is still open.
    fn impose_background_picked(&mut self, serial: Option<u64>, name: String, bytes: Vec<u8>) {
        let dialog = dialog_id(KEY);
        if self.dialogs.open_serial(dialog) != serial {
            return;
        }
        if !bytes.starts_with(b"%PDF") {
            self.notify_fmt("{name} is not a PDF", &[("name", &name)]);
            return;
        }
        self.impose_background = Some((name.clone(), Arc::new(bytes)));
        if let Some(d) = self.dialogs.get_mut_by_id::<HostedParamDialog>(dialog) {
            d.set_field("bg.path", FieldValue::Text(name));
        }
    }
}
