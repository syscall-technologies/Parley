//! Teams deep links ("Copy link"), in the format official Teams produces.

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

/// Link to a chat (1:1, group or meeting chat).
pub fn chat(conv: &str, tenant: Option<&str>) -> String {
    let mut link = format!("https://teams.microsoft.com/l/chat/{}/0", enc(conv));
    if let Some(t) = tenant {
        link.push_str(&format!("?tenantId={t}"));
    }
    link
}

/// Link to a channel.
pub fn channel(channel_id: &str, name: &str, group_id: Option<&str>, tenant: Option<&str>) -> String {
    let mut link = format!("https://teams.microsoft.com/l/channel/{}/{}", enc(channel_id), enc(name));
    let mut params = Vec::new();
    if let Some(g) = group_id {
        params.push(format!("groupId={g}"));
    }
    if let Some(t) = tenant {
        params.push(format!("tenantId={t}"));
    }
    if !params.is_empty() {
        link.push('?');
        link.push_str(&params.join("&"));
    }
    link
}

/// A channel's names for a message link, as Teams puts them in it.
#[derive(Clone, Debug, Default)]
pub struct ChannelNames {
    pub group_id: Option<String>,
    pub team: String,
    pub channel: String,
}

/// Link to a message, the shape Teams' "Copy link" gives (the conversation id unencoded, like
/// Teams): a channel's names its post (`root`, the message itself for a post) and the channel,
/// a chat's only `context={"contextType":"chat"}`.
pub fn message(conv: &str, id: &str, root: &str, channel: Option<&ChannelNames>, tenant: &str) -> String {
    let base = format!("https://teams.microsoft.com/l/message/{conv}/{id}");
    let Some(c) = channel else { return format!("{base}?context=%7B%22contextType%22%3A%22chat%22%7D") };
    // Teams encodes names like encodeURIComponent: a space is %20, not +.
    let name = |s: &str| enc(s).replace('+', "%20");
    let group = c.group_id.as_deref().map(|g| format!("&groupId={g}")).unwrap_or_default();
    format!(
        "{base}?tenantId={tenant}{group}&parentMessageId={root}&teamName={}&channelName={}&createdTime={id}",
        name(&c.team),
        name(&c.channel)
    )
}

/// Where a Teams deep link points, when the app can show it: a conversation (chat, channel,
/// team = its General channel) and, for `/l/message`, the message in it. Meeting joins are
/// [`teams_core::calling::meeting_from_join_url`]'s.
#[derive(Debug, PartialEq)]
pub struct Target {
    pub conv: String,
    pub message: Option<String>,
}

/// Parses `https://teams.microsoft.com|teams.cloud.microsoft/l/{message,chat,channel,team}/<conv>/...`.
pub fn target(link: &str) -> Option<Target> {
    let url = url::Url::parse(link).ok()?;
    if url.scheme() != "https" || !matches!(url.host_str()?, "teams.microsoft.com" | "teams.cloud.microsoft") {
        return None;
    }
    let mut path = url.path_segments()?;
    if path.next()? != "l" {
        return None;
    }
    let kind = path.next()?;
    let conv = url::form_urlencoded::parse(format!("c={}", path.next()?).as_bytes()).next()?.1.into_owned();
    if !conv.starts_with("19:") && !conv.starts_with("48:") {
        return None; // e.g. `/l/chat/0/0?users=…` (a new chat)
    }
    let message = match kind {
        // A channel reply's id; `parentMessageId` (its post) isn't needed, the jump expands the thread.
        "message" => Some(path.next()?.to_string()).filter(|m| m.bytes().all(|b| b.is_ascii_digit())),
        "chat" | "channel" | "team" => None,
        _ => return None,
    };
    if kind == "message" && message.is_none() {
        return None;
    }
    Some(Target { conv, message })
}

#[cfg(test)]
mod tests {
    use super::{target, Target};

    fn t(conv: &str, message: Option<&str>) -> Option<Target> {
        Some(Target { conv: conv.into(), message: message.map(Into::into) })
    }

