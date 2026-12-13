use super::*;

const EPS: f64 = 0.01;

fn a4() -> PageGeometry {
    PageGeometry::plain((mm(210.0), mm(297.0)))
}

fn pages(n: usize, g: PageGeometry) -> Vec<PageGeometry> {
    vec![g; n]
}

fn common() -> Common {
    Common { sheet: sheet_size("SRA3").unwrap(), ..Common::default() }
}

/// The part of a placement that shows on the sheet.
fn shown(p: &Placement) -> [f64; 4] {
    p.matrix.bbox(p.clip)
}

fn overlap(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] < b[2] - EPS && b[0] < a[2] - EPS && a[1] < b[3] - EPS && b[1] < a[3] - EPS
}

fn saddle() -> Job {
    Job::Booklet(Booklet { method: BookletMethod::Saddle, ..Booklet::default() })
}

#[test]
fn saddle_booklet_puts_each_page_once_on_nested_spreads() {
    let geo = pages(10, PageGeometry::plain((mm(148.0), mm(210.0))));
    let c = Common { sheet: sheet_size("A4").unwrap(), margins: Margins::all(0.0), bleed: 0.0, marks: Marks::none(), ..Common::default() };
    let out = layout(&geo, &c, &saddle()).unwrap();
    // 10 pages pad to 12: three sheets, both sides.
    assert_eq!(out.sheets.len(), 6);
    assert_eq!(out.report.blank_slots, 2);
    let mut seen: Vec<usize> = out.sheets.iter().flat_map(|s| s.placed.iter().map(|p| p.page)).collect();
    seen.sort_unstable();
    assert_eq!(seen, (0..10).collect::<Vec<_>>());
    // Facing pages of a nested signature add up to the padded count less one.
    for s in &out.sheets {
        if let [a, b] = s.placed.as_slice() {
            assert_eq!(a.page + b.page, 11);
        }
    }
}

#[test]
fn perfect_binding_keeps_each_spread_inside_its_signature() {
    let geo = pages(20, a4());
    let c = Common { sheet: sheet_size("SRA2").unwrap(), marks: Marks::none(), ..Common::default() };
    let job = Job::Booklet(Booklet { method: BookletMethod::Perfect { sheets_per_signature: 2 }, spine_gap: mm(4.0), ..Booklet::default() });
    let out = layout(&geo, &c, &job).unwrap();
    assert_eq!(out.report.signatures, 3);
    for s in &out.sheets {
        let sig: Vec<usize> = s.placed.iter().map(|p| p.page / 8).collect();
        assert!(sig.windows(2).all(|w| w[0] == w[1]), "a spread mixes signatures: {:?}", s.placed);
    }
}

#[test]
fn right_binding_swaps_the_sides_of_a_spread() {
    let geo = pages(8, a4());
    let c = Common { marks: Marks::none(), ..common() };
    let left = layout(&geo, &c, &saddle()).unwrap();
    let right = layout(&geo, &c, &Job::Booklet(Booklet { binding: Binding::Right, ..Booklet::default() })).unwrap();
    let leftmost = |s: &Sheet| s.placed.iter().min_by(|a, b| shown(a)[0].total_cmp(&shown(b)[0])).map(|p| p.page);
    let rightmost = |s: &Sheet| s.placed.iter().max_by(|a, b| shown(a)[0].total_cmp(&shown(b)[0])).map(|p| p.page);
    assert_eq!(leftmost(&left.sheets[0]), rightmost(&right.sheets[0]));
}

#[test]
fn creep_moves_inner_sheets_toward_the_fold_and_bleed_stops_at_it() {
    let geo = pages(16, a4());
    let c = Common { marks: Marks::none(), ..common() };
    let job = Job::Booklet(Booklet { creep: 1.0, ..Booklet::default() });
    let out = layout(&geo, &c, &job).unwrap();
    let fold = out.report.sheet.0 / 2.0;
    let left_trim_right = |s: &Sheet| s.placed[0].matrix.0[4] + mm(210.0);
    // Sheet 0's front and sheet 3's front: the inner one sits nearer (past) the fold.
    assert!(left_trim_right(&out.sheets[6]) > left_trim_right(&out.sheets[0]));
    for s in &out.sheets {
        let [l, r] = [shown(&s.placed[0]), shown(&s.placed[1])];
        assert!(l[2] <= fold + EPS && r[0] >= fold - EPS, "picture crosses the fold");
    }
}

