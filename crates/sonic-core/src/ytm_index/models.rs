use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct YtmReleaseEntry {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub browse_id: String,
    #[serde(default)]
    pub params: Option<String>,
    #[serde(default)]
    pub video_id: Option<String>,
    #[serde(default)]
    pub playlist_id: Option<String>,
    #[serde(default)]
    pub year: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default, rename = "type")]
    pub release_type: String,
    #[serde(default)]
    pub explicit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct YtmTrackEntry {
    #[serde(default)]
    pub video_id: String,
    #[serde(default)]
    pub playlist_id: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub year: String,
    #[serde(default, rename = "type")]
    pub release_type: String,
    #[serde(default)]
    pub explicit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct YtmVideoEntry {
    #[serde(default)]
    pub video_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub playlist_id: Option<String>,
    #[serde(default)]
    pub year: String,
    #[serde(default, rename = "type")]
    pub release_type: String,
    #[serde(default)]
    pub explicit: Option<bool>,
    #[serde(default)]
    pub release: String,
    #[serde(default)]
    pub release_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct YtmMemberRow {
    #[serde(default)]
    pub video_id: Option<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub explicit: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub owner_key: Option<String>,
    #[serde(default)]
    pub owner_release: Option<String>,
    #[serde(default)]
    pub owner_year: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct YtmTrackOwner {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub year: String,
    #[serde(default, rename = "type")]
    pub release_type: String,
    #[serde(default)]
    pub playlist_id: String,
    #[serde(default)]
    pub video_id: String,
    #[serde(default)]
    pub track_title: String,
    #[serde(default)]
    pub owner_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct YtmIndex {
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub artist_name: String,
    #[serde(default)]
    pub artist_browse_id: String,
    #[serde(default)]
    pub channel_browse_id: Option<String>,
    #[serde(default)]
    pub channel_name: Option<String>,
    #[serde(default)]
    pub songs_playlist: Option<String>,
    #[serde(default)]
    pub tracks: BTreeMap<String, YtmTrackEntry>,
    #[serde(default)]
    pub videos: BTreeMap<String, YtmVideoEntry>,
    #[serde(default)]
    pub albums: BTreeMap<String, YtmReleaseEntry>,
    #[serde(default)]
    pub members: BTreeMap<String, Vec<YtmMemberRow>>,
    #[serde(default)]
    pub track_owners: BTreeMap<String, YtmTrackOwner>,
    #[serde(default)]
    pub excluded_members: BTreeMap<String, Vec<Value>>,
    #[serde(default)]
    pub flat_dedupe: bool,
    #[serde(default)]
    pub fetched: f64,
}

pub fn now_unix_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}
