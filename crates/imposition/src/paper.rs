//! Press sheet sizes and lengths with units.

use crate::{ImposeError, invalid, mm};

/// Named sheet sizes (portrait width × height, in millimetres): ISO A and B, the SRA press
/// sizes, RA, and the North American sizes.
pub const SHEETS: [(&str, f64, f64); 27] = [
    ("A0", 841.0, 1189.0),
    ("A1", 594.0, 841.0),
    ("A2", 420.0, 594.0),
    ("A3", 297.0, 420.0),
    ("A4", 210.0, 297.0),
    ("A5", 148.0, 210.0),
    ("A6", 105.0, 148.0),
    ("B1", 707.0, 1000.0),
    ("B2", 500.0, 707.0),
    ("B3", 353.0, 500.0),
    ("B4", 250.0, 353.0),
    ("B5", 176.0, 250.0),
    ("SRA0", 900.0, 1280.0),
    ("SRA1", 640.0, 900.0),
    ("SRA2", 450.0, 640.0),
    ("SRA3", 320.0, 450.0),
    ("SRA3+", 330.0, 488.0),
    ("SRA4", 225.0, 320.0),
    ("RA1", 610.0, 860.0),
    ("RA2", 430.0, 610.0),
    ("RA3", 305.0, 430.0),
    ("Letter", 215.9, 279.4),
    ("Legal", 215.9, 355.6),
    ("Tabloid", 279.4, 431.8),
    ("12x18in", 304.8, 457.2),
    ("13x19in", 330.2, 482.6),
    ("Executive", 184.15, 266.7),
];

/// A length such as `3`, `3mm`, `0.5cm`, `0.125in` or `9pt`, in points; a bare number is in
/// `default_unit` (`mm`, `cm`, `in` or `pt`).
pub fn parse_length(text: &str, default_unit: &str) -> Result<f64, ImposeError> {
    let t = text.trim().to_ascii_lowercase();
    let split = t.find(|c: char| c.is_ascii_alphabetic() || c == '"').unwrap_or(t.len());
    let (num, unit) = t.split_at(split);
    let unit = if unit.is_empty() { default_unit } else { unit.trim() };
    let v: f64 = num.trim().replace(',', ".").parse().map_err(|_| invalid(format!("{text:?} is not a length")))?;
    if !v.is_finite() {
        return Err(invalid(format!("{text:?} is not a length")));
    }
    match unit {
        "mm" => Ok(mm(v)),
        "cm" => Ok(mm(v * 10.0)),
        "in" | "\"" => Ok(v * 72.0),
        "pt" => Ok(v),
        _ => Err(invalid(format!("unknown unit in {text:?}: use mm, cm, in or pt"))),
    }
}

/// A sheet by name (`SRA3`, `A3`, case ignored) or as `<w>x<h>` with an optional unit
/// (`320x450`, `320x450mm`, `13x19in`; a bare size is in millimetres). Portrait as named, in
/// points.
pub fn sheet_size(text: &str) -> Result<(f64, f64), ImposeError> {
    let t = text.trim();
    if let Some((_, w, h)) = SHEETS.iter().find(|(n, ..)| n.eq_ignore_ascii_case(t)) {
        return Ok((mm(*w), mm(*h)));
    }
    let lower = t.to_ascii_lowercase();
    let Some((w, h)) = lower.split_once(['x', '×', '*']) else {
        return Err(invalid(format!(
            "unknown sheet {t:?}: use a name ({}) or a size such as 320x450mm",
            SHEETS.iter().map(|(n, ..)| *n).collect::<Vec<_>>().join(", ")
        )));
    };
    // The unit written after the height applies to both sides.
    let unit_at = h.find(|c: char| c.is_ascii_alphabetic() || c == '"');
    let unit = unit_at.map_or("mm", |i| &h[i..]);
    let w_unit = if w.contains(|c: char| c.is_ascii_alphabetic()) { "" } else { unit };
    let w = parse_length(&format!("{w}{w_unit}"), "mm")?;
    let h = parse_length(h, unit)?;
    Ok((w, h))
}
