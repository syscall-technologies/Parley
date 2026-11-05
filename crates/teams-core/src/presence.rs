//! Unified Presence Service (UPS): our status, other people's status, live updates.
//!
//! Paths are relative to `regionGtms.presenceUPS` (e.g. `https://teams.microsoft.com/ups/emea`).
//! Live updates are pushed over Trouter to `{surl}unifiedPresenceService`.

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{Error, Result, Session, auth};

const CLIENT_VERSION: &str = "1415/26100212018";
/// The web client subscribes in batches; keep requests small.
const BATCH: usize = 100;

/// Teams availability values (what the coloured dot shows).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum Availability {
    Available,
    AvailableIdle,
    Away,
    BeRightBack,
    Busy,
    BusyIdle,
    DoNotDisturb,
    Offline,
    #[default]
    #[serde(other)]
    PresenceUnknown,
}

impl Availability {
    pub fn label(self) -> &'static str {
        match self {
            Self::Available | Self::AvailableIdle => "Available",
            Self::Away => "Away",
            Self::BeRightBack => "Be right back",
            Self::Busy | Self::BusyIdle => "Busy",
            Self::DoNotDisturb => "Do not disturb",
            Self::Offline => "Offline",
            Self::PresenceUnknown => "Unknown",
        }
    }
}

/// Statuses a user can pick (Teams' status menu). `Offline` = "Appear offline".
pub const SELECTABLE: [Availability; 6] = [
    Availability::Available,
    Availability::Busy,
    Availability::DoNotDisturb,
    Availability::BeRightBack,
    Availability::Away,
    Availability::Offline,
];

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Presence {
    pub availability: Availability,
    /// Finer state, e.g. `InACall`, `InAMeeting`, `Presenting`, `OutOfOffice`.
    pub activity: String,
    pub last_active_time: Option<String>,
    pub calendar_data: Option<CalendarData>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CalendarData {
    #[serde(deserialize_with = "crate::de::null_default")]
    pub is_out_of_office: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UserPresence {
    pub mri: String,
    #[serde(default)]
    pub presence: Presence,
}

/// Body of a `unifiedPresenceService` push, and of `getpresence` responses.
#[derive(Debug, Default, Deserialize)]
pub struct PresenceBatch {
    #[serde(default)]
    pub presence: Vec<UserPresence>,
}

async fn request(
    session: &Session,
    method: reqwest::Method,
    path: &str,
    epid: &str,
    caller: &str,
    body: Option<serde_json::Value>,
) -> Result<reqwest::Response> {
    let skype = session.skype_token().await?;
    let base = skype.gtms("presenceUPS").ok_or(Error::Other("no presenceUPS in regionGtms".into()))?.to_string();
    let token = session.access_token(auth::scope::PRESENCE).await?;
    let mut req = session
        .http()
        .request(method, format!("{base}{path}"))
        .bearer_auth(token)
        .header("x-skypetoken", &skype.token)
        .header("x-ms-client-user-agent", "Teams-V2-Web")
        .header("x-ms-client-type", "cdlworker")
        .header("x-ms-endpoint-id", epid)
        .header("x-ms-client-version", CLIENT_VERSION)
        .header("x-ms-client-caller", caller)
        .header("x-ms-correlation-id", crate::trouter::uuid_v4());
    if let Some(body) = body {
        req = req.json(&body);
    }
    let resp = req.send().await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("presence", status.as_u16(), resp.text().await?));
    }
    Ok(resp)
}

/// Reports this endpoint's own state (what Teams derives "Available"/"Away" from).
pub async fn report_endpoint(session: &Session, epid: &str, availability: Availability, activity: &str) -> Result<()> {
    let body = json!({"id": epid, "availability": availability, "activity": activity,
                      "activityReporting": "Transport", "deviceType": "Desktop"});
    request(session, reqwest::Method::PUT, "/v1/me/endpoints/", epid, "presence-sync-strategy:TrouterStateChanged", Some(body))
        .await
        .map(drop)
}

/// Sets a status the user picked; `None` resets to automatic.
pub async fn force_availability(session: &Session, epid: &str, availability: Option<Availability>) -> Result<()> {
    request(session, reqwest::Method::PUT, "/v1/me/forceavailability/", epid, "TeamsClient:setPresenceAvailability", force_body(availability))
        .await
        .map(drop)
}

