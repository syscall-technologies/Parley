//! Search through Microsoft Substrate (what the Teams search box uses):
//! messages via `searchservice/api/v2/query`, people via `search/api/v1/suggestions`.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Error, Result, Session};

const SUBSTRATE: &str = "https://substrate.office.com";
const SCOPE: &str = "https://substrate.office.com/.default";

#[derive(Debug, Clone, PartialEq)]
pub struct MessageHit {
    /// Conversation to open.
    pub conversation_id: String,
    pub message_id: String,
    pub sender: String,
    /// Sender MRI (for the avatar), when the hit carries it.
    pub sender_mri: Option<String>,
    /// Byte ranges of the matched terms within `preview` (for bolding).
    pub highlights: Vec<std::ops::Range<usize>>,
    pub preview: String,
    /// Chat topic or "Team › Channel".
    pub location: String,
    pub sent: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileHit {
    pub name: String,
    /// Web URL (opens in the browser / Office).
    pub url: String,
    pub file_type: String,
    pub modified_by: String,
    pub modified: String,
    /// Site or folder it lives in.
    pub location: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PersonHit {
    pub mri: String,
    pub name: String,
    pub email: String,
}

async fn post(session: &Session, path: &str, body: Value) -> Result<Value> {
    let account = session.account().await;
    let token = session.access_token(SCOPE).await?;
    let id = crate::trouter::uuid_v4();
    let resp = session
        .http()
        .post(format!("{SUBSTRATE}{path}"))
        .bearer_auth(token)
        .header("x-anchormailbox", format!("Oid:{}@{}", account.oid, account.tenant))
        .header("x-routingparameter-sessionkey", format!("OID:{}@{}", account.oid, account.tenant))
        .header("x-client-version", "T2.1")
        .header("client-request-id", &id)
        .header("x-ms-request-id", &id)
        .json(&body)
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(Error::Status("search", status.as_u16(), resp.text().await?));
    }
    Ok(resp.json().await?)
}

/// Full-text search over Teams messages (chats and channels), most relevant first.
pub async fn messages(session: &Session, query: &str, size: u32) -> Result<Vec<MessageHit>> {
    let body = json!({
        "EntityRequests": [{
            "entityType": "Message",
            "contentSources": ["Teams"],
            "propertySet": "Optimized",
            // Same extension fields as the web client: sender MRI, thread type, parent message…
            "fields": [
                "Extension_SkypeSpaces_ConversationPost_Extension_FromSkypeInternalId_String",
                "Extension_SkypeSpaces_ConversationPost_Extension_FileData_String",
                "Extension_SkypeSpaces_ConversationPost_Extension_ThreadType_String",
                "Extension_SkypeSpaces_ConversationPost_Extension_SkypeGroupId_String",
                "Extension_SkypeSpaces_ConversationPost_Extension_ParentMessageId_String",
                "Extension_SkypeSpaces_ConversationPost_Extension_ImageSrc_String",
                "Extension_SkypeSpaces_ConversationPost_Extension_AmsReferences_StringArray"
            ],
            "query": {"queryString": format!("NOT (isClientSoftDeleted:TRUE) AND {query}"), "displayQueryString": query},
            "size": size,
            "from": 0,
        }],
        "cvid": crate::trouter::uuid_v4(),
        "logicalId": crate::trouter::uuid_v4(),
        "scenario": {"Dimensions": [{"DimensionName": "QueryType", "DimensionValue": "Messages"}], "Name": "powerbar"},
    });
    Ok(parse_messages(&post(session, "/searchservice/api/v2/query", body).await?))
}

fn parse_messages(v: &Value) -> Vec<MessageHit> {
    let results = v["EntitySets"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|set| set["ResultSets"].as_array().into_iter().flatten())
        .flat_map(|rs| rs["Results"].as_array().into_iter().flatten());
    results
        .filter_map(|r| {
            let s = &r["Source"];
            let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
            let location = match (s["TeamName"].as_str(), s["ChannelName"].as_str(), s["ConversationTopic"].as_str()) {
                (Some(t), Some(c), _) if t != c => format!("{t} › {c}"),
                (_, Some(c), _) => c.to_string(),
                (_, _, Some(topic)) => topic.to_string(),
                _ => text(&s["DisplayTo"]),
            };
            let highlighted = r["HitHighlightedSummary"].as_str().filter(|h| !h.is_empty()).unwrap_or(s["Preview"].as_str().unwrap_or(""));
            let (preview, highlights) = highlight_ranges(highlighted);
            let sender_mri = s["Extensions"]["SkypeSpaces_ConversationPost_Extension_FromSkypeInternalId"]
                .as_str()
                .filter(|m| m.starts_with("8:"))
                .map(str::to_string);
            Some(MessageHit {
                conversation_id: s["ClientThreadId"].as_str().filter(|c| !c.is_empty())?.to_string(),
                message_id: text(&s["InternetMessageId"]),
                sender: text(&s["From"]["EmailAddress"]["Name"]),
                sender_mri,
                highlights,
                preview,
                location,
                sent: text(&s["DateTimeSent"]),
            })
        })
        .collect()
}

/// Text without the `<c0>` hit markers, plus the byte ranges they marked.
fn highlight_ranges(s: &str) -> (String, Vec<std::ops::Range<usize>>) {
    let s = s.replace("<ddd/>", "…");
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let (mut out, mut ranges, mut rest) = (String::new(), Vec::new(), s.as_str());
    while let Some(start) = rest.find("<c0>") {
        out.push_str(&rest[..start]);
        rest = &rest[start + 4..];
        let end = rest.find("</c0>").unwrap_or(rest.len());
        let from = out.len();
        out.push_str(&rest[..end]);
        ranges.push(from..out.len());
        rest = rest.get(end + 5..).unwrap_or("");
    }
    out.push_str(rest);
    (out, ranges)
}

/// Substrate marks hits with `<c0>…</c0>`; drop the tags (and collapse whitespace).
fn strip_highlight(s: &str) -> String {
    let s = s.replace("<c0>", "").replace("</c0>", "").replace("<ddd/>", "…");
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Files (OneDrive, SharePoint, attachments) matching `query`.
pub async fn files(session: &Session, query: &str, size: u32) -> Result<Vec<FileHit>> {
    let body = json!({
        "EntityRequests": [{
            "entityType": "File",
            "contentSources": ["OneDriveBusiness", "SharePoint", "Exchange"],
            "fields": ["FileName", "FileType", "HitHighlightedSummary", "LastModifiedTime", "ModifiedBy", "Path", "Title",
                       "SiteName", "SpWebUrl", "DefaultEncodingUrl", "ParentLink", "FileExtension"],
            "query": {"queryString": query, "displayQueryString": query},
            "size": size,
            "from": 0,
        }],
        "cvid": crate::trouter::uuid_v4(),
        "logicalId": crate::trouter::uuid_v4(),
        "scenario": {"Dimensions": [{"DimensionName": "QueryType", "DimensionValue": "Files"}], "Name": "powerbar"},
    });
    Ok(parse_files(&post(session, "/searchservice/api/v2/query", body).await?))
}

fn parse_files(v: &Value) -> Vec<FileHit> {
    v["EntitySets"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|set| set["ResultSets"].as_array().into_iter().flatten())
        .flat_map(|rs| rs["Results"].as_array().into_iter().flatten())
        .filter_map(|r| {
            let s = &r["Source"];
            let text = |k: &str| s[k].as_str().unwrap_or_default().to_string();
            let name = s["FileName"].as_str().or(s["Title"].as_str()).filter(|n| !n.is_empty())?.to_string();
            let url = s["DefaultEncodingUrl"].as_str().or(s["Path"].as_str()).filter(|u| crate::richtext::is_safe_link(u))?.to_string();
            let location = s["SiteName"].as_str().map(str::to_string).unwrap_or_else(|| text("ParentLink"));
            Some(FileHit {
                name,
                url,
                file_type: text("FileType"),
                modified_by: text("ModifiedBy"),
                modified: text("LastModifiedTime"),
                location,
                summary: strip_highlight(r["HitHighlightedSummary"].as_str().unwrap_or_default()),
            })
        })
        .collect()
}

/// People in the organisation matching `query` (name, email…).
pub async fn people(session: &Session, query: &str, size: u32) -> Result<Vec<PersonHit>> {
    let body = json!({
        "EntityRequests": [{
            "Query": {"QueryString": query, "DisplayQueryString": query},
            "EntityType": "People",
            "Size": size,
            "Provenances": ["Mailbox", "Directory"],
            "From": 0,
        }],
        "Scenario": {"Name": "peoplepicker.newChat"},
        "Cvid": crate::trouter::uuid_v4(),
        "AppName": "Microsoft Teams",
        "LogicalId": crate::trouter::uuid_v4(),
    });
    let v = post(session, "/search/api/v1/suggestions?scenario=peoplepicker.newChat", body).await?;
    Ok(parse_people(&v))
}

fn parse_people(v: &Value) -> Vec<PersonHit> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Suggestion {
        #[serde(rename = "MRI", default)]
        mri: Option<String>,
        #[serde(default)]
        display_name: String,
        #[serde(default)]
        email_addresses: Vec<String>,
        #[serde(default)]
        user_principal_name: Option<String>,
    }
    v["Groups"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|g| g["Suggestions"].as_array().into_iter().flatten())
        .filter_map(|s| serde_json::from_value::<Suggestion>(s.clone()).ok())
        .filter_map(|s| {
            let mri = s.mri.filter(|m| m.starts_with("8:"))?;
            let email = s.email_addresses.into_iter().next().or(s.user_principal_name).unwrap_or_default();
            Some(PersonHit { mri, name: s.display_name, email })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_message_hits() {
        let v = json!({"EntitySets":[{"ResultSets":[{"Results":[{
            "HitHighlightedSummary":"the <c0>build</c0> is   red",
            "Source":{"ClientThreadId":"19:c@thread.tacv2","InternetMessageId":"1793196504884",
                "From":{"EmailAddress":{"Name":"Martin"}},"TeamName":"Infra","ChannelName":"CI",
                "DateTimeSent":"2026-10-28T14:08:24.884Z","Preview":"x"}}]}]}]});
        let hits = parse_messages(&v);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].preview, "the build is red");
        assert_eq!(&hits[0].preview[hits[0].highlights[0].clone()], "build");
        assert_eq!(hits[0].location, "Infra › CI");
        assert_eq!(hits[0].conversation_id, "19:c@thread.tacv2");
    }

    #[test]
    fn parses_file_hits() {
        let v = json!({"EntitySets":[{"ResultSets":[{"Results":[{"HitHighlightedSummary":"… <c0>NetBird</c0> VPN",
            "Source":{"FileName":"audit.pdf","FileType":"pdf","Path":"https://x.sharepoint.com/a/audit.pdf","ModifiedBy":"Mathias",
                "LastModifiedTime":"2026-10-27T10:00:00Z","SiteName":"Ops"}}]}]}]});
        let f = &parse_files(&v)[0];
        assert_eq!((f.name.as_str(), f.location.as_str(), f.summary.as_str()), ("audit.pdf", "Ops", "… NetBird VPN"));
    }

    #[test]
    fn drops_file_hits_with_unsafe_urls() {
        let hit = |url: &str| json!({"Source":{"FileName":"f","Path":url}});
        let v = json!({"EntitySets":[{"ResultSets":[{"Results":[
            hit("file:///Applications/Calculator.app"), hit("x-apple.systempreferences:com.apple.preference.security"),
            hit("https://x.sharepoint.com/a/audit.pdf")]}]}]});
        let urls: Vec<_> = parse_files(&v).into_iter().map(|f| f.url).collect();
        assert_eq!(urls, ["https://x.sharepoint.com/a/audit.pdf"]);
    }

    #[test]
    fn parses_people() {
        let v = json!({"Groups":[{"Type":"People","Suggestions":[
            {"MRI":"8:orgid:a","DisplayName":"Tristan P","EmailAddresses":["t@x.com"]},
            {"MRI":"28:bot","DisplayName":"Bot"}]}]});
        assert_eq!(parse_people(&v), vec![PersonHit { mri: "8:orgid:a".into(), name: "Tristan P".into(), email: "t@x.com".into() }]);
    }
}
