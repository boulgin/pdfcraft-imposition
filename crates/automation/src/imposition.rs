//! Prepress imposition tools: booklets, n-up and step & repeat on press sheets
//! (`pdfcraft-imposition`). Lengths are millimetres unless `units` says otherwise.

use pdfcraft_engine::imposition::{
    self as imp, Binding, Booklet, BookletMethod, Common, Flip, Job, Margins, NUp, Order, Orientation, Rotate, Scale, StepRepeat,
};
use pdfcraft_engine::print::{self, Subset};
use serde_json::{Map, Value, json};

use crate::tools::ToolDef;
use crate::{Args, Automation, Result, ToolError, failed, write_atomic};

fn bad(m: impl Into<String>) -> ToolError {
    ToolError::InvalidArgs(m.into())
}

/// The arguments every imposition tool takes.
fn common_props() -> Map<String, Value> {
    let len = |d: &str| json!({ "type": "number", "minimum": 0, "description": d });
    let props = json!({
        "doc": { "type": "integer", "minimum": 1, "description": "Document id from doc_open or doc_list." },
        "path": { "type": "string", "description": "Where to save the imposed PDF (relative to --root when set)." },
        "pages": { "type": "string", "description": "Pages to impose, as doc_print takes them (\"1-8, 12\"; labels allowed); default all, in order." },
        "units": { "type": "string", "enum": ["mm", "pt", "in"], "description": "Unit of every length argument (default mm)." },
        "sheet": { "type": "string", "description": "Press sheet: a name (SRA3 default, SRA4, SRA2, SRA3+, A0–A6, B1–B5, RA1–RA3, Letter, Legal, Tabloid, 12x18in, 13x19in) or a size such as 320x450mm or 13x19in." },
        "orientation": { "type": "string", "enum": ["auto", "portrait", "landscape"], "description": "auto (default) turns the sheet the way the layout fits best." },
        "margin": len("Non-printing margin on every side of the sheet (gripper; default 5 mm)."),
        "margins": { "type": "array", "items": { "type": "number", "minimum": 0 }, "minItems": 4, "maxItems": 4, "description": "Margins [left, bottom, right, top], instead of margin." },
        "bleed": len("Bleed shown past each trim edge (default 3 mm), up to the page's bleed box and half a gutter."),
        "scale": { "type": ["number", "string"], "description": "100 (default: the trim size), another percentage, or \"fit\" to fill the sheet." },
        "use_trim_box": { "type": "boolean", "description": "Place pages by their trim box (default true) or by the whole page." },
        "background": { "type": "string", "description": "A PDF (relative to --root when set) to put behind every page before imposing; the document itself is not changed." },
        "background_page": { "type": ["integer", "string"], "description": "Which of its pages: a page number (default 1) behind every page, or \"each\" for page by page (its page 1 behind page 1 and so on, repeating)." },
        "fit_pages": { "type": "boolean", "description": "Scale every page to the job's common size (the largest page's), so slightly smaller pages fill their place instead of leaving white round them (default false; the result's warnings name such pages)." },
        "marks": { "type": "array", "items": { "type": "string", "enum": ["crop", "fold", "none"] }, "description": "Printer's marks in registration colour (default crop and fold)." },
        "mark_offset": len("Gap from the trim to the marks (default 3 mm; at least the bleed)."),
        "mark_length": len("Length of the marks (default 5 mm)."),
        "mark_weight": { "type": "number", "minimum": 0.05, "maximum": 4, "description": "Line weight of the marks in points (default 0.25)." },
        "comments_forms": { "type": "string", "enum": ["document", "document-and-markups", "document-and-stamps", "form-fields-only"], "description": "Which comments print (default document)." },
    });
    props.as_object().cloned().unwrap_or_default()
}

fn def(name: &'static str, title: &'static str, description: &'static str, extra: Value) -> ToolDef {
    let mut props = common_props();
    if let Some(e) = extra.as_object() {
        props.extend(e.clone());
    }
    ToolDef {
        name,
        title,
        description,
        input_schema: json!({ "type": "object", "properties": props, "required": ["doc", "path"], "additionalProperties": false }),
        read_only: false,
        destructive: true,
        command: None,
    }
}

