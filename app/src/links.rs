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

#[cfg(test)]
mod tests {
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
}
