//! Shared contracts from `ARCHITECTURE.md` section 2.
//!
//! `.mosaic/selection.json` and `.mosaic/status.json` are also written by agents and the
//! `media-bridge` CLI, so everything read from disk tolerates missing and `null`
//! fields instead of rejecting the whole file.

use serde::{Deserialize, Deserializer, Serialize};

/// Treats an explicit `null` like a missing field.
fn null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

pub fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

pub fn system_time_iso(time: std::time::SystemTime) -> String {
    chrono::DateTime::<chrono::Utc>::from(time).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

// ---------- Bridge ----------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeInfo {
    pub base_url: String,
    pub token: String,
    pub port: u16,
}

// ---------- Devices and media ----------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub protocol: String,
    pub status: String,
    #[serde(default)]
    pub status_message: Option<String>,
    #[serde(default)]
    pub mount_path: Option<String>,
    #[serde(default)]
    pub item_count: Option<u64>,
    #[serde(default)]
    pub total_bytes: Option<u64>,
    pub read_only: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaItem {
    pub id: String,
    pub device_id: String,
    pub relative_path: String,
    pub folder_path: String,
    pub filename: String,
    /// `photo`, `video`, `audio` or `other`.
    pub kind: String,
    pub ext: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub created_at: Option<String>,
    pub modified_at: Option<String>,
    pub duration_sec: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub codec: Option<String>,
    pub orientation: Option<String>,
    #[serde(rename = "is4k")]
    pub is_4k: Option<bool>,
    /// Empty for `audio` and `other`, which have no thumbnail.
    pub thumb_url: String,
    pub stream_url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderNode {
    pub name: String,
    pub path: String,
    /// Files in this folder and every folder below it.
    #[serde(default)]
    pub item_count: u64,
    /// Size of the same files `item_count` counts.
    #[serde(default)]
    pub total_bytes: u64,
    #[serde(default)]
    pub children: Vec<FolderNode>,
}

// ---------- selection.json ----------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HighlightRange {
    pub start_sec: f64,
    pub end_sec: f64,
    pub label: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SelectionItem {
    #[serde(deserialize_with = "null_default")]
    pub media_id: String,
    #[serde(deserialize_with = "null_default")]
    pub device_id: String,
    #[serde(deserialize_with = "null_default")]
    pub relative_path: String,
    #[serde(deserialize_with = "null_default")]
    pub filename: String,
    #[serde(deserialize_with = "null_default")]
    pub kind: String,
    pub duration_sec: Option<f64>,
    #[serde(deserialize_with = "null_default")]
    pub size_bytes: u64,
    #[serde(deserialize_with = "null_default")]
    pub status: String,
    pub role: Option<String>,
    pub reason: Option<String>,
    pub user_note: Option<String>,
    #[serde(deserialize_with = "null_default")]
    pub order: i64,
    #[serde(deserialize_with = "null_default")]
    pub highlights: Vec<HighlightRange>,
    pub pulled_local_path: Option<String>,
    pub sha256: Option<String>,
}

impl SelectionItem {
    /// Only clips the user explicitly accepted may ever be copied off a device.
    pub fn is_approved(&self) -> bool {
        matches!(self.status.as_str(), "approved" | "added_by_user")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SelectionFile {
    pub version: u32,
    #[serde(deserialize_with = "null_default")]
    pub updated_at: String,
    #[serde(deserialize_with = "null_default")]
    pub updated_by: String,
    pub coverage_percent: Option<f64>,
    pub skipped_segments: Option<u64>,
    #[serde(deserialize_with = "null_default")]
    pub items: Vec<SelectionItem>,
}

impl Default for SelectionFile {
    fn default() -> Self {
        Self {
            version: 1,
            updated_at: now_iso(),
            updated_by: "user".into(),
            coverage_percent: None,
            skipped_segments: None,
            items: Vec::new(),
        }
    }
}

// ---------- status.json ----------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CoverageItem {
    pub device_id: Option<String>,
    pub relative_path: Option<String>,
    #[serde(deserialize_with = "null_default")]
    pub filename: String,
    pub duration_sec: Option<f64>,
    #[serde(deserialize_with = "null_default")]
    pub percent_scanned: f64,
    #[serde(deserialize_with = "null_default")]
    pub keyframes: bool,
    #[serde(deserialize_with = "null_default")]
    pub audio_wav: bool,
    #[serde(deserialize_with = "null_default")]
    pub reinspected_ranges: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BridgeLogEntry {
    #[serde(deserialize_with = "null_default")]
    pub time: String,
    #[serde(deserialize_with = "null_default")]
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StatusFile {
    pub state: String,
    pub agent_name: Option<String>,
    pub phase: Option<String>,
    pub message: Option<String>,
    pub current_clip: Option<String>,
    #[serde(deserialize_with = "null_default")]
    pub processed_clips: u64,
    #[serde(deserialize_with = "null_default")]
    pub total_clips: u64,
    #[serde(deserialize_with = "null_default")]
    pub progress_percent: f64,
    pub coverage_percent: Option<f64>,
    pub skipped_segments: Option<u64>,
    #[serde(deserialize_with = "null_default")]
    pub temp_cache_bytes: u64,
    pub temp_cleared_at: Option<String>,
    #[serde(deserialize_with = "null_default")]
    pub updated_at: String,
    #[serde(deserialize_with = "null_default")]
    pub coverage: Vec<CoverageItem>,
    #[serde(deserialize_with = "null_default")]
    pub recent_logs: Vec<BridgeLogEntry>,
}

impl Default for StatusFile {
    fn default() -> Self {
        Self {
            state: "idle".into(),
            agent_name: None,
            phase: None,
            message: None,
            current_clip: None,
            processed_clips: 0,
            total_clips: 0,
            progress_percent: 0.0,
            coverage_percent: None,
            skipped_segments: None,
            temp_cache_bytes: 0,
            temp_cleared_at: None,
            updated_at: now_iso(),
            coverage: Vec::new(),
            recent_logs: Vec::new(),
        }
    }
}

// ---------- Storage ----------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageEntry {
    pub name: String,
    pub relative_path: String,
    pub bytes: u64,
    pub kind: String,
    pub category: String,
    pub modified_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream_url: Option<String>,
}

/// One storage bucket. `cap_bytes` is only present for the thumbnail cache and
/// `entries` only for the workspace folders, matching the contract JSON.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageBucketSummary {
    pub path: String,
    pub bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cap_bytes: Option<u64>,
    pub item_count: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entries: Option<Vec<StorageEntry>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageInventory {
    pub workspace_path: Option<String>,
    pub total_local_bytes: u64,
    pub thumbnail_cache: StorageBucketSummary,
    pub temp_cache: StorageBucketSummary,
    pub selected_media: StorageBucketSummary,
    pub outputs: StorageBucketSummary,
    pub state_files_bytes: u64,
    pub last_cleaned_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputFile {
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
    pub duration_sec: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub codec: Option<String>,
    pub aspect: String,
    pub modified_at: String,
    pub stream_url: String,
}

// ---------- Health ----------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemSummary {
    pub arch: String,
    /// `macos`, `linux` or `windows`.
    #[serde(default)]
    pub os: String,
    pub os_version: String,
    /// `desktop` or `headless`.
    #[serde(default)]
    pub mode: String,
    /// Resident memory of the Mosaic process, in MB.
    pub ram_mb: f64,
    pub bridge_url: String,
    pub bridge_latency_ms: f64,
    pub workspace_files_ready: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthCheckItem {
    pub id: String,
    pub name: String,
    pub detail: String,
    pub subtext: Option<String>,
    pub required: bool,
    pub status: String,
    pub install_command: Option<String>,
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthReport {
    pub checked_at: String,
    pub required_ready: u32,
    pub required_total: u32,
    pub overall_ready: u32,
    pub overall_total: u32,
    pub system_summary: SystemSummary,
    pub checks: Vec<HealthCheckItem>,
}

// ---------- Settings ----------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub theme: String,
    pub match_system_appearance: bool,
    pub always_show_durations: bool,
    pub thumbnail_cache_cap_mb: u64,
    pub auto_clear_temp_after_render: bool,
    pub auto_clear_temp_on_quit: bool,
    pub temp_warning_gb: f64,
    /// Empty until `state.rs` fills in the folder that suits this computer.
    pub default_workspace_dir: String,
    /// Agent proposals are approved as they are written. The open workspace carries a copy in
    /// `.mosaic/settings.json` for `media-bridge`.
    pub auto_approve: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: "dark-pure".into(),
            match_system_appearance: false,
            always_show_durations: true,
            thumbnail_cache_cap_mb: 150,
            auto_clear_temp_after_render: true,
            auto_clear_temp_on_quit: true,
            temp_warning_gb: 2.0,
            default_workspace_dir: String::new(),
            auto_approve: true,
        }
    }
}

// ---------- Workspaces and pulls ----------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceInfo {
    pub name: String,
    pub path: String,
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSummary {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub last_opened_at: Option<String>,
    #[serde(default)]
    pub pick_count: Option<u64>,
    #[serde(default)]
    pub output_count: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PulledFile {
    pub media_id: String,
    pub filename: String,
    pub local_path: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullFailure {
    pub media_id: String,
    pub filename: String,
    pub error: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullResult {
    pub pulled: Vec<PulledFile>,
    pub failed: Vec<PullFailure>,
    pub total_bytes: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn selection_tolerates_null_and_missing_fields() {
        let selection: SelectionFile = serde_json::from_value(json!({
            "items": [{ "mediaId": "a", "status": "approved", "highlights": null, "order": null }]
        }))
        .unwrap();
        assert_eq!(selection.version, 1);
        assert!(selection.items[0].is_approved());
        assert!(selection.items[0].highlights.is_empty());
    }

    #[test]
    fn auto_approve_is_on_unless_it_was_turned_off() {
        let read = |value| serde_json::from_value::<AppSettings>(value).unwrap();
        assert!(AppSettings::default().auto_approve);
        assert!(read(json!({ "theme": "dark-carbon" })).auto_approve, "saved by an earlier version");
        assert!(!read(json!({ "autoApprove": false })).auto_approve);
        assert_eq!(serde_json::to_value(AppSettings::default()).unwrap()["autoApprove"], true);
    }

    #[test]
    fn media_item_uses_contract_field_names() {
        let item = MediaItem {
            id: "x".into(),
            device_id: "volume:A".into(),
            relative_path: "a.mov".into(),
            folder_path: "".into(),
            filename: "a.mov".into(),
            kind: "video".into(),
            ext: "mov".into(),
            mime_type: "video/quicktime".into(),
            size_bytes: 1,
            created_at: None,
            modified_at: None,
            duration_sec: Some(1.0),
            width: None,
            height: None,
            fps: None,
            codec: None,
            orientation: None,
            is_4k: Some(true),
            thumb_url: "".into(),
            stream_url: "".into(),
        };
        let value = serde_json::to_value(item).unwrap();
        for key in ["deviceId", "relativePath", "sizeBytes", "durationSec", "is4k", "streamUrl"] {
            assert!(value.get(key).is_some(), "missing {key}");
        }
    }
}
