//! The sidebar sections and placeholders for the pages not built yet.

use relm4::adw;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    ReadWrite,
    Library,
    FindFiles,
    History,
    DriveHealth,
    Preferences,
}

impl Page {
    pub const ALL: [Page; 6] = [
        Page::ReadWrite,
        Page::Library,
        Page::FindFiles,
        Page::History,
        Page::DriveHealth,
        Page::Preferences,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Page::ReadWrite => "Read & Write",
            Page::Library => "Library",
            Page::FindFiles => "Find Files",
            Page::History => "History",
            Page::DriveHealth => "Drive Health",
            Page::Preferences => "Preferences",
        }
    }

    /// Stack child name.
    pub fn name(self) -> &'static str {
        match self {
            Page::ReadWrite => "read-write",
            Page::Library => "library",
            Page::FindFiles => "find-files",
            Page::History => "history",
            Page::DriveHealth => "drive-health",
            Page::Preferences => "preferences",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Page::ReadWrite => "read-write-symbolic",
            Page::Library => "tape-library-symbolic",
            Page::FindFiles => "system-search-symbolic",
            Page::History => "document-open-recent-symbolic",
            Page::DriveHealth => "drive-health-symbolic",
            Page::Preferences => "preferences-system-symbolic",
        }
    }

    /// A separator goes above this row (GNOME Settings-style groups).
    pub fn starts_group(self) -> bool {
        matches!(self, Page::Library | Page::DriveHealth | Page::Preferences)
    }

    pub fn from_index(i: i32) -> Option<Page> {
        usize::try_from(i)
            .ok()
            .and_then(|i| Page::ALL.get(i).copied())
    }

    /// What the page will hold, for its placeholder.
    fn todo(self) -> &'static str {
        match self {
            Page::ReadWrite => "",
            Page::Library => {
                "Every tape in the catalogue, keyed by medium serial number (SPEC §4.2)."
            }
            Page::FindFiles => "Search the catalogue across all tapes without reading any of them.",
            Page::History => "Finished jobs with their saved console output (SPEC §4.2, §8).",
            Page::DriveHealth => {
                "Cartridge memory and drive statistics from sg_read_attr and tapeinfo (SPEC §9)."
            }
            Page::Preferences => {
                "Default buffer, block size, compression and encryption (SPEC §4.2 settings.json)."
            }
        }
    }
}

/// Placeholder shown until a page is built.
pub fn placeholder(page: Page) -> adw::StatusPage {
    adw::StatusPage::builder()
        .icon_name(page.icon())
        .title(page.title())
        .description(format!("Not built yet. {}", page.todo()))
        .build()
}
