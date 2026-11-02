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

/// Byte ranges of the query's words in `text` (case-insensitive), for bolding
/// matches when the server sends no hit markers.
pub fn term_ranges(text: &str, query: &str) -> Vec<std::ops::Range<usize>> {
    let lower = text.to_lowercase();
    if lower.len() != text.len() {
        return Vec::new(); // lowercasing changed byte offsets (rare scripts); skip highlighting
    }
    let mut ranges = Vec::new();
    for word in query.split_whitespace().filter(|w| w.len() >= 2) {
        let w = word.to_lowercase();
        let mut from = 0;
        while let Some(pos) = lower[from..].find(&w) {
            let start = from + pos;
            ranges.push(start..start + w.len());
            from = start + w.len();
        }
    }
    ranges.sort_by_key(|r| r.start);
    ranges
}

/// Wraps the query's words in `<mark>` inside the text of a message's HTML
/// (never inside tags or entities), for the message opened from a search hit;
/// `color` is the mark's background.
pub fn mark_terms(html: &str, query: &str, color: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while !rest.is_empty() {
        let text_end = rest.find('<').unwrap_or(rest.len());
        let text = &rest[..text_end];
        // Merge overlapping matches ("net" and "netbird") and skip any touching an entity (`&amp;`).
        let entities: Vec<_> = text.match_indices('&').filter_map(|(i, _)| text[i..].find(';').map(|e| i..i + e + 1)).collect();
        let mut ranges = term_ranges(text, query);
        ranges.sort_by_key(|r| (r.start, std::cmp::Reverse(r.end)));
        let mut at = 0;
        for r in ranges {
            if r.start < at || entities.iter().any(|e| r.start < e.end && e.start < r.end) {
                continue;
            }
            out.push_str(&text[at..r.start]);
            out.push_str(&format!("<mark style=\"background-color: {color}\">"));
            out.push_str(&text[r.clone()]);
            out.push_str("</mark>");
            at = r.end;
        }
        out.push_str(&text[at..]);
        rest = &rest[text_end..];
        let tag_end = rest.find('>').map_or(rest.len(), |i| i + 1);
        out.push_str(&rest[..tag_end]);
        rest = &rest[tag_end..];
    }
    out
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
    fn query_terms_highlighted() {
        let t = "NetBird up, netbird down";
        let r = super::term_ranges(t, "netbird");
        assert_eq!(r.iter().map(|r| &t[r.clone()]).collect::<Vec<_>>(), ["NetBird", "netbird"]);
    }

    #[test]
    fn terms_marked_in_html_text_only() {
        let mark = |h: &str, q: &str| super::mark_terms(h, q, "#ff0").replace(r#"<mark style="background-color: #ff0">"#, "<mark>");
        assert_eq!(
            mark(r#"<p>The <a href="https://build.x">build</a> is red &amp; Build again</p>"#, "build amp"),
            r#"<p>The <a href="https://build.x"><mark>build</mark></a> is red &amp; <mark>Build</mark> again</p>"#
        );
        assert_eq!(mark("netbird", "net netbird"), "<mark>netbird</mark>");
        assert_eq!(mark("<p>x</p>", ""), "<p>x</p>");
    }

    #[test]
    fn file_location_from_url() {
        assert_eq!(super::file_location("https://x.sharepoint.com/sites/Ops/Shared%20Documents/a.pdf", ""), "Ops › Shared Documents");
        assert_eq!(super::file_location("https://x/y.pdf", "Team site"), "Team site");
    }
}
