//! A form whose `/Resources` names the dictionary it is listed in, as LibreOffice writes one
//! resource dictionary for a page and all its forms: reached from the page, the reader refused
//! that reference as a cycle and the form drew with no resources (its text in the Helvetica
//! fallback, code by code). It inherits the enclosing resources instead.

use std::sync::Arc;

use pdfcraft_render::{PageRenderer, RenderConfig, RenderRequest, RequestKind};

fn pdf(objects: &[String]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).as_bytes());
    out
}

fn stream(dict: &str, content: &str) -> String {
    format!("<< {dict} /Length {} >>\nstream\n{content}\nendstream", content.len())
}

/// The colour at the middle of a 100 x 100 page drawing `/Outer`, a form (with group attributes
/// `group`) whose resources are object 5, the page's own, where `/Inner` paints the page red.
fn middle(group: &str) -> [u8; 3] {
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources 5 0 R >>".to_string(),
        stream("", "q /G gs /Outer Do Q"),
        "<< /XObject << /Outer 6 0 R /Inner 7 0 R >> /ExtGState << /G << /ca 0.99 /CA 0.99 >> >> >>".to_string(),
        stream(&format!("/Type /XObject /Subtype /Form /BBox [0 0 100 100] {group} /Resources 5 0 R"), "/Inner Do"),
        stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100]", "1 0 0 rg 0 0 100 100 re f"),
    ];
    let mut renderer = PageRenderer::new(Arc::new(pdf(&objects)), RenderConfig::default());
    let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale: 1.0, tag: 0, preview: false });
    assert!(page.error.is_none(), "{:?}", page.error);
    let (rgba, offset) = (page.rgba.to_vec(), usize::try_from((50 * page.width + 50) * 4).unwrap());
    [rgba[offset], rgba[offset + 1], rgba[offset + 2]]
}

#[test]
fn a_form_listed_in_its_own_resources_keeps_them() {
    // As LibreOffice writes it: a knockout group entered at 99 % opacity.
    for group in ["", "/Group << /S /Transparency /CS /DeviceRGB /K true >>"] {
        let [r, g, b] = middle(group);
        assert!(r > 240 && g < 15 && b < 15, "{group:?}: [{r}, {g}, {b}], expected red");
    }
}