#[test]
fn a_spread_too_big_for_the_sheet_is_refused_and_fit_shrinks_it() {
    let geo = pages(4, a4());
    let c = Common { sheet: sheet_size("A4").unwrap(), ..Common::default() };
    let err = layout(&geo, &c, &saddle()).unwrap_err();
    assert!(err.to_string().contains("doesn't fit"));
    let fit = layout(&geo, &Common { scale: Scale::Fit, ..c }, &saddle()).unwrap();
    assert!(fit.report.scale < 1.0);
}

#[test]
fn cut_and_stack_gives_each_cell_a_run_of_consecutive_pages() {
    let geo = pages(12, PageGeometry::plain((mm(90.0), mm(50.0))));
    let job = Job::NUp(NUp { cols: 2, rows: 2, order: Order::CutStack, ..NUp::default() });
    let out = layout(&geo, &common(), &job).unwrap();
    assert_eq!(out.sheets.len(), 3);
    // Cell k of sheet s holds page k × 3 + s.
    for (s, sheet) in out.sheets.iter().enumerate() {
        let mut cells: Vec<(f64, f64, usize)> = sheet.placed.iter().map(|p| (-shown(p)[3], shown(p)[0], p.page)).collect();
        cells.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let got: Vec<usize> = cells.iter().map(|c| c.2).collect();
        assert_eq!(got, (0..4).map(|k| k * 3 + s).collect::<Vec<_>>());
    }
}

#[test]
fn step_and_repeat_fills_the_sheet_without_pictures_overlapping() {
    let card = PageGeometry { size: (mm(96.0), mm(56.0)), trim: [mm(3.0), mm(3.0), mm(93.0), mm(53.0)], bleed: [0.0, 0.0, mm(96.0), mm(56.0)] };
    let small = layout(&[card], &common(), &Job::StepRepeat(StepRepeat::default())).unwrap();
    let big = layout(&[card], &Common { sheet: sheet_size("SRA2").unwrap(), ..common() }, &Job::StepRepeat(StepRepeat::default())).unwrap();
    assert!(big.report.slots_per_side > small.report.slots_per_side);
    for out in [&small, &big] {
        let sheet = &out.sheets[0];
        let pics: Vec<[f64; 4]> = sheet.placed.iter().map(shown).collect();
        for (i, a) in pics.iter().enumerate() {
            assert!(a[0] >= -EPS && a[1] >= -EPS && a[2] <= out.report.sheet.0 + EPS && a[3] <= out.report.sheet.1 + EPS);
            assert!(pics[i + 1..].iter().all(|b| !overlap(*a, *b)), "pictures overlap");
        }
        // No mark runs over a picture.
        for l in &sheet.reg_lines {
            let r = [l[0].min(l[2]), l[1].min(l[3]), l[0].max(l[2]), l[1].max(l[3])];
            let inside = |p: &[f64; 4]| r[0] > p[0] + EPS && r[2] < p[2] - EPS && r[1] > p[1] + EPS && r[3] < p[3] - EPS;
            assert!(!pics.iter().any(inside), "a mark lies on a picture");
        }
    }
}

#[test]
fn rotating_automatically_fits_at_least_as_many() {
    let card = PageGeometry::plain((mm(90.0), mm(50.0)));
    let upright = layout(&[card], &common(), &Job::StepRepeat(StepRepeat::default())).unwrap();
    let auto = layout(&[card], &common(), &Job::StepRepeat(StepRepeat { rotate: Rotate::Auto, ..StepRepeat::default() })).unwrap();
    assert!(auto.report.slots_per_side >= upright.report.slots_per_side);
}

