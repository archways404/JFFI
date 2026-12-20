use super::{Icon, Palette, PopupMenuItem, row, ui};
use crate::{Entry, Explorer, navigation::pins::Target};
use gpui::{Div, Window, div, prelude::*, rgb, svg};
use gpui_component::{Side, menu::PopupMenu};
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

// The tab and front panel share one mask so the icon stays sharp from a
// compact sidebar row up to an inspector preview.
const FOLDER: &[u8] =
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24">
<path opacity=".68" d="M1 6a3 3 0 0 1 3-3h5a3 3 0 0 1 2.1.9L12.3 5H20a3 3 0 0 1 3 3v3H1Z"/>
<path d="M1 9.5A2.5 2.5 0 0 1 3.5 7h17A2.5 2.5 0 0 1 23 9.5V18a3 3 0 0 1-3 3H4a3 3 0 0 1-3-3Z"/>
</svg>"#;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FolderIcon {
    Folder,
    Outline,
    Home,
    Apps,
    Desktop,
    Documents,
    Downloads,
    Images,
    Screenshots,
    Video,
    Music,
    Code,
    Projects,
    Archives,
    Cloud,
    Starred,
    Private,
    #[default]
    #[serde(other)]
    Automatic,
}

impl FolderIcon {
    pub(crate) const CHOICES: [Self; 18] = [
        Self::Automatic,
        Self::Folder,
        Self::Outline,
        Self::Home,
        Self::Apps,
        Self::Desktop,
        Self::Documents,
        Self::Downloads,
        Self::Images,
        Self::Screenshots,
        Self::Video,
        Self::Music,
        Self::Code,
        Self::Projects,
        Self::Archives,
        Self::Cloud,
        Self::Starred,
        Self::Private,
    ];

    pub(crate) fn resolve(self, name: &str) -> Self {
        if self != Self::Automatic {
            return self;
        }
        static HOME: LazyLock<Option<String>> =
            LazyLock::new(|| dirs::home_dir()?.file_name()?.to_str().map(str::to_owned));
        if HOME.as_deref() == Some(name) {
            return Self::Home;
        }
        match name.to_ascii_lowercase().as_str() {
            "applications" | "apps" => Self::Apps,
            "desktop" => Self::Desktop,
            "documents" | "docs" => Self::Documents,
            "downloads" => Self::Downloads,
            "images" | "pictures" | "photos" | "gif" | "gifs" => Self::Images,
            "screenshots" | "screen shots" => Self::Screenshots,
            "video" | "videos" | "movies" => Self::Video,
            "music" | "audio" => Self::Music,
            "code" | "src" | "repo" | "repos" | "github" | "developer" => Self::Code,
            "work" | "projects" => Self::Projects,
            "archives" | "archive" | "backups" => Self::Archives,
            "icloud drive" | "onedrive" | "google drive" | "dropbox" => Self::Cloud,
            "favorites" | "favourites" | "starred" => Self::Starred,
            _ => Self::Folder,
        }
    }

    fn style(self, p: Palette) -> (&'static str, Option<Icon>, u32) {
        let blue = if p.light { 0x1674bd } else { 0x72bcfa };
        let cyan = if p.light { 0x00778c } else { 0x6ad5e9 };
        let coral = if p.light { 0xb24936 } else { 0xff9a84 };
        let gold = p.category_color("archives");
        match self {
            Self::Automatic => ("Automatic", Some(Icon::Sparkles), blue),
            Self::Folder => ("Folder", None, blue),
            Self::Outline => ("Outline", None, blue),
            Self::Home => ("Home", Some(Icon::House), blue),
            Self::Apps => (
                "Applications",
                Some(Icon::LayoutGrid),
                p.category_color("video"),
            ),
            Self::Desktop => ("Desktop", Some(Icon::Monitor), cyan),
            Self::Documents => ("Documents", Some(Icon::FileText), gold),
            Self::Downloads => ("Downloads", Some(Icon::ArrowDownToLine), p.mint()),
            Self::Images => ("Images", Some(Icon::Image), p.category_color("images")),
            Self::Screenshots => ("Screenshots", Some(Icon::Camera), coral),
            Self::Video => ("Video", Some(Icon::Play), p.category_color("video")),
            Self::Music => ("Music", Some(Icon::Music), p.category_color("audio")),
            Self::Code => ("Code", Some(Icon::Code), cyan),
            Self::Projects => ("Projects", Some(Icon::Briefcase), coral),
            Self::Archives => ("Archives", Some(Icon::Archive), gold),
            Self::Cloud => ("Cloud", Some(Icon::Cloud), blue),
            Self::Starred => ("Starred", Some(Icon::Star), gold),
            Self::Private => ("Lock", Some(Icon::Lock), p.category_color("audio")),
        }
    }

