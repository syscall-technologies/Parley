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
const BATCH: usize = 100;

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