#[test]
fn a_work_and_turn_back_mirrors_its_front() {
    let card = PageGeometry::plain((mm(90.0), mm(50.0)));
    let c = Common { margins: Margins { left: mm(20.0), ..Margins::all(mm(5.0)) }, ..common() };
    for flip in [Flip::Turn, Flip::Tumble] {
        let job = Job::StepRepeat(StepRepeat { duplex: Some(flip), ..StepRepeat::default() });
        let out = layout(&[card, card], &c, &job).unwrap();
        let (w, h) = out.report.sheet;
        let front: Vec<[f64; 4]> = out.sheets[0].placed.iter().map(shown).collect();
        let back: Vec<[f64; 4]> = out.sheets[1].placed.iter().map(shown).collect();
        for f in &front {
            let m = match flip {
                Flip::Turn => [w - f[2], f[1], w - f[0], f[3]],
                Flip::Tumble => [f[0], h - f[3], f[2], h - f[1]],
            };
            assert!(back.iter().any(|b| b.iter().zip(m.iter()).all(|(p, q)| (p - q).abs() < EPS)), "{flip:?}: no back for a front");
        }
        // A tumbled back is upside down: its matrix turns the page half a turn.
        let a = out.sheets[1].placed[0].matrix.0[0];
        assert_eq!(a < 0.0, flip == Flip::Tumble);
    }
}

#[test]
fn the_trim_box_is_placed_at_its_size_and_bleed_shows_past_it() {
    let g = PageGeometry { size: (mm(216.0), mm(303.0)), trim: [mm(3.0), mm(3.0), mm(213.0), mm(300.0)], bleed: [0.0, 0.0, mm(216.0), mm(303.0)] };
    let c = Common { bleed: mm(3.0), ..common() };
    let out = layout(&[g], &c, &Job::NUp(NUp { cols: 1, rows: 1, ..NUp::default() })).unwrap();
    let p = &out.sheets[0].placed[0];
    let pic = shown(p);
    assert!((pic[2] - pic[0] - mm(216.0)).abs() < EPS, "trim plus bleed on both sides shows");
    let no_bleed = layout(&[g], &Common { bleed: 0.0, ..c }, &Job::NUp(NUp { cols: 1, rows: 1, ..NUp::default() })).unwrap();
    let pic = shown(&no_bleed.sheets[0].placed[0]);
    assert!((pic[2] - pic[0] - mm(210.0)).abs() < EPS, "without bleed only the trim shows");
}

#[test]
fn crop_marks_stay_out_of_a_tight_grid() {
    let geo = pages(4, PageGeometry::plain((mm(90.0), mm(50.0))));
    let job = Job::NUp(NUp { cols: 2, rows: 2, ..NUp::default() });
    let out = layout(&geo, &Common { bleed: 0.0, ..common() }, &job).unwrap();
    let sheet = &out.sheets[0];
    let pics: Vec<[f64; 4]> = sheet.placed.iter().map(shown).collect();
    let block = pics.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |a, p| [a[0].min(p[0]), a[1].min(p[1]), a[2].max(p[2]), a[3].max(p[3])]);
    assert!(!sheet.reg_lines.is_empty());
    for l in &sheet.reg_lines {
        let mid = ((l[0] + l[2]) / 2.0, (l[1] + l[3]) / 2.0);
        let inside = mid.0 > block[0] + EPS && mid.0 < block[2] - EPS && mid.1 > block[1] + EPS && mid.1 < block[3] - EPS;
        assert!(!inside, "a mark inside the block: {l:?}");
    }
}

#[test]
fn sheet_names_and_sizes_read_the_same() {
    let named = sheet_size("sra3").unwrap();
    let custom = sheet_size("320x450mm").unwrap();
    let bare = sheet_size("320×450").unwrap();
    assert!((named.0 - custom.0).abs() < EPS && (named.1 - custom.1).abs() < EPS);
    assert!((bare.0 - custom.0).abs() < EPS && (bare.1 - custom.1).abs() < EPS);
    let inches = sheet_size("13x19in").unwrap();
    assert!((inches.0 - 13.0 * 72.0).abs() < EPS);
    assert!(sheet_size("huge").is_err());
    assert!((parse_length("0,5cm", "mm").unwrap() - mm(5.0)).abs() < EPS);
    assert!(parse_length("3 furlongs", "mm").is_err());
}