/// The imposition tools' table entries.
pub(crate) fn tools() -> Vec<ToolDef> {
    let gap = json!({ "type": "array", "items": { "type": "number", "minimum": 0 }, "minItems": 1, "maxItems": 2, "description": "Gutter between cells: [both] or [between columns, between rows] (default 0)." });
    let rotate = json!({ "type": ["string", "integer"], "description": "none (default), auto (a quarter turn when it fits more or larger), or 90/180/270 degrees clockwise." });
    let len = |d: &str| json!({ "type": "number", "minimum": 0, "maximum": 50, "description": d });
    vec![
        ToolDef {
            name: "doc_set_bleeds",
            title: "Set bleeds",
            description: "Bleed as page boxes (/TrimBox the finished page, /BleedBox trim plus bleed), which imposition and other prepress tools read. action inside (default): the page keeps its size and its outer band becomes the bleed, the trim moving in. outside: the page grows round its trim by the bleed; mirror (default true) fills the new band with the page's edge mirrored across the trim. remove: the trim and bleed boxes go, the page keeps its size. crop: the page is cut to its trim. sides all (default), three (all but the fold: odd pages fold on the left for a left-bound book, even pages on the right; fold right swaps them) or each (left, top, right, bottom). apply all, even or odd pages. Sizes in mm unless units says otherwise. One undo step.",
            input_schema: json!({ "type": "object", "properties": {
                "doc": { "type": "integer", "minimum": 1 },
                "action": { "type": "string", "enum": ["inside", "outside", "remove", "crop"] },
                "sides": { "type": "string", "enum": ["all", "three", "each"] },
                "size": len("Bleed on each side that gets one (default 3 mm)."),
                "fold": { "type": "string", "enum": ["left", "right"], "description": "sides three: the binding edge (default left)." },
                "left": len("sides each."), "top": len("sides each."), "right": len("sides each."), "bottom": len("sides each."),
                "apply": { "type": "string", "enum": ["all", "even", "odd"] },
                "mirror": { "type": "boolean", "description": "action outside: fill the new bleed with the page's edge mirrored across the trim (default true)." },
                "units": { "type": "string", "enum": ["mm", "pt", "in"] },
            }, "required": ["doc"], "additionalProperties": false }),
            read_only: false,
            destructive: false,
            command: None,
        },
        def(
            "doc_impose_booklet",
            "Impose a booklet",
            "Prepress booklet on press sheets, two pages a side, both sides (turn on the short edge): method saddle (one nested signature, stitched through the fold; default) or perfect (signatures of sheets_per_signature sheets gathered in order, for gluing). binding left or right; creep (per sheet from the outside, toward the fold); spine_gap between the pages of a spread. Pages are placed by their trim boxes at 100% unless scale says otherwise, padded with blank pages to whole signatures; bleed stops at the fold. Crop marks round the spread and fold marks. Returns the sheets, signatures and any warnings.",
            json!({
                "method": { "type": "string", "enum": ["saddle", "perfect"] },
                "sheets_per_signature": { "type": "integer", "minimum": 1, "maximum": imp::MAX_SHEETS_PER_SIGNATURE, "description": "Perfect binding: sheets folded into each signature (default 4: 16 pages)." },
                "binding": { "type": "string", "enum": ["left", "right"] },
                "creep": { "type": "number", "minimum": 0, "description": "Creep compensation per sheet (default 0)." },
                "spine_gap": { "type": "number", "minimum": 0, "description": "Gap between the two pages of a spread (default 0; the grind-off for perfect binding)." },
            }),
        ),
        def(
            "doc_impose_nup",
            "Impose pages n-up",
            "Different pages in a cols × rows grid on press sheets, placed by their trim boxes, with gutters (gap), bleed up to half a gutter and crop marks clear of every picture. order rows (default), rows-reversed, columns, columns-reversed or cut-stack (each cell runs through the stack, so cutting and piling the cells keeps page order). rotate turns the pages.",
            json!({
                "cols": { "type": "integer", "minimum": 1, "maximum": 99 },
                "rows": { "type": "integer", "minimum": 1, "maximum": 99 },
                "order": { "type": "string", "enum": ["rows", "rows-reversed", "columns", "columns-reversed", "cut-stack"] },
                "gap": gap.clone(),
                "rotate": rotate.clone(),
                "duplex": { "type": "string", "enum": ["none", "turn", "tumble"], "description": "Two-sided: pages in pairs (front, back), each back behind its front for the sheet turned side to side (turn) or head to foot (tumble); the order, cut-stack too, places the pairs." },
            }),
        ),
        def(
            "doc_impose_step_repeat",
            "Step and repeat",
            "Each page repeated to fill a press sheet (business cards, labels), one sheet side a page; cols and rows default to as many as fit with room for bleed and marks. duplex turn or tumble takes the pages in pairs, front and back, and lays each back out to back up its front when the sheet is turned over side to side (work & turn) or head to foot (work & tumble). gap, rotate and marks as doc_impose_nup.",
            json!({
                "cols": { "type": "integer", "minimum": 1, "maximum": 99 },
                "rows": { "type": "integer", "minimum": 1, "maximum": 99 },
                "gap": gap,
                "rotate": rotate,
                "duplex": { "type": "string", "enum": ["none", "turn", "tumble"] },
            }),
        ),
    ]
}

