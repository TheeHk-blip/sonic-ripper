use super::*;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub struct AlbumStateRecord {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub year: String,
    #[serde(default, rename = "type")]
    pub release_type: String,
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub playlist: String,
    #[serde(default)]
    pub release_key: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub explicit: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub struct SingleStateMeta {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub video_id: Option<String>,
    #[serde(default)]
    pub explicit: Option<bool>,
    #[serde(default)]
    pub from_index: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub struct SingleStateRecord {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub url: String,
    #[serde(default, rename = "type")]
    pub release_type: String,
    #[serde(default)]
    pub release: String,
    #[serde(default)]
    pub explicit: Option<bool>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub meta: Option<SingleStateMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ArtistState {
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub albums: HashMap<String, AlbumStateRecord>,
    #[serde(default)]
    pub singles: HashMap<String, SingleStateRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExplicitPreference {
    #[default]
    KeepAll,
    SkipExplicit,
    SkipClean,
}

impl ExplicitPreference {
    pub fn prefer_explicit(self) -> Option<bool> {
        match self {
            Self::KeepAll => None,
            Self::SkipExplicit => Some(false),
            Self::SkipClean => Some(true),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogDiscoverRequest {
    pub artist: String,
    #[serde(default)]
    pub ytm_channel: Option<String>,
    #[serde(default)]
    pub artist_folder: Option<String>,
    #[serde(default)]
    pub refresh_index: bool,
    #[serde(default)]
    pub index_age_days: Option<u64>,
    #[serde(default)]
    pub explicit_preference: ExplicitPreference,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogTrackPreview {
    pub title: String,
    pub artist: String,
    #[serde(default)]
    pub video_id: Option<String>,
    #[serde(default)]
    pub explicit: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogItem {
    pub key: String,
    pub kind: String,
    pub title: String,
    pub year: String,
    pub playlist_id: Option<String>,
    pub video_id: Option<String>,
    pub cover_url: Option<String>,
    pub explicit: bool,
    pub track_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracks: Vec<CatalogTrackPreview>,
    pub status: String,
    pub disk_location: Option<String>,
    pub wiki_matched: bool,
    pub is_dub_or_reissue: bool,
    pub recommended: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogDiscoverResult {
    pub artist: String,
    pub display_artist: String,
    pub artist_folder: String,
    pub channel_id: Option<String>,
    pub channel_name: Option<String>,
    pub used_cached_index: bool,
    pub index_warning: Option<String>,
    pub wiki_summary: String,
    pub albums: Vec<CatalogItem>,
    pub singles: Vec<CatalogItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogDownloadRequest {
    pub artist: String,
    #[serde(default)]
    pub display_artist: Option<String>,
    pub artist_folder: String,
    #[serde(default)]
    pub selected_album_keys: Vec<String>,
    #[serde(default)]
    pub selected_single_keys: Vec<String>,
    pub format: String,
    pub bitrate: String,
    #[serde(default)]
    pub sample_rate: Option<String>,
    #[serde(default)]
    pub video_quality: Option<String>,
    #[serde(default)]
    pub embed_id3_tags: Option<bool>,
    #[serde(default)]
    pub concurrency: Option<usize>,
    #[serde(default)]
    pub auto_fix_year: Option<bool>,
    #[serde(default)]
    pub explicit_preference: ExplicitPreference,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogItemOutcome {
    pub key: String,
    pub title: String,
    pub kind: String,
    pub status: String,
    pub location: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogDownloadResult {
    pub artist: String,
    pub artist_folder: String,
    pub albums_downloaded: usize,
    pub albums_skipped: usize,
    pub albums_failed: usize,
    pub singles_downloaded: usize,
    pub singles_skipped: usize,
    pub singles_failed: usize,
    pub cancelled: bool,
    pub outcomes: Vec<CatalogItemOutcome>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CatalogProgressEvent<'a> {
    pub(super) phase: &'a str,
    pub(super) completed: usize,
    pub(super) total: usize,
    pub(super) current_key: Option<&'a str>,
    pub(super) current_title: &'a str,
    pub(super) item_kind: Option<&'a str>,
    pub(super) item_status: Option<&'a str>,
    pub(super) message: &'a str,
}
