//! A shading painted with `sh` in a tiling pattern's cell fills the whole cell. The cell took its
//! area from the page's pixels under the cell's own transform, so with a pattern scaled down it
//! filled only that part: WeasyPrint's page backgrounds (a cell the size of the page at 0.75,
//! a shading inside) showed in the top left corner of a print preview.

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

#[test]
fn a_shading_fills_a_scaled_down_cell() {
    // A 200 x 200 page filled with a pattern whose 400 x 400 cell, a red shading, is drawn at
    // half size: one cell is the page.
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /Pattern << /P 5 0 R >> >> >>".to_string(),
        stream("", "/Pattern cs /P scn 0 0 200 200 re f"),
        stream(
            "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 400 400] /XStep 400 /YStep 400 /Matrix [0.5 0 0 0.5 0 0] /Resources << /Shading << /S 6 0 R >> >>",
            "/S sh",
        ),
        "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 0 400] /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [1 0 0] /N 1 >> >>".to_string(),
    ];
    // At small view scales, as a preview draws pages.
    for scale in [0.5f32, 1.0] {
        let mut renderer = PageRenderer::new(Arc::new(pdf(&objects)), RenderConfig::default());
        let page = renderer.render(RenderRequest { page: 0, kind: RequestKind::Pixels, tile: None, scale, tag: 0, preview: false });
        assert!(page.error.is_none(), "{:?}", page.error);
        let (rgba, w, h) = (page.rgba.to_vec(), page.width, page.height);
        // Every corner of the page is red, the far one included.
        for (x, y) in [(2, 2), (w - 3, 2), (2, h - 3), (w - 3, h - 3), (w / 2, h / 2)] {
            let at = usize::try_from((y * w + x) * 4).unwrap();
            let [r, g, b] = [rgba[at], rgba[at + 1], rgba[at + 2]];
            assert!(r > 240 && g < 15 && b < 15, "scale {scale}, pixel ({x}, {y}): [{r}, {g}, {b}], expected red");
        }
    }
}
