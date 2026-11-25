//! Composer extras like Teams': GIF search (Giphy through the middle tier), the built-in
//! sticker catalog, the messaging policy that allows them, and on-demand translation (CSA).

use serde::Deserialize;

use crate::richtext::escape;
use crate::{Error, Result, Session, auth};

/// What the tenant's messaging policy lets the user do (the subset the composer needs).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Policy {
    pub gifs: bool,
    /// Giphy content rating sent with searches (`y`, `g` or `pg-13`).
    pub gif_rating: &'static str,
    pub stickers: bool,
    pub translation: bool,
    /// Read receipts shown: the tenant's `readReceiptsEnabledType` (`Everyone`, `None`, or
    /// `UserPreference`: the user's own `readReceiptsEnabled`, which Teams makes mutual).
    pub read_receipts: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MessagingPolicy {
    #[serde(default)]
    allow_giphy: bool,
    #[serde(default)]
    giphy_rating_type: String,
    #[serde(default)]
    allow_stickers: bool,
    #[serde(default)]
    allow_user_translation: bool,
    #[serde(default)]
    read_receipts_enabled_type: String,
}

/// Teams' mapping of the policy's `giphyRatingType` to the Giphy rating.
fn gif_rating(policy: &str) -> &'static str {
    match policy {
        "Moderate" => "g",
        "NoRestriction" => "pg-13",
        _ => "y",
    }
}

fn parse_policy(body: &serde_json::Value) -> Result<Policy> {
    let value = body["teamsMessagingPolicy"]["value"].clone();
    let p: MessagingPolicy = serde_json::from_value(value).map_err(|e| Error::Other(format!("messaging policy: {e}")))?;
    Ok(Policy {
        gifs: p.allow_giphy,
        gif_rating: gif_rating(&p.giphy_rating_type),
        stickers: p.allow_stickers,
        translation: p.allow_user_translation,
        read_receipts: p.read_receipts_enabled_type != "None",
    })
}

/// Middle-tier POST with the headers the web client sends.
async fn mt_post(session: &Session, path: &str, body: &serde_json::Value) -> Result<serde_json::Value> {
    let skype = session.skype_token().await?;
    let base = skype.gtms("middleTier").ok_or(Error::Other("no middleTier in regionGtms".into()))?;
    let resp = session
        .http()
        .post(format!("{base}{path}"))
        .bearer_auth(session.access_token(auth::scope::SKYPE).await?)
        .header("x-skypetoken", &skype.token)
        .header("x-ms-client-type", "cdlworker")
        .header("x-ms-client-version", "1415/26100212018")
        .json(body)
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("middle tier", status.as_u16(), resp.text().await?));
    }
    Ok(resp.json().await?)
}

/// The user's effective messaging policy.
pub async fn policy(session: &Session) -> Result<Policy> {
    let body = mt_post(session, "/beta/users/effectivePolicies", &serde_json::json!(["teamsMessagingPolicy"])).await?;
    let mut policy = parse_policy(&body)?;
    if body["teamsMessagingPolicy"]["value"]["readReceiptsEnabledType"] == "UserPreference" {
        policy.read_receipts = crate::chat::user_properties(session).await?["readReceiptsEnabled"] != "false";
    }
    Ok(policy)
}

/// A Giphy search result.
#[derive(Debug, Clone, PartialEq)]
pub struct Gif {
    /// Full GIF (what the message shows).
    pub url: String,
    /// Small animated preview for the picker grid.
    pub preview: String,
    pub width: u32,
    pub height: u32,
    pub title: String,
}

/// Teams asks for this many results.
const GIF_LIMIT: &str = "27";

fn parse_gifs(body: &serde_json::Value) -> Vec<Gif> {
    // `result` is a list of result groups, each with its own `result` list.
    let items = body["result"].as_array().into_iter().flatten().flat_map(|g| g["result"].as_array().into_iter().flatten());
    items
        .filter_map(|item| {
            let field = |name: &str| {
                item["fieldValues"].as_array()?.iter().find(|f| f["fieldName"] == name)?["fieldValue"].as_str().map(str::to_string)
            };
            let url = item["composeValue"].as_str()?.to_string();
            Some(Gif {
                preview: field("previewImageFW").or_else(|| field("previewImage")).unwrap_or_else(|| url.clone()),
                width: field("width")?.parse().ok()?,
                height: field("height")?.parse().ok()?,
                title: field("title").unwrap_or_default(),
                url,
            })
        })
        .collect()
}