    pub(crate) fn art(self, p: Palette, side: f32) -> Div {
        let (_, badge, color) = self.style(p);
        let mask = if self == Self::Outline {
            svg().path(Icon::Folder.path())
        } else {
            svg().data(FOLDER)
        };
        div()
            .relative()
            .flex_shrink_0()
            .size(ui(side))
            .child(mask.size_full().text_color(rgb(color)))
            .when_some(badge, |el, glyph| {
                el.child(
                    svg()
                        .absolute()
                        .left(ui(side * 0.25))
                        .top(ui(side / 3.))
                        .size(ui(side * 0.5))
                        .path(glyph.path())
                        .text_color(rgb(if p.light { 0xffffff } else { 0x102033 })),
                )
            })
    }

    pub(crate) fn label(self, p: Palette) -> &'static str {
        self.style(p).0
    }

    pub(crate) fn item(self, p: Palette, label: &'static str, checked: bool) -> PopupMenuItem {
        PopupMenuItem::element(move |_, _| row().flex_1().child(self.art(p, 20.)).child(label))
            .accessibility_label(label)
            .checked(checked)
    }

    pub(crate) fn menu(menu: PopupMenu, window: &Window) -> PopupMenu {
        menu.check_side(Side::Right)
            .min_w(ui(184.) * window.rem_size())
            .max_h(ui(420.) * window.rem_size())
            .scrollable(true)
    }
}

impl Explorer {
    pub(crate) fn folder_icon(&self, entry: &Entry) -> FolderIcon {
        let custom = self.layout.favorites.iter().find_map(|favorite| {
            let icon = favorite.icon?;
            let matches = match &favorite.target {
                Target::Indexed(pin) => (entry.root_id, entry.id) == (pin.root, pin.id),
                Target::Local(path) => self.live_path(entry).as_ref() == Some(path),
                Target::Search(_) => false,
            };
            matches.then_some(icon)
        });
        custom
            .unwrap_or(self.settings.folder_icon)
            .resolve(&entry.name)
    }
}

#[cfg(test)]
mod tests {
    use super::{FolderIcon as F, Palette};

    #[test]
    fn automatic_recognizes_common_folders_and_explicit_choices_win() {
        for (name, expected) in [
            ("Pictures", F::Images),
            ("GIF", F::Images),
            ("screenshots", F::Screenshots),
            ("Videos", F::Video),
            ("Photos backup", F::Folder),
            ("My files", F::Folder),
        ] {
            assert_eq!(F::default().resolve(name), expected);
            assert_eq!(F::Music.resolve(name), F::Music);
        }
    }

    #[test]
    fn choices_round_trip_and_unknown_names_use_the_default() {
        let mut labels = std::collections::HashSet::new();
        for choice in F::CHOICES {
            let json = serde_json::to_string(&choice).unwrap();
            assert_eq!(serde_json::from_str::<F>(&json).unwrap(), choice);
            assert!(labels.insert(choice.label(Palette::new(false))));
        }
        assert_eq!(
            serde_json::from_str::<F>(r#""future""#).unwrap(),
            F::Automatic
        );
    }
}
