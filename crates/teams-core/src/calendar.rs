//! Calendar through the middle tier (what the Teams calendar app uses): events
//! carry the Teams meeting link and the meeting chat id.

use serde::{Deserialize, Serialize};

use crate::{Error, Result, Session, auth};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Event {
    pub object_id: String,
    pub subject: String,
    /// RFC 3339 with offset, e.g. `2026-10-29T08:00:00+00:00`.
    pub start_time: String,
    pub end_time: String,
    pub location: Option<String>,
    pub organizer_name: Option<String>,
    pub is_online_meeting: bool,
    /// `Organizer`, `Accepted`, `TentativelyAccepted`, `Declined`, `NotResponded`.
    pub my_response_type: String,
    /// `Free`, `Tentative`, `Busy`, `Oof`, `WorkingElsewhere`.
    pub show_as: String,
    pub is_all_day_event: bool,
    pub is_cancelled: bool,
    pub body_preview: Option<String>,
    pub skype_teams_meeting_url: Option<String>,
    pub skype_teams_data_object: Option<TeamsData>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TeamsData {
    /// Meeting chat conversation id (`19:meeting_…@thread.v2`).
    pub cid: Option<String>,
}

impl Event {
    pub fn meeting_chat(&self) -> Option<&str> {
        self.skype_teams_data_object.as_ref()?.cid.as_deref().filter(|c| !c.is_empty())
    }
}

#[derive(Deserialize)]
struct Page {
    #[serde(default)]
    value: Vec<Event>,
}

/// Events overlapping `[start, end)` (RFC 3339 UTC, e.g. `2026-10-26T00:00:00.000Z`).
pub async fn view(session: &Session, start: &str, end: &str) -> Result<Vec<Event>> {
    let skype = session.skype_token().await?;
    let base = skype.gtms("middleTier").ok_or(Error::Other("no middleTier in regionGtms".into()))?;
    let mut url = url::Url::parse(&format!("{base}/v2.0/me/calendars/default/calendarView"))
        .map_err(|e| Error::Other(e.to_string()))?;
    url.query_pairs_mut().append_pair("StartDate", start).append_pair("EndDate", end).append_pair("shouldDecryptData", "true");
    let resp = session
        .http()
        .get(url)
        .bearer_auth(session.access_token(auth::scope::SKYPE).await?)
        .header("x-skypetoken", &skype.token)
        .header("x-ms-client-type", "cdlworker")
        .header("x-ms-client-version", "1415/26100212018")
        .header("x-ms-migration", "True")
        .header("accept", "application/json")
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("calendar", status.as_u16(), resp.text().await?));
    }
    let mut events = resp.json::<Page>().await?.value;
    events.sort_by(|a, b| a.start_time.cmp(&b.start_time));
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_event() {
        let json = r#"{"type":"x","value":[{"objectId":"A","subject":"Standup","startTime":"2026-10-29T08:00:00+00:00",
            "endTime":"2026-10-29T08:15:00+00:00","isOnlineMeeting":true,"myResponseType":"Accepted","showAs":"Busy",
            "organizerName":"Jane","skypeTeamsMeetingUrl":"https://teams.microsoft.com/l/meetup-join/x",
            "skypeTeamsDataObject":{"cid":"19:meeting_abc@thread.v2","private":true,"type":"Scheduled"},
            "categories":[],"utcOffset":60.0}]}"#;
        let page: Page = serde_json::from_str(json).unwrap();
        let e = &page.value[0];
        assert_eq!(e.subject, "Standup");
        assert_eq!(e.meeting_chat(), Some("19:meeting_abc@thread.v2"));
        assert!(e.is_online_meeting && !e.is_all_day_event);
    }
}
