//! Middle tier: user profiles.

use serde::{Deserialize, Serialize};

use crate::{Error, Result, Session, auth};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Profile {
    #[serde(deserialize_with = "crate::de::null_default")]
    pub mri: String,
    pub display_name: Option<String>,
    pub given_name: Option<String>,
    pub surname: Option<String>,
    pub email: Option<String>,
    pub user_principal_name: Option<String>,
    pub job_title: Option<String>,
    pub department: Option<String>,
    pub user_type: Option<String>,
}

#[derive(Deserialize)]
struct ProfilesResponse {
    value: Vec<Profile>,
}

/// The web client batches up to 100 MRIs per request.
pub const BATCH: usize = 100;

pub async fn fetch_short_profiles(session: &Session, mris: &[String]) -> Result<Vec<Profile>> {
    let skype = session.skype_token().await?;
    let base = skype.gtms("middleTier").ok_or(Error::Other("no middleTier in regionGtms".into()))?;
    let bearer = session.access_token(auth::scope::SKYPE).await?;
    let mut out = Vec::with_capacity(mris.len());
    for chunk in mris.chunks(BATCH) {
        let resp = session
            .http()
            .post(format!(
                "{base}/beta/users/fetchShortProfile?isMailAddress=false&enableGuest=true&skypeTeamsInfo=true&canBeSmtpAddress=false&includeIBBarredUsers=true&includeDisabledAccounts=true"
            ))
            .bearer_auth(&bearer)
            .header("x-skypetoken", &skype.token)
            .json(chunk)
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            return Err(Error::Status("mt fetchShortProfile", status.as_u16(), resp.text().await?));
        }
        out.extend(resp.json::<ProfilesResponse>().await?.value);
    }
    Ok(out)
}

/// Which picture to fetch.
#[derive(Debug, Clone)]
pub enum Picture {
    Person { mri: String, name: String },
    /// Group chat: Teams merges up to 3 members' pictures.
    Group { members: Vec<(String, String)> },
    /// Team (by its AAD group id).
    Team { group_id: String, name: String },
}

/// Picture for a person, group chat or team (JPEG), or `None` if there is none.
pub async fn picture(session: &Session, me_oid: &str, which: &Picture, size: &str) -> Result<Option<Vec<u8>>> {
    match which {
        Picture::Person { mri, name } => profile_picture(session, me_oid, mri, name, size).await,
        Picture::Group { members } => {
            let users: Vec<_> = members
                .iter()
                .take(3)
                .map(|(mri, name)| serde_json::json!({"userId": mri, "displayName": name}))
                .collect();
            let query = [("usersInfo", serde_json::to_string(&users)?), ("size", size.to_string())];
            image_get(session, &format!("/beta/users/{me_oid}/mergedProfilePicturev2"), &query).await
        }
        Picture::Team { group_id, name } => {
            let query = [("etag", String::new()), ("displayName", name.clone())];
            image_get(session, &format!("/beta/users/{me_oid}/profilepicturev2/teams/{group_id}"), &query).await
        }
    }
}

async fn image_get(session: &Session, path: &str, query: &[(&str, String)]) -> Result<Option<Vec<u8>>> {
    let skype = session.skype_token().await?;
    let base = skype.gtms("middleTier").ok_or(Error::Other("no middleTier in regionGtms".into()))?;
    let mut url = url::Url::parse(&format!("{base}{path}")).map_err(|e| Error::Other(e.to_string()))?;
    for (k, v) in query {
        url.query_pairs_mut().append_pair(k, v);
    }
    let resp = session
        .http()
        .get(url)
        .bearer_auth(session.access_token(auth::scope::SKYPE).await?)
        .header("x-skypetoken", &skype.token)
        .header("x-ms-client-type", "cdlworker")
        .header("x-ms-client-version", "1415/26100212018")
        .send()
        .await?;
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::NO_CONTENT {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(Error::Status("picture", status.as_u16(), String::new()));
    }
    let is_image = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).is_some_and(|t| t.starts_with("image/"));
    let bytes = resp.bytes().await?;
    Ok((is_image && !bytes.is_empty()).then(|| bytes.to_vec()))
}

/// A user's profile picture (JPEG), or `None` if they have none.
/// `size` like `HR64x64` or `HR96x96`; the path is scoped to our own `me_oid`.
pub async fn profile_picture(session: &Session, me_oid: &str, mri: &str, name: &str, size: &str) -> Result<Option<Vec<u8>>> {
    let skype = session.skype_token().await?;
    let base = skype.gtms("middleTier").ok_or(Error::Other("no middleTier in regionGtms".into()))?;
    let mut url = url::Url::parse(&format!("{base}/beta/users/{me_oid}/profilepicturev2/{mri}"))
        .map_err(|e| Error::Other(e.to_string()))?;
    url.query_pairs_mut().append_pair("displayname", name).append_pair("size", size);
    let resp = session
        .http()
        .get(url)
        .bearer_auth(session.access_token(auth::scope::SKYPE).await?)
        .header("x-skypetoken", &skype.token)
        .header("x-ms-client-type", "cdlworker")
        .header("x-ms-client-version", "1415/26100212018")
        .send()
        .await?;
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::NO_CONTENT {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(Error::Status("profile picture", status.as_u16(), String::new()));
    }
    let is_image = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).is_some_and(|t| t.starts_with("image/"));
    let bytes = resp.bytes().await?;
    Ok((is_image && !bytes.is_empty()).then(|| bytes.to_vec()))
}