/// A length argument in `unit`.
fn length(a: &Args, key: &str, unit: f64) -> Result<Option<f64>> {
    Ok(a.opt_num(key)?.map(|v| v * unit))
}

fn unit(a: &Args) -> Result<f64> {
    match a.opt_str("units")?.unwrap_or("mm") {
        "mm" => Ok(imp::mm(1.0)),
        "pt" => Ok(1.0),
        "in" => Ok(72.0),
        u => Err(bad(format!("unknown units {u:?}: mm, pt or in"))),
    }
}

fn gap(a: &Args, u: f64) -> Result<(f64, f64)> {
    let Some(v) = a.get("gap") else { return Ok((0.0, 0.0)) };
    let nums: Option<Vec<f64>> = v.as_array().map(|a| a.iter().filter_map(Value::as_f64).collect());
    match nums.as_deref() {
        Some([g]) => Ok((g * u, g * u)),
        Some([x, y]) => Ok((x * u, y * u)),
        _ => Err(Args::wrong("gap", "[gap] or [between columns, between rows]")),
    }
}

fn rotate(a: &Args) -> Result<Rotate> {
    match a.get("rotate") {
        None => Ok(Rotate::None),
        Some(Value::String(s)) => match s.as_str() {
            "none" | "0" => Ok(Rotate::None),
            "auto" => Ok(Rotate::Auto),
            "90" => Ok(Rotate::Clockwise(1)),
            "180" => Ok(Rotate::Clockwise(2)),
            "270" => Ok(Rotate::Clockwise(3)),
            _ => Err(Args::wrong("rotate", "none, auto, 90, 180 or 270")),
        },
        Some(Value::Number(n)) => match n.as_i64() {
            Some(0) => Ok(Rotate::None),
            Some(90) => Ok(Rotate::Clockwise(1)),
            Some(180) => Ok(Rotate::Clockwise(2)),
            Some(270) => Ok(Rotate::Clockwise(3)),
            _ => Err(Args::wrong("rotate", "0, 90, 180 or 270")),
        },
        Some(_) => Err(Args::wrong("rotate", "none, auto, 90, 180 or 270")),
    }
}

fn count(a: &Args, key: &str) -> Result<Option<usize>> {
    a.opt_int(key)?.map(|n| usize::try_from(n).map_err(|_| Args::wrong(key, "a count from 1"))).transpose()
}