/// Giphy search through Teams' input extension (the query is lowercased and trimmed like Teams).
pub async fn search_gifs(session: &Session, query: &str, rating: &str) -> Result<Vec<Gif>> {
    let body = serde_json::json!([
        {"name": "query", "value": query.trim().to_lowercase()},
        {"name": "rating", "value": rating},
        {"name": "limit", "value": GIF_LIMIT},
        {"name": "lang", "value": "en"},
    ]);
    let path = "/beta/commands/com.microsoft.teamspace.inputextension.giphy/execute?version=1.0";
    Ok(parse_gifs(&mt_post(session, path, &body).await?))
}

/// GIF message HTML as Teams sends it: at most 250 px high, scaled down keeping the ratio.
pub fn gif_html(gif: &Gif) -> String {
    let (mut w, mut h) = (gif.width.max(1), gif.height.max(1));
    if h > 250 {
        w = (250 * w / h).max(1);
        h = 250;
    }
    format!(
        r#"<img src="{}" width="{w}" height="{h}" alt="{} (GIF Image)" style="height:auto; margin-top:4px; max-width:100%">"#,
        escape(&gif.url),
        escape(&gif.title),
    )
}

/// One of Teams' built-in stickers (the plain ones: no caption, any licence).
#[derive(Debug, Clone, PartialEq)]
pub struct Sticker {
    pub category: &'static str,
    pub id: &'static str,
    file: &'static str,
}

/// Category, id and file of each sticker, in Teams' picker order.
const STICKERS: &str = include_str!("stickers.tsv");
const STICKER_BASE: &str = "https://statics.teams.cdn.office.net/evergreen-assets/stickerassets";
/// `cdnVersion` of Teams' `stickerUrlConfig`.
const STICKER_CDN_VERSION: u32 = 5;

pub fn stickers() -> Vec<Sticker> {
    STICKERS
        .lines()
        .filter_map(|l| {
            let mut f = l.split('\t');
            Some(Sticker { category: f.next()?, id: f.next()?, file: f.next()? })
        })
        .collect()
}

impl Sticker {
    pub fn url(&self) -> String {
        // Clippy's pictures carry their words, so they come per locale.
        let locale = if self.category == "Clippy" { "/en-us" } else { "" };
        format!("{STICKER_BASE}/{}-250x250{locale}/{}?v={STICKER_CDN_VERSION}", self.category.to_lowercase(), self.file)
    }

    /// Readable name from the id ("Teamsquatch_BugSquash" → "Teamsquatch bug squash").
    pub fn name(&self) -> String {
        let mut words: Vec<String> = Vec::new();
        for part in self.id.split('_') {
            for (i, c) in part.chars().enumerate() {
                if i == 0 || c.is_uppercase() {
                    words.push(String::new());
                }
                words.last_mut().unwrap().push(c);
            }
        }
        let rest = words.iter().skip(1).map(|w| w.to_lowercase());
        words.first().cloned().into_iter().chain(rest).collect::<Vec<_>>().join(" ")
    }

    /// Sticker message HTML as Teams sends it.
    pub fn html(&self) -> String {
        format!(
            r#"<img src="{}" height="180" alt="{}" width="180" itemtype="http://schema.skype.com/Sticker">"#,
            escape(&self.url()),
            escape(&self.name()),
        )
    }
}

