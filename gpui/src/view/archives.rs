//! Masks use the same 24-unit grid as the folder artwork. Keep the zipper
//! and the book strap legible even when there isn't space for a format label.
use super::{Palette, category_info, icon, ui};
use gpui::{AnyElement, Div, FontWeight, div, prelude::*, rgb, svg};

const PAGE: &[u8] =
    br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">
<path d="M5 1h9l7 7v12.5a2.5 2.5 0 0 1-2.5 2.5h-13A2.5 2.5 0 0 1 3 20.5v-17A2.5 2.5 0 0 1 5 1Z"/>
</svg>"#;
const ZIPPER: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">
<path opacity=".42" d="M14 1v5a2 2 0 0 0 2 2h5Z"/>
<path d="M7 1h3v2H7zm3 2h3v2h-3zM7 5h3v2H7zm3 2h3v2h-3zM7 9h3v2H7zm3 2h3v2h-3z"/>
<path fill-rule="evenodd" d="M8 13h4l1.5 5a2 2 0 0 1-2 2.5h-3a2 2 0 0 1-2-2.5Zm1 3.5L8.6 19h2.8l-.4-2.5Z"/>
</svg>"#;
const VOLUMES: &[u8] =
    br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">
<rect x="1" y="2" width="22" height="6" rx="2"/>
<rect x="1" y="9" width="22" height="6" rx="2" opacity=".8"/>
<rect x="1" y="16" width="22" height="6" rx="2"/>
</svg>"#;
const STRAP: &[u8] =
    br#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">
<path fill-rule="evenodd" d="M10 1h4v7h2v8h-2v7h-4v-7H8V8h2Zm0 9v4h4v-4Z"/>
<path opacity=".65" d="M4 4h3v2H4zm0 7h3v2H4zm0 7h3v2H4z"/>
</svg>"#;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct ArchiveIcon(&'static str);

impl ArchiveIcon {
    pub(crate) fn for_name(name: &str) -> Option<Self> {
        let (stem, ext) = name.rsplit_once('.')?;
        if stem.is_empty() || ext.len() > 4 {
            return None;
        }
        [
            "ZIP", "RAR", "7Z", "TAR", "GZ", "XZ", "BZ2", "ZST", "TGZ", "TBZ2", "TXZ",
        ]
        .into_iter()
        .find(|label| ext.eq_ignore_ascii_case(label))
        .map(Self)
    }

    pub(crate) fn art(self, palette: Palette, side: f32) -> Div {
        let (paper, ink, light, dark) = match self.0 {
            "RAR" => (VOLUMES, STRAP, 0x8450c5, 0xc3a3ff),
            "ZIP" => (PAGE, ZIPPER, 0xc47408, 0xffc15c),
            _ => (PAGE, ZIPPER, 0x157577, 0x6cdbd6),
        };
        let (fill, detail) = if palette.light {
            (light, 0xffffff)
        } else {
            (dark, 0x161725)
        };
        let mut art = div()
            .relative()
            .flex_shrink_0()
            .size(ui(side))
            .child(svg().data(paper).size_full().text_color(rgb(fill)))
            .child(
                svg()
                    .data(ink)
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .text_color(rgb(detail)),
            );
        if side >= 40. {
            let font = (side * 0.21).clamp(9., 16.);
            art = art.child(
                div()
                    .absolute()
                    .right_0()
                    .bottom_0()
                    .text_size(ui(font))
                    .line_height(ui(font * 1.4))
                    .font_weight(FontWeight::BOLD)
                    .px(ui(font * 0.4))
                    .rounded(ui(font * 0.3))
                    .bg(rgb(palette.text))
                    .text_color(rgb(palette.base))
                    .child(self.0),
            );
        }
        art
    }
}

pub(crate) fn file_art(name: &str, category: &str, p: Palette, size: f32) -> AnyElement {
    if let Some(archive) = ArchiveIcon::for_name(name) {
        return archive.art(p, size).into_any_element();
    }
    icon(category_info(category).1, p.category_color(category))
        .size(ui(size))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::ArchiveIcon;

    #[test]
    fn recognizes_actual_archive_extensions_and_multivolume_names() {
        for (file, label) in [
            ("世界.ZiP", "ZIP"),
            ("Game.part03.rar", "RAR"),
            ("x.7z", "7Z"),
            ("backup.TAR.GZ", "GZ"),
        ] {
            assert_eq!(ArchiveIcon::for_name(file), Some(ArchiveIcon(label)));
        }
        for file in [
            "document.zip.txt",
            "zip",
            ".rar",
            "photo.zipx",
            "book.epub",
            "rar.exe",
        ] {
            assert_eq!(ArchiveIcon::for_name(file), None);
        }
    }
}
