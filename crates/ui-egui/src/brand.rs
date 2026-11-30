//! The fork's own mark: a press sheet with two pages imposed on it, drawn here (original work,
//! MIT OR Apache-2.0 like the rest of the code). The ArtCraft marks are not used: their licence
//! (upstream `docs/brand/LICENSE-brand.txt`) requires modified versions to remove them.

use craft::ui::contract::Show as _;
use craft::ui::display::{Picture, PictureSize};

pub(crate) const MARK: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect x="4" y="10" width="56" height="44" rx="4" fill="#1f6f78"/><rect x="10" y="16" width="20" height="32" fill="#ffffff"/><rect x="34" y="16" width="20" height="32" fill="#ffffff"/><path d="M32 6v6M32 52v6M2 16h4M2 48h4M58 16h4M58 48h4" stroke="#1f6f78" stroke-width="2"/></svg>"##;

/// The fork's square mark at `size`.
pub(crate) fn mark(ui: &mut egui::Ui, size: PictureSize) {
    let _ = Picture::svg("PdfCraft Imposition".to_string(), MARK).extent(size).show(ui);
}