    #[test]
    fn targets() {
        let chan = "19:zeCRhj2gMNQmjjh7SoCODE0ugeAWmH23JP9sj1XHk7M1@thread.tacv2";
        // As Boss's Workflows message carried it: plain id, new host, parentMessageId = the message.
        assert_eq!(
            target(&format!("https://teams.cloud.microsoft/l/message/{chan}/1795084568018?tenantId=t&groupId=g&parentMessageId=1795084568018&teamName=Alerts&channelName=Infra%20Alarms%20-%20Prod&createdTime=1795084568018")),
            t(chan, Some("1795084568018"))
        );
        // Encoded, old host, a reply (parentMessageId = its post), and no parentMessageId at all.
        assert_eq!(
            target("https://teams.microsoft.com/l/message/19%3Ac%40thread.tacv2/1700000000002?parentMessageId=1700000000001"),
            t("19:c@thread.tacv2", Some("1700000000002"))
        );
        assert_eq!(target("https://teams.microsoft.com/l/message/19:a_b@unq.gbl.spaces/1700000000003"), t("19:a_b@unq.gbl.spaces", Some("1700000000003")));
        // Our own Copy link formats round-trip.
        assert_eq!(target(&super::chat("19:a_b@unq.gbl.spaces", Some("t1"))), t("19:a_b@unq.gbl.spaces", None));
        assert_eq!(target(&super::channel("19:c@thread.tacv2", "Ops Alerts", Some("g1"), None)), t("19:c@thread.tacv2", None));
        assert_eq!(target("https://teams.microsoft.com/l/team/19%3Ag%40thread.tacv2/conversations?groupId=g"), t("19:g@thread.tacv2", None));
        // Not ours: meetings, new chats, other hosts, http, a message without its id.
        for other in [
            "https://teams.microsoft.com/l/meetup-join/19%3ameeting_x%40thread.v2/0?context=%7b%7d",
            "https://teams.microsoft.com/l/chat/0/0?users=a@b.c",
            "https://evil.example/l/chat/19:a@thread.v2/0",
            "http://teams.microsoft.com/l/chat/19:a@thread.v2/0",
            "https://teams.microsoft.com/l/message/19:a@thread.v2",
            "https://teams.microsoft.com/l/message/19:a@thread.v2/x1",
        ] {
            assert_eq!(target(other), None, "{other}");
        }
    }

    #[test]
    fn formats() {
        assert_eq!(
            super::chat("19:a_b@unq.gbl.spaces", Some("t1")),
            "https://teams.microsoft.com/l/chat/19%3Aa_b%40unq.gbl.spaces/0?tenantId=t1"
        );
        assert_eq!(
            super::channel("19:c@thread.tacv2", "Ops Alerts", Some("g1"), Some("t1")),
            "https://teams.microsoft.com/l/channel/19%3Ac%40thread.tacv2/Ops+Alerts?groupId=g1&tenantId=t1"
        );
    }

    #[test]
    fn message_links() {
        use super::{message, ChannelNames};
        // As Teams copies them (Boss's cache, ids anonymised).
        let names = ChannelNames { group_id: Some("g1".into()), team: "CI/CD Infrastructure".into(), channel: "ADNOC Private Cloud".into() };
        let reply = message("19:c@thread.tacv2", "1792740221923", "1792673720113", Some(&names), "t1");
        assert_eq!(
            reply,
            "https://teams.microsoft.com/l/message/19:c@thread.tacv2/1792740221923?tenantId=t1&groupId=g1&parentMessageId=1792673720113&teamName=CI%2FCD%20Infrastructure&channelName=ADNOC%20Private%20Cloud&createdTime=1792740221923"
        );
        let chat = message("19:e4e8@thread.v2", "1793642307178", "1793642307178", None, "t1");
        assert_eq!(chat, "https://teams.microsoft.com/l/message/19:e4e8@thread.v2/1793642307178?context=%7B%22contextType%22%3A%22chat%22%7D");
        // They open in-app, and the composer sends them as a whole link.
        assert_eq!(target(&reply), t("19:c@thread.tacv2", Some("1792740221923")));
        assert_eq!(target(&chat), t("19:e4e8@thread.v2", Some("1793642307178")));
        let amp = reply.replace('&', "&amp;");
        for (link, href) in [(&reply, &amp), (&chat, &chat)] {
            assert_eq!(teams_core::richtext::compose_html(link), format!(r#"<p><a href="{href}">{href}</a></p>"#));
        }
    }
}
