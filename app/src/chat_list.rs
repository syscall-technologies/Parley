//! The unified Chat list (new Teams layout): user sections (Favorites and custom
//! ones), "Chats", then "Teams and channels", with filter chips and a name filter.

use std::collections::HashSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Chat,
    Meeting,
    Channel,
    Notes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Unread,
    Channels,
    Chats,
    Meetings,
}

impl Filter {
    pub const CHIPS: [(Filter, &'static str); 4] =
        [(Filter::Unread, "Unread"), (Filter::Channels, "Channels"), (Filter::Chats, "Chats"), (Filter::Meetings, "Meeting chats")];
}

/// A user section (CSA conversation folder).
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub id: String,
    pub name: String,
}

/// What the list needs to know about a row.
pub struct RowInfo<'a> {
    pub name: &'a str,
    pub kind: RowKind,
    pub unread: bool,
    /// Section id, or `None` for "Chats" (by recency).
    pub section: Option<&'a str>,
}

pub struct TeamInfo<'a> {
    pub name: &'a str,
    /// Channel names, already in display order.
    pub channels: Vec<&'a str>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Header { key: String, label: String, collapsed: bool },
    Row(usize),
    Team { team: usize, expanded: bool },
    Channel { team: usize, channel: usize },
}

pub const CHATS_KEY: &str = "chats";
pub const TEAMS_KEY: &str = "teams";

pub struct Input<'a> {
    pub rows: &'a [RowInfo<'a>],
    pub sections: &'a [Section],
    pub teams: &'a [TeamInfo<'a>],
    pub filter: Filter,
    /// Name filter from the list's search box (lowercase match on names).
    pub query: Option<&'a str>,
    pub collapsed: &'a HashSet<String>,
    pub expanded_teams: &'a HashSet<usize>,
}

pub fn build(input: &Input) -> Vec<Item> {
    let query = input.query.map(str::to_lowercase).filter(|q| !q.is_empty());
    let matches = |name: &str| query.as_ref().is_none_or(|q| name.to_lowercase().contains(q.as_str()));
    let keep_row = |r: &RowInfo| {
        let by_filter = match input.filter {
            Filter::All => true,
            Filter::Unread => r.unread,
            Filter::Channels => r.kind == RowKind::Channel,
            Filter::Chats => matches!(r.kind, RowKind::Chat | RowKind::Notes),
            Filter::Meetings => r.kind == RowKind::Meeting,
        };
        by_filter && matches(r.name)
    };
    let filtering = input.filter != Filter::All || query.is_some();

    let mut out = Vec::new();
    let push_section = |key: &str, label: &str, rows: Vec<usize>, out: &mut Vec<Item>| {
        if rows.is_empty() && filtering {
            return; // hide empty sections while filtering
        }
        let collapsed = input.collapsed.contains(key) && !filtering;
        out.push(Item::Header { key: key.to_string(), label: label.to_string(), collapsed });
        if !collapsed {
            out.extend(rows.into_iter().map(Item::Row));
        }
    };

    for section in input.sections {
        let rows = (0..input.rows.len())
            .filter(|&i| input.rows[i].section == Some(section.id.as_str()) && keep_row(&input.rows[i]))
            .collect();
        push_section(&section.id, &section.name, rows, &mut out);
    }
    let recent = (0..input.rows.len()).filter(|&i| input.rows[i].section.is_none() && keep_row(&input.rows[i])).collect();
    if input.filter != Filter::Channels {
        push_section(CHATS_KEY, "Chats", recent, &mut out);
    }

    // Teams and channels: hidden by the chat-only filters.
    if matches!(input.filter, Filter::All | Filter::Channels) {
        let mut teams = Vec::new();
        for (t, team) in input.teams.iter().enumerate() {
            let team_hit = matches(team.name);
            let channels: Vec<usize> = (0..team.channels.len()).filter(|&c| team_hit || matches(team.channels[c])).collect();
            if !team_hit && channels.is_empty() {
                continue;
            }
            // While searching, show the matching channels without having to expand.
            let expanded = input.expanded_teams.contains(&t) || (query.is_some() && !team_hit);
            teams.push(Item::Team { team: t, expanded });
            if expanded {
                teams.extend(channels.into_iter().map(|c| Item::Channel { team: t, channel: c }));
            }
        }
        if !(teams.is_empty() && filtering) {
            let collapsed = input.collapsed.contains(TEAMS_KEY) && !filtering;
            out.push(Item::Header { key: TEAMS_KEY.into(), label: "Teams and channels".into(), collapsed });
            if !collapsed {
                out.extend(teams);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, kind: RowKind, unread: bool, section: Option<&'static str>) -> RowInfo<'static> {
        RowInfo { name: Box::leak(name.to_string().into_boxed_str()), kind, unread, section }
    }

    fn run(filter: Filter, query: Option<&str>, collapsed: &[&str]) -> Vec<Item> {
        let rows = vec![
            row("Notes", RowKind::Notes, false, Some("fav")),
            row("Alex", RowKind::Chat, true, None),
            row("Standup", RowKind::Meeting, false, None),
            row("Ops", RowKind::Channel, false, Some("fav")),
        ];
        let sections = vec![Section { id: "fav".into(), name: "Favorites".into() }];
        let teams = vec![TeamInfo { name: "Infra", channels: vec!["General", "Alerts"] }];
        let collapsed: HashSet<String> = collapsed.iter().map(|s| s.to_string()).collect();
        build(&Input { rows: &rows, sections: &sections, teams: &teams, filter, query, collapsed: &collapsed, expanded_teams: &HashSet::new() })
    }

    fn header(label: &str, collapsed: bool) -> Item {
        let key = match label {
            "Favorites" => "fav",
            "Chats" => CHATS_KEY,
            _ => TEAMS_KEY,
        };
        Item::Header { key: key.into(), label: label.into(), collapsed }
    }

    #[test]
    fn default_layout() {
        assert_eq!(
            run(Filter::All, None, &[]),
            vec![
                header("Favorites", false),
                Item::Row(0),
                Item::Row(3),
                header("Chats", false),
                Item::Row(1),
                Item::Row(2),
                header("Teams and channels", false),
                Item::Team { team: 0, expanded: false },
            ]
        );
    }

    #[test]
    fn collapsed_sections_hide_rows() {
        let items = run(Filter::All, None, &["fav", TEAMS_KEY]);
        assert_eq!(items[0], header("Favorites", true));
        assert_eq!(items[1], header("Chats", false));
        assert_eq!(items.last(), Some(&header("Teams and channels", true)));
    }

    #[test]
    fn filters() {
        assert_eq!(run(Filter::Unread, None, &[]), vec![header("Chats", false), Item::Row(1)]);
        assert_eq!(
            run(Filter::Channels, None, &[]),
            vec![header("Favorites", false), Item::Row(3), header("Teams and channels", false), Item::Team { team: 0, expanded: false }]
        );
        assert_eq!(run(Filter::Meetings, None, &[]), vec![header("Chats", false), Item::Row(2)]);
    }

    #[test]
    fn name_search_finds_chats_and_channels() {
        assert_eq!(
            run(Filter::All, Some("ale"), &["fav"]),
            vec![
                header("Chats", false),
                Item::Row(1),
                header("Teams and channels", false),
                Item::Team { team: 0, expanded: true },
                Item::Channel { team: 0, channel: 1 },
            ]
        );
    }
}