#[test]
fn hostile_settings_are_refused_not_laid_out() {
    let geo = pages(2, a4());
    let bad = [
        Common { sheet: (f64::NAN, 100.0), ..common() },
        Common { sheet: (1.0e9, 1.0e9), ..common() },
        Common { bleed: -1.0, ..common() },
        Common { margins: Margins::all(mm(500.0)), ..common() },
        Common { scale: Scale::Percent(0.0), ..common() },
        Common { pages: vec![5], ..common() },
    ];
    for c in bad {
        assert!(layout(&geo, &c, &saddle()).is_err(), "{c:?}");
    }
    assert!(layout(&geo, &common(), &Job::NUp(NUp { cols: 0, ..NUp::default() })).is_err());
    assert!(layout(&geo, &common(), &Job::StepRepeat(StepRepeat { cols: Some(1000), rows: Some(1), ..StepRepeat::default() })).is_err());
    assert!(layout(&geo, &common(), &Job::Booklet(Booklet { creep: f64::INFINITY, ..Booklet::default() })).is_err());
    assert!(layout(&[], &common(), &saddle()).is_err());
}

#[test]
fn no_room_is_kept_for_bleed_the_pages_dont_have() {
    // Two A5 pages, without bleed and with 3 mm, as a booklet fitted to an A4 sheet with no margin.
    let plain = PageGeometry::plain((mm(148.0), mm(210.0)));
    let bled = PageGeometry { size: (mm(154.0), mm(216.0)), trim: [mm(3.0), mm(3.0), mm(151.0), mm(213.0)], bleed: [0.0, 0.0, mm(154.0), mm(216.0)] };
    let c = Common {
        sheet: sheet_size("A4").unwrap(),
        margins: Margins::all(0.0),
        bleed: mm(3.0),
        marks: Marks::none(),
        scale: Scale::Fit,
        ..Common::default()
    };
    let without = layout(&[plain; 4], &c, &saddle()).unwrap();
    let with = layout(&[bled; 4], &c, &saddle()).unwrap();
    assert!((without.report.scale - 1.0).abs() < 1e-6, "pages without bleed fill the sheet: {}", without.report.scale);
    assert!(with.report.scale < without.report.scale, "pages with bleed leave room for it");
}

#[test]
fn a_fitted_booklet_keeps_its_bleed_in_proportion_and_leaves_no_frame() {
    // A4 pages made with 3 mm bleed (216 × 303 mm), as a booklet fitted to an A4 sheet.
    let page = PageGeometry { size: (mm(216.0), mm(303.0)), trim: [mm(3.0), mm(3.0), mm(213.0), mm(300.0)], bleed: [0.0, 0.0, mm(216.0), mm(303.0)] };
    let c = Common { sheet: sheet_size("A4").unwrap(), margins: Margins::all(0.0), marks: Marks::none(), scale: Scale::Fit, ..Common::default() };
    let out = layout(&[page; 4], &c, &saddle()).unwrap();
    let (w, h) = out.report.sheet;
    for sheet in &out.sheets {
        let pics: Vec<[f64; 4]> = sheet.placed.iter().map(shown).collect();
        let all = pics.iter().fold([f64::MAX, f64::MAX, f64::MIN, f64::MIN], |a, p| [a[0].min(p[0]), a[1].min(p[1]), a[2].max(p[2]), a[3].max(p[3])]);
        let across = all[0] < EPS && all[2] > w - EPS;
        let down = all[1] < EPS && all[3] > h - EPS;
        assert!(across || down, "the picture reaches two opposite edges: {all:?} on {w} × {h}");
        // What white there is, is the aspect's difference only: under a millimetre a side here.
        assert!(all[0] < mm(1.0) && all[1] < mm(1.0) && w - all[2] < mm(1.0) && h - all[3] < mm(1.0), "{all:?}");
    }
}

