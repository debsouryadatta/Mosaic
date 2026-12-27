//! Clip metadata via `ffprobe`, cached in memory and filled in by background batches.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use tokio::sync::Semaphore;

use crate::models::MediaItem;
use crate::tools;

const PARALLEL: usize = 3;
/// Upper bound for one listing's batch, so opening a huge library never queues hours of USB reads.
/// The app lists again after each batch, so the rest follows only while the device stays open.
pub const MAX_BATCH: usize = 500;

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ProbeInfo {
    pub duration_sec: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub codec: Option<String>,
}

impl ProbeInfo {
    pub fn apply(&self, item: &mut MediaItem) {
        item.duration_sec = self.duration_sec;
        item.width = self.width;
        item.height = self.height;
        item.fps = self.fps;
        item.codec = self.codec.clone();
        if let (Some(width), Some(height)) = (self.width, self.height) {
            let orientation = match width.cmp(&height) {
                std::cmp::Ordering::Less => "vertical",
                std::cmp::Ordering::Equal => "square",
                std::cmp::Ordering::Greater => "horizontal",
            };
            item.orientation = Some(orientation.into());
            item.is_4k = Some(width.max(height) >= 3840);
        }
    }
}

/// Probes a path or loopback URL. Dimensions are as displayed, after rotation. Audio files only
/// report a duration and codec.
pub async fn ffprobe(input: &str) -> Option<ProbeInfo> {
    let args = ["-v", "error", "-print_format", "json", "-show_format", "-show_streams", input];
    let json = tools::stdout("ffprobe", &args, Duration::from_secs(30)).await?;
    summarize(&serde_json::from_str(&json).ok()?)
}

fn summarize(raw: &Value) -> Option<ProbeInfo> {
    let streams = raw["streams"].as_array()?;
    let number = |v: &Value| v.as_str().and_then(|s| s.parse::<f64>().ok()).filter(|n| *n > 0.0);
    // Cover art in a song is stored as a one-frame video stream.
    let is_video = |s: &&Value| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1;
    let Some(video) = streams.iter().find(is_video) else {
        let audio = streams.iter().find(|s| s["codec_type"] == "audio")?;
        return Some(ProbeInfo {
            duration_sec: number(&raw["format"]["duration"]).or_else(|| number(&audio["duration"])),
            codec: audio["codec_name"].as_str().map(str::to_string),
            ..Default::default()
        });
    };
    let rotation = video["side_data_list"]
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|d| d["rotation"].as_f64())
        .unwrap_or(0.0);
    let mut width = video["width"].as_u64().map(|v| v as u32);
    let mut height = video["height"].as_u64().map(|v| v as u32);
    if (rotation.abs() as i64) % 180 == 90 {
        std::mem::swap(&mut width, &mut height);
    }
    let rate = |field: &str| {
        let (num, den) = video[field].as_str()?.split_once('/')?;
        let (num, den) = (num.parse::<f64>().ok()?, den.parse::<f64>().ok()?);
        (num > 0.0 && den > 0.0).then(|| (num / den * 100.0).round() / 100.0)
    };
    Some(ProbeInfo {
        duration_sec: number(&raw["format"]["duration"]).or_else(|| number(&video["duration"])),
        width,
        height,
        fps: rate("avg_frame_rate").or_else(|| rate("r_frame_rate")),
        codec: video["codec_name"].as_str().map(str::to_string),
    })
}

pub type ProbeJob = Pin<Box<dyn Future<Output = Option<ProbeInfo>> + Send>>;

pub struct Prober {
    /// `None` marks a file that could not be probed, so it is not retried on every listing.
    results: Mutex<HashMap<String, Option<ProbeInfo>>>,
    in_flight: Mutex<HashSet<String>>,
    permits: Semaphore,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Default for Prober {
    fn default() -> Self {
        Self { results: Mutex::default(), in_flight: Mutex::default(), permits: Semaphore::new(PARALLEL) }
    }
}

impl Prober {
    pub fn cached(&self, key: &str) -> Option<Option<ProbeInfo>> {
        lock(&self.results).get(key).cloned()
    }

    pub fn forget_failures(&self) {
        lock(&self.results).retain(|_, result| result.is_some());
    }

    pub async fn probe(&self, key: &str, input: &str) -> Option<ProbeInfo> {
        if let Some(hit) = self.cached(key) {
            return hit;
        }
        let _permit = self.permits.acquire().await.ok()?;
        let result = ffprobe(input).await;
        lock(&self.results).insert(key.to_string(), result.clone());
        result
    }

    /// Blocks all probing until dropped, to stand in for a slow device.
    #[cfg(test)]
    pub async fn hold(&self) -> tokio::sync::SemaphorePermit<'_> {
        self.permits.acquire_many(PARALLEL as u32).await.unwrap()
    }

    /// Runs the jobs in the background, skipping ones already cached or queued. Returns `None`
    /// when there is nothing new to do.
    pub fn spawn_batch(
        self: &Arc<Self>,
        jobs: Vec<(String, ProbeJob)>,
    ) -> Option<tokio::task::JoinHandle<()>> {
        let jobs: Vec<_> = {
            let results = lock(&self.results);
            let mut in_flight = lock(&self.in_flight);
            jobs.into_iter()
                .filter(|(key, _)| !results.contains_key(key) && in_flight.insert(key.clone()))
                .collect()
        };
        if jobs.is_empty() {
            return None;
        }
        let prober = self.clone();
        Some(tokio::spawn(async move {
            let work = jobs.into_iter().map(|(key, job)| {
                let prober = &prober;
                async move {
                    let result = match prober.permits.acquire().await {
                        Ok(_permit) => job.await,
                        Err(_) => None,
                    };
                    lock(&prober.results).insert(key.clone(), result);
                    lock(&prober.in_flight).remove(&key);
                }
            });
            futures_util::future::join_all(work).await;
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rotated_clips_report_display_dimensions() {
        let info = summarize(&json!({
            "format": { "duration": "84.2" },
            "streams": [{ "codec_type": "audio", "codec_name": "aac" }, {
                "codec_type": "video", "codec_name": "hevc", "width": 3840, "height": 2160, "avg_frame_rate": "60000/1001",
                "side_data_list": [{ "rotation": -90 }]
            }]
        }))
        .unwrap();
        assert_eq!((info.width, info.height), (Some(2160), Some(3840)));
        assert_eq!((info.duration_sec, info.fps), (Some(84.2), Some(59.94)));
    }

    #[test]
    fn audio_files_report_duration_and_codec_only() {
        let info = summarize(&json!({
            "format": { "duration": "12.5" },
            "streams": [
                { "codec_type": "video", "codec_name": "mjpeg", "width": 600, "height": 600,
                  "disposition": { "attached_pic": 1 } },
                { "codec_type": "audio", "codec_name": "mp3" }
            ]
        }));
        let expected =
            ProbeInfo { duration_sec: Some(12.5), codec: Some("mp3".into()), ..Default::default() };
        assert_eq!(info, Some(expected), "cover art is not a video track");
        assert_eq!(summarize(&json!({ "streams": [] })), None);
    }

    #[tokio::test]
    async fn batches_run_once_and_cache_failures() {
        let prober = Arc::new(Prober::default());
        let job = || -> Vec<(String, ProbeJob)> { vec![("k".into(), Box::pin(async { None }))] };
        prober.spawn_batch(job()).expect("new work").await.unwrap();
        assert_eq!(prober.cached("k"), Some(None));
        assert!(prober.spawn_batch(job()).is_none());
    }
}