impl Automation {
    /// `doc_set_bleeds`.
    pub(crate) fn doc_set_bleeds(&mut self, a: &Args) -> Result<Value> {
        use pdfcraft_engine::bleeds::{self, BleedAction, BleedSides, FoldEdge, Parity};
        let u = unit(a)?;
        let size = length(a, "size", u)?.unwrap_or(imp::mm(3.0));
        let side = |k: &str| -> Result<f64> { Ok(length(a, k, u)?.unwrap_or(imp::mm(3.0))) };
        let sides = match a.opt_str("sides")?.unwrap_or("all") {
            "all" => BleedSides::All(size),
            "three" => BleedSides::ExceptFold(size, if a.opt_str("fold")? == Some("right") { FoldEdge::Right } else { FoldEdge::Left }),
            "each" => BleedSides::Each([side("left")?, side("bottom")?, side("right")?, side("top")?]),
            s => return Err(bad(format!("unknown sides {s:?}"))),
        };
        let action = match a.opt_str("action")?.unwrap_or("inside") {
            "inside" => BleedAction::Inside(sides),
            "outside" => BleedAction::Outside(sides, a.opt_bool("mirror")?.unwrap_or(true)),
            "remove" => BleedAction::Remove,
            "crop" => BleedAction::CropToTrim,
            x => return Err(bad(format!("unknown action {x:?}"))),
        };
        let parity = match a.opt_str("apply")?.unwrap_or("all") {
            "all" => Parity::All,
            "even" => Parity::Even,
            "odd" => Parity::Odd,
            p => return Err(bad(format!("unknown apply {p:?}"))),
        };
        let frames = bleeds::frames(self.doc(a)?);
        let pages: Vec<usize> = (0..frames.len()).collect();
        let edit = bleeds::bleed_edit(&frames, &pages, action, parity).map_err(bad)?;
        self.apply(a, edit)
    }

    /// The settings every imposition tool shares, for document `a.doc`.
    fn imposition_common(&mut self, a: &Args) -> Result<Common> {
        let u = unit(a)?;
        let doc = self.doc(a)?;
        let count = doc.info.pages.len();
        let labels: Vec<String> = doc.info.pages.iter().map(|p| p.label.clone()).collect();
        let pages = match a.opt_str("pages")? {
            None => Vec::new(),
            Some(r) => print::select_pages(count, Some(r), &labels, Subset::All, false).map_err(|e| bad(e.to_string()))?,
        };
        let mut c = Common { pages, ..Common::default() };
        if let Some(s) = a.opt_str("sheet")? {
            c.sheet = imp::sheet_size(s).map_err(|e| bad(e.to_string()))?;
        }
        c.orientation = match a.opt_str("orientation")?.unwrap_or("auto") {
            "auto" => Orientation::Auto,
            "portrait" => Orientation::Portrait,
            "landscape" => Orientation::Landscape,
            o => return Err(bad(format!("unknown orientation {o:?}"))),
        };
        if let Some(m) = length(a, "margin", u)? {
            c.margins = Margins::all(m);
        }
        if let Some(v) = a.get("margins") {
            let m: Vec<f64> = v.as_array().map(|a| a.iter().filter_map(Value::as_f64).map(|x| x * u).collect()).unwrap_or_default();
            let [left, bottom, right, top] = m.as_slice() else { return Err(Args::wrong("margins", "[left, bottom, right, top]")) };
            c.margins = Margins { left: *left, bottom: *bottom, right: *right, top: *top };
        }
        if let Some(b) = length(a, "bleed", u)? {
            c.bleed = b;
        }
        c.scale = match a.get("scale") {
            None => Scale::Actual,
            Some(Value::String(s)) if s == "fit" => Scale::Fit,
            Some(Value::Number(n)) => match n.as_f64() {
                Some(p) if (p - 100.0).abs() < 1e-9 => Scale::Actual,
                Some(p) => Scale::Percent(p),
                None => return Err(Args::wrong("scale", "a percentage or \"fit\"")),
            },
            Some(_) => return Err(Args::wrong("scale", "a percentage or \"fit\"")),
        };
        if let Some(t) = a.opt_bool("use_trim_box")? {
            c.use_trim_box = t;
        }
        if let Some(t) = a.opt_bool("fit_pages")? {
            c.fit_pages = t;
        }
        if a.get("marks").is_some() {
            let names = a.strs("marks")?;
            c.marks.crop = names.contains(&"crop");
            c.marks.fold = names.contains(&"fold");
        }
        if let Some(v) = length(a, "mark_offset", u)? {
            c.marks.offset = v;
        }
        if let Some(v) = length(a, "mark_length", u)? {
            c.marks.length = v;
        }
        if let Some(v) = a.opt_num("mark_weight")? {
            c.marks.weight = v;
        }
        if let Some(cf) = a.opt_str("comments_forms")? {
            c.content = print::names::parse_content(cf).ok_or_else(|| Args::wrong("comments_forms", "a comments & forms choice"))?;
        }
        Ok(c)
    }