#[test]
fn smaller_pages_are_named_and_can_be_made_to_fill() {
    let big = PageGeometry::plain((mm(218.5), mm(306.0)));
    let small = PageGeometry::plain((mm(216.0), mm(303.0)));
    let c = Common { sheet: sheet_size("A4").unwrap(), margins: Margins::all(0.0), marks: Marks::none(), scale: Scale::Fit, ..Common::default() };
    let pages = [big, small, big, small];
    let plain = layout(&pages, &c, &saddle()).unwrap();
    assert!(plain.report.warnings.first().is_some_and(|w| w.contains("2, 4")), "{:?}", plain.report.warnings);
    let fitted = layout(&pages, &Common { fit_pages: true, ..c.clone() }, &saddle()).unwrap();
    let width = |out: &Imposed, page: usize| out.sheets.iter().flat_map(|s| &s.placed).find(|p| p.page == page).map(|p| shown(p)[2] - shown(p)[0]);
    assert!(width(&plain, 1) < width(&plain, 0), "left alone, a smaller page is smaller on the sheet");
    assert!((width(&fitted, 1).unwrap() - width(&fitted, 0).unwrap()).abs() < mm(0.1), "fitted, it is the same size");
    assert!(layout(&[big; 4], &c, &saddle()).unwrap().report.warnings.is_empty(), "same-sized pages: no warning");
}

#[test]
fn two_sided_n_up_puts_each_back_behind_its_front() {
    // Eight pages, 2 × 2, work and turn: fronts 1 3 5 7, backs 4 2 / 8 6 (each row mirrored).
    let geo = pages(8, PageGeometry::plain((mm(90.0), mm(50.0))));
    let job = Job::NUp(NUp { duplex: Some(Flip::Turn), ..NUp::default() });
    let out = layout(&geo, &common(), &job).unwrap();
    assert_eq!(out.sheets.len(), 2, "one sheet, both sides");
    let rows = |sheet: &Sheet| {
        let mut cells: Vec<(f64, f64, usize)> = sheet.placed.iter().map(|p| (-shown(p)[3], shown(p)[0], p.page + 1)).collect();
        cells.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        cells.iter().map(|c| c.2).collect::<Vec<_>>()
    };
    assert_eq!(rows(&out.sheets[0]), [1, 3, 5, 7]);
    assert_eq!(rows(&out.sheets[1]), [4, 2, 8, 6]);
    // Each back lies exactly behind its front when the sheet turns over side to side.
    let w = out.report.sheet.0;
    for f in &out.sheets[0].placed {
        let r = shown(f);
        let behind = out.sheets[1].placed.iter().find(|b| b.page == f.page + 1).map(shown).unwrap();
        assert!((behind[0] - (w - r[2])).abs() < EPS && (behind[1] - r[1]).abs() < EPS);
    }
}

#[test]
fn two_sided_cut_and_stack_keeps_pairs_in_order_through_the_stack() {
    // Twelve pages = six pairs, 2 × 1 per side, cut and stack: three sheets; cell 1 runs pairs
    // 1, 2, 3 (pages 1/2, 3/4, 5/6), cell 2 pairs 4, 5, 6.
    let geo = pages(12, PageGeometry::plain((mm(90.0), mm(50.0))));
    let job = Job::NUp(NUp { cols: 2, rows: 1, order: Order::CutStack, duplex: Some(Flip::Turn), ..NUp::default() });
    let out = layout(&geo, &common(), &job).unwrap();
    assert_eq!(out.sheets.len(), 6);
    for s in 0..3 {
        let front = &out.sheets[2 * s];
        let back = &out.sheets[2 * s + 1];
        let mut f: Vec<usize> = front.placed.iter().map(|p| p.page).collect();
        f.sort_unstable();
        assert_eq!(f, [2 * s, 2 * (s + 3)], "sheet {s} fronts");
        let mut b: Vec<usize> = back.placed.iter().map(|p| p.page).collect();
        b.sort_unstable();
        assert_eq!(b, [2 * s + 1, 2 * (s + 3) + 1], "sheet {s} backs");
    }
}
