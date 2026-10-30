//! Top search bar results (Teams' "powerbar"): tabs over people, messages and files.

use teams_core::search::{FileHit, MessageHit, PersonHit};

#[derive(Default)]
pub struct Results {
    pub people: Vec<PersonHit>,
    pub messages: Vec<MessageHit>,
    pub files: Vec<FileHit>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SearchTab {
    All,
    Messages,
    Files,
    People,
}

impl SearchTab {
    pub const ALL: [(SearchTab, &'static str); 4] =
        [(SearchTab::All, "All"), (SearchTab::Messages, "Messages"), (SearchTab::Files, "Files"), (SearchTab::People, "People")];

    /// How many of each kind a tab shows: (people, messages, files).
    pub fn limits(self) -> (usize, usize, usize) {
        match self {
            SearchTab::All => (3, 8, 3),
            SearchTab::Messages => (0, usize::MAX, 0),
            SearchTab::Files => (0, 0, usize::MAX),
            SearchTab::People => (usize::MAX, 0, 0),
        }
    }
}

/// "Folder" of a file from its URL: the last two path segments before the file.
pub fn file_location(url: &str, fallback: &str) -> String {
    if !fallback.is_empty() && !fallback.starts_with("http") {
        return fallback.to_string();
    }
    let Ok(u) = url::Url::parse(url) else { return fallback.to_string() };
    let segments: Vec<String> = u
        .path_segments()
        .map(|s| s.map(|p| url::form_urlencoded::parse(p.as_bytes()).map(|(k, v)| format!("{k}{v}")).collect::<String>()).collect())
        .unwrap_or_default();
    let dirs = &segments[..segments.len().saturating_sub(1)];
    dirs.iter().rev().take(2).rev().cloned().collect::<Vec<_>>().join(" › ")
}

#[cfg(test)]
mod tests {
    #[test]
    fn file_location_from_url() {
        assert_eq!(super::file_location("https://x.sharepoint.com/sites/Ops/Shared%20Documents/a.pdf", ""), "Ops › Shared Documents");
        assert_eq!(super::file_location("https://x/y.pdf", "Team site"), "Team site");
    }
}