    fn imposition_job(name: &str, a: &Args, u: f64) -> Result<Job> {
        Ok(match name {
            "doc_impose_booklet" => {
                let method = match a.opt_str("method")?.unwrap_or("saddle") {
                    "saddle" => BookletMethod::Saddle,
                    "perfect" => BookletMethod::Perfect { sheets_per_signature: count(a, "sheets_per_signature")?.unwrap_or(4) },
                    m => return Err(bad(format!("unknown method {m:?}"))),
                };
                let binding = match a.opt_str("binding")?.unwrap_or("left") {
                    "left" => Binding::Left,
                    "right" => Binding::Right,
                    b => return Err(bad(format!("unknown binding {b:?}"))),
                };
                Job::Booklet(Booklet {
                    method,
                    binding,
                    creep: length(a, "creep", u)?.unwrap_or(0.0),
                    spine_gap: length(a, "spine_gap", u)?.unwrap_or(0.0),
                })
            }
            "doc_impose_nup" => Job::NUp(NUp {
                cols: count(a, "cols")?.unwrap_or(2),
                rows: count(a, "rows")?.unwrap_or(2),
                order: match a.opt_str("order")?.unwrap_or("rows") {
                    "rows" => Order::Rows,
                    "rows-reversed" => Order::RowsReversed,
                    "columns" => Order::Columns,
                    "columns-reversed" => Order::ColumnsReversed,
                    "cut-stack" => Order::CutStack,
                    o => return Err(bad(format!("unknown order {o:?}"))),
                },
                gap: gap(a, u)?,
                rotate: rotate(a)?,
                duplex: match a.opt_str("duplex")?.unwrap_or("none") {
                    "none" => None,
                    "turn" => Some(Flip::Turn),
                    "tumble" => Some(Flip::Tumble),
                    d => return Err(bad(format!("unknown duplex {d:?}"))),
                },
            }),
            _ => Job::StepRepeat(StepRepeat {
                cols: count(a, "cols")?,
                rows: count(a, "rows")?,
                gap: gap(a, u)?,
                rotate: rotate(a)?,
                duplex: match a.opt_str("duplex")?.unwrap_or("none") {
                    "none" => None,
                    "turn" => Some(Flip::Turn),
                    "tumble" => Some(Flip::Tumble),
                    d => return Err(bad(format!("unknown duplex {d:?}"))),
                },
            }),
        })
    }

    /// `doc_impose_booklet`, `doc_impose_nup` and `doc_impose_step_repeat`.
    pub(crate) fn doc_impose(&mut self, name: &str, a: &Args) -> Result<Value> {
        let common = self.imposition_common(a)?;
        let job = Self::imposition_job(name, a, unit(a)?)?;
        let path = self.resolve(a.str("path")?, true)?;
        let id = self.doc(a)?.id;
        let background = match a.opt_str("background")? {
            None => None,
            Some(p) => {
                let file = self.resolve(p, false)?;
                let bytes = crate::read_input(&file)?;
                let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let page = match a.get("background_page") {
                    None => Some(0),
                    Some(Value::String(s)) if s == "each" => None,
                    Some(v) => match v.as_i64() {
                        Some(n) if n >= 1 => Some(usize::try_from(n - 1).map_err(|_| Args::wrong("background_page", "a page number or \"each\""))?),
                        _ => return Err(Args::wrong("background_page", "a page number or \"each\"")),
                    },
                };
                Some(pdfcraft_engine::ImposeBackground { name, bytes: std::sync::Arc::new(bytes), page })
            }
        };
        let (bytes, report) = self.session.impose_pdf_with(id, &common, &job, background.as_ref()).map_err(failed)?;
        write_atomic(&path, &bytes)?;
        Ok(json!({
            "path": path.to_string_lossy(),
            "bytes": bytes.len(),
            "sheets": report.sheets,
            "sheet_mm": [imp::to_mm(report.sheet.0), imp::to_mm(report.sheet.1)],
            "per_side": report.slots_per_side,
            "blank": report.blank_slots,
            "scale_percent": report.scale * 100.0,
            "signatures": report.signatures,
            "rotated": report.rotated,
            "warnings": report.warnings,
        }))
    }
}