/// A message translated on demand.
#[derive(Debug, Clone, PartialEq)]
pub struct Translation {
    /// Translated message HTML.
    pub content: String,
    /// Detected language of the original (e.g. `fr`).
    pub from: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TranslationResponse {
    id: String,
    result_code: Option<String>,
    translated_content: Option<String>,
    detected_language: Option<DetectedLanguage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DetectedLanguage {
    language_id: Option<String>,
}

fn parse_translation(body: &[TranslationResponse], message_id: &str) -> Result<Translation> {
    let r = body.iter().find(|r| r.id == message_id).ok_or(Error::Other("no translation returned".into()))?;
    let code = r.result_code.as_deref().unwrap_or("Success");
    match r.translated_content.as_deref() {
        // Other codes (SkipTranslation, LanguageDetectionFailed, ...) leave nothing to show.
        Some(content) if code == "Success" && !content.is_empty() => Ok(Translation {
            content: content.to_string(),
            from: r.detected_language.as_ref().and_then(|d| d.language_id.clone()).unwrap_or_default(),
        }),
        _ => Err(Error::Other(format!("not translated ({code})"))),
    }
}

/// Where a message lives, for [`translate`]: chats and channel posts use different routes.
pub enum Place<'a> {
    Chat { conversation_id: &'a str },
    /// `team_id`: the team's thread id; `root`: the post the message belongs to (itself for a post).
    Channel { team_id: &'a str, channel_id: &'a str, root: &'a str },
}

/// Translates one message into `to` (e.g. `en`) like Teams' Translate action.
pub async fn translate(session: &Session, place: Place<'_>, message_id: &str, to: &str) -> Result<Translation> {
    let skype = session.skype_token().await?;
    let base = skype.gtms("chatSvcAggAfd").ok_or(Error::Other("no chatSvcAggAfd in regionGtms".into()))?;
    let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    let path = match place {
        Place::Chat { conversation_id } => format!("chats/{}/messages/languages/{to}", enc(conversation_id)),
        Place::Channel { team_id, channel_id, root } => {
            format!("teams/{}/channels/{}/{root}/messages/languages/{to}", enc(team_id), enc(channel_id))
        }
    };
    let resp = session
        .http()
        .post(format!("{base}/api/v1/{path}"))
        .bearer_auth(session.access_token(auth::scope::CHATSVCAGG).await?)
        .header("x-skypetoken", &skype.token)
        .header("x-ms-use-acs-translation", "true")
        .header("x-ms-on-demand-translation", "true")
        .json(&serde_json::json!([{"id": message_id}]))
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("csa translate", status.as_u16(), resp.text().await?));
    }
    let text = resp.text().await?;
    let body: Vec<TranslationResponse> = serde_json::from_str(&text).map_err(|e| Error::Other(format!("csa translate: {e}: {text}")))?;
    parse_translation(&body, message_id)
}

/// The message's detected language when it isn't `mine` (from the server's `languageStamp`,
/// e.g. `languages=fr:100;nl:66;length:44;&detector=Bling`): Teams offers Translate then.
pub fn foreign_language(properties: &serde_json::Value, mine: &str) -> Option<String> {
    let stamp = properties["languageStamp"].as_str()?.strip_prefix("languages=")?;
    let top = stamp.split(';').next()?.split_once(':')?.0;
    (top != mine && top != "length" && !top.is_empty()).then(|| top.to_string())
}

fn parse_tags(body: &serde_json::Value, team_id: &str) -> Vec<(String, String)> {
    let teams = body["teamTagCards"].as_array().into_iter().flatten();
    let cards = teams.filter(|t| t["teamId"] == team_id).flat_map(|t| t["tagCards"].as_array().into_iter().flatten());
    cards.filter_map(|c| Some((c["tagId"].as_str()?.to_string(), c["tagName"].as_str()?.to_string()))).collect()
}

/// A team's tags (`@tag` mentions): (tag id, name).
pub async fn tags(session: &Session, team_id: &str) -> Result<Vec<(String, String)>> {
    let skype = session.skype_token().await?;
    let base = skype.gtms("chatSvcAggAfd").ok_or(Error::Other("no chatSvcAggAfd in regionGtms".into()))?;
    let resp = session
        .http()
        .get(format!("{base}/api/v1/teams/users/me/teams/tagCards?tagType=any&pageSize=500"))
        .bearer_auth(session.access_token(auth::scope::CHATSVCAGG).await?)
        .header("x-skypetoken", &skype.token)
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("csa tag cards", status.as_u16(), resp.text().await?));
    }
    Ok(parse_tags(&resp.json().await?, team_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_from_effective_policies() {
        let body = serde_json::json!({"teamsMessagingPolicy": {"value": {
            "allowGiphy": true, "allowStickers": false, "allowUserTranslation": true, "giphyRatingType": "Moderate"}}});
        let p = parse_policy(&body).unwrap();
        assert_eq!(p, Policy { gifs: true, gif_rating: "g", stickers: false, translation: true, read_receipts: true });
        let off = serde_json::json!({"teamsMessagingPolicy": {"value": {"readReceiptsEnabledType": "None"}}});
        assert!(!parse_policy(&off).unwrap().read_receipts);
        assert_eq!(gif_rating("Strict"), "y");
        assert!(parse_policy(&serde_json::json!({"teamsMessagingPolicy": {"errorType": "x"}})).is_err());
    }

    #[test]
    fn gifs_from_input_extension_result() {
        let body = serde_json::json!({"result": [{"result": [
            {"composeType": "Image", "composeValue": "https://media3.giphy.com/media/a/giphy.gif", "fieldValues": [
                {"fieldName": "title", "fieldValue": "Thank You GIF"},
                {"fieldName": "previewImageFW", "fieldValue": "https://media3.giphy.com/media/a/200w.gif"},
                {"fieldName": "width", "fieldValue": "358"}, {"fieldName": "height", "fieldValue": "360"}]},
            {"composeType": "Image", "composeValue": "https://x/no-size.gif", "fieldValues": []}]}]});
        let gifs = parse_gifs(&body);
        assert_eq!(gifs.len(), 1, "results without a size are skipped");
        assert_eq!((gifs[0].preview.as_str(), gifs[0].width, gifs[0].title.as_str()), ("https://media3.giphy.com/media/a/200w.gif", 358, "Thank You GIF"));
        assert_eq!(
            gif_html(&gifs[0]),
            r#"<img src="https://media3.giphy.com/media/a/giphy.gif" width="248" height="250" alt="Thank You GIF (GIF Image)" style="height:auto; margin-top:4px; max-width:100%">"#
        );
    }

    #[test]
    fn sticker_urls_and_html() {
        let all = stickers();
        assert!(all.len() > 200);
        let s = all.iter().find(|s| s.id == "Teamsquatch_BugSquash").unwrap();
        assert_eq!(s.url(), "https://statics.teams.cdn.office.net/evergreen-assets/stickerassets/teamsquatch-250x250/Teamsquatch_BugSquash.png?v=5");
        assert_eq!(s.name(), "Teamsquatch bug squash");
        assert!(s.html().ends_with(r#"alt="Teamsquatch bug squash" width="180" itemtype="http://schema.skype.com/Sticker">"#));
        let clippy = all.iter().find(|s| s.category == "Clippy").unwrap();
        assert!(clippy.url().contains("/clippy-250x250/en-us/"), "{}", clippy.url());
    }

    #[test]
    fn translation_result() {
        let body: Vec<TranslationResponse> = serde_json::from_str(
            r#"[{"id": "1", "version": 1, "resultCode": "Success", "translatedContent": "<p>thanks</p>", "translatedSubject": null,
                 "detectedLanguage": {"languageId": "fr", "score": 1.0}},
                {"id": "3", "resultCode": "Success", "translatedContent": "<p>x</p>", "detectedLanguage": {"languageId": null}}]"#,
        )
        .unwrap();
        assert_eq!(parse_translation(&body, "1").unwrap(), Translation { content: "<p>thanks</p>".into(), from: "fr".into() });
        assert!(parse_translation(&body, "2").is_err());
        assert_eq!(parse_translation(&body, "3").unwrap().from, "");
        let skipped: Vec<TranslationResponse> = serde_json::from_str(r#"[{"id": "1", "resultCode": "SkipTranslation", "translatedContent": ""}]"#).unwrap();
        assert!(parse_translation(&skipped, "1").is_err());
    }
    #[test]
    fn foreign_from_language_stamp() {
        let p = |s: &str| serde_json::json!({"languageStamp": s});
        assert_eq!(foreign_language(&p("languages=fr:100;nl:66;en:61;length:44;&detector=Bling"), "en").as_deref(), Some("fr"));
        assert_eq!(foreign_language(&p("languages=en:100;id:60;length:270;&detector=Bling"), "en"), None);
        assert_eq!(foreign_language(&p("languages=length:0;&detector=Bling"), "en"), None);
        assert_eq!(foreign_language(&serde_json::json!({}), "en"), None);
    }

    #[test]
    fn tags_of_one_team() {
        let body = serde_json::json!({"teamTagCards": [
            {"teamId": "19:a@thread.tacv2", "tagCards": [{"tagId": "tX", "tagName": "DevOps Only", "memberCount": 6}]},
            {"teamId": "19:b@thread.tacv2", "tagCards": [{"tagId": "tY", "tagName": "Other"}]}]});
        assert_eq!(parse_tags(&body, "19:a@thread.tacv2"), vec![("tX".to_string(), "DevOps Only".to_string())]);
    }
}