/// Like the web client, a reset is the same `PUT` with no body (`DELETE` gets 401 / 40102).
fn force_body(availability: Option<Availability>) -> Option<serde_json::Value> {
    availability.map(|a| json!({"availability": a}))
}

pub async fn get(session: &Session, epid: &str, mris: &[String]) -> Result<Vec<UserPresence>> {
    let mut out = Vec::new();
    for chunk in mris.chunks(BATCH) {
        let body: Vec<_> = chunk.iter().map(|m| json!({"mri": m, "source": "ups"})).collect();
        let resp = request(session, reqwest::Method::POST, "/v1/presence/getpresence/", epid, "user-presence-worker-resolver", Some(json!(body)))
            .await?;
        // Observed as a bare array; accept the push shape too.
        let value: serde_json::Value = resp.json().await?;
        let list: Vec<UserPresence> = match value {
            serde_json::Value::Array(_) => serde_json::from_value(value)?,
            other => serde_json::from_value::<PresenceBatch>(other)?.presence,
        };
        out.extend(list);
    }
    Ok(out)
}

/// Subscribes to live presence of `mris`; updates arrive as Trouter pushes.
/// `purge` drops earlier subscriptions of this endpoint first.
/// A failed batch (e.g. 429) doesn't stop the others; the last error is returned.
pub async fn subscribe(session: &Session, epid: &str, surl: &str, mris: &[String], purge: bool) -> Result<()> {
    every_batch(mris, |i, chunk| async move {
        let body = json!({
            "trouterUri": format!("{surl}unifiedPresenceService"),
            "shouldPurgePreviousSubscriptions": purge && i == 0,
            "subscriptionsToAdd": chunk.iter().map(|m| json!({"mri": m, "source": "ups"})).collect::<Vec<_>>(),
            "subscriptionsToRemove": [],
        });
        request(session, reqwest::Method::POST, &format!("/v1/pubsub/subscriptions/{epid}"), epid, "presence-sync-strategy:TrouterStateChanged", Some(body))
            .await
            .map(drop)
    })
    .await
}

/// Runs `f` on each batch of `mris`, carrying on past failures (they're logged).
async fn every_batch<'a, F, Fut>(mris: &'a [String], mut f: F) -> Result<()>
where
    F: FnMut(usize, &'a [String]) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    let mut last = Ok(());
    for (i, chunk) in mris.chunks(BATCH).enumerate() {
        if let Err(e) = f(i, chunk).await {
            log::warn!("presence batch {i}: {e}");
            last = Err(e);
        }
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_push_and_unknown_values() {
        let body = r#"{"presence":[{"mri":"8:orgid:a","etag":"x","source":"ups","presence":{"sourceNetwork":"Self",
            "calendarData":{"isOutOfOffice":false},"availability":"Busy","activity":"InACall",
            "lastActiveTime":"2026-10-30T13:30:25.232Z","deviceType":"Desktop"}},
            {"mri":"8:orgid:b","presence":{"availability":"SomethingNew","activity":"x"}}],"isSnapshot":true}"#;
        let batch: PresenceBatch = serde_json::from_str(body).unwrap();
        assert_eq!(batch.presence[0].presence.availability, Availability::Busy);
        assert_eq!(batch.presence[0].presence.activity, "InACall");
        assert_eq!(batch.presence[1].presence.availability, Availability::PresenceUnknown);
    }

    #[tokio::test]
    async fn failed_batch_does_not_stop_the_rest() {
        let mris: Vec<String> = (0..BATCH * 3).map(|i| format!("8:orgid:{i}")).collect();
        let mut done = Vec::new();
        let result = every_batch(&mris, |i, _| {
            done.push(i);
            async move { if i == 1 { Err(Error::Status("ups", 429, String::new())) } else { Ok(()) } }
        })
        .await;
        assert_eq!(done, [0, 1, 2]);
        assert!(result.is_err());
    }

    #[test]
    fn serializes_like_the_web_client() {
        assert_eq!(serde_json::to_value(Availability::DoNotDisturb).unwrap(), "DoNotDisturb");
    }

    #[test]
    fn force_body_is_empty_on_reset() {
        assert_eq!(force_body(Some(Availability::DoNotDisturb)), Some(json!({"availability": "DoNotDisturb"})));
        assert_eq!(force_body(None), None);
    }
}
