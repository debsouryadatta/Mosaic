//! iPhone access through the read-only AFC helper.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use axum::body::Body;
use axum::http::{header, Response};
use reqwest::Method;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use super::{DeviceError, DeviceResult};
use crate::daemon::HelperDaemon;
use crate::models::{DeviceInfo, FolderNode, MediaItem};
use crate::probe::ProbeInfo;
use crate::range::StreamRequest;

/// How long a device poll waits for the phone before reusing the previous answer.
const POLL_WAIT: Duration = Duration::from_millis(2500);
const LISTING_TIMEOUT: Duration = Duration::from_secs(120);

pub struct IphoneLayer {
    daemon: HelperDaemon,
    client: reqwest::Client,
    latest: RwLock<Vec<DeviceInfo>>,
    polling: AtomicBool,
    /// Size and date per `deviceId/path` from the last listing, for thumbnail freshness.
    versions: RwLock<HashMap<String, String>>,
}

fn serial(device_id: &str) -> std::borrow::Cow<'_, str> {
    urlencoding::encode(device_id.strip_prefix("iphone:").unwrap_or(device_id))
}

fn unreachable(error: reqwest::Error) -> DeviceError {
    if error.is_timeout() {
        return DeviceError::new(504, "The iPhone did not respond in time.");
    }
    DeviceError::new(503, "The iPhone bridge is not reachable.")
}

impl IphoneLayer {
    pub fn new(daemon: HelperDaemon) -> Self {
        // A system-wide proxy must never see loopback traffic.
        let client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(3))
            .build()
            .expect("static HTTP client configuration is valid");
        Self {
            daemon,
            client,
            latest: RwLock::default(),
            polling: AtomicBool::new(false),
            versions: RwLock::default(),
        }
    }

    async fn request(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
    ) -> DeviceResult<reqwest::RequestBuilder> {
        let endpoint = self.daemon.endpoint().await?;
        Ok(self
            .client
            .request(method, format!("{}{path}", endpoint.base_url))
            .bearer_auth(endpoint.token)
            .query(query))
    }

    /// Turns the helper's `{ error, message }` bodies into errors with the same status.
    async fn checked(response: reqwest::Response) -> DeviceResult<reqwest::Response> {
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let body: Value = response.json().await.unwrap_or_default();
        let message = body["message"].as_str().unwrap_or("The iPhone could not be read.");
        Err(DeviceError::new(status.as_u16(), message))
    }

    async fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> DeviceResult<T> {
        let request = self.request(Method::GET, path, query).await?.timeout(LISTING_TIMEOUT);
        let response = Self::checked(request.send().await.map_err(unreachable)?).await?;
        response.json().await.map_err(unreachable)
    }

    fn latest(&self) -> Vec<DeviceInfo> {
        self.latest.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Never fails: without an iPhone, the helper or pymobiledevice3 the list is just empty.
    /// The first look at a large camera roll takes a while, so it finishes in the background.
    pub async fn poll(self: &Arc<Self>) -> Vec<DeviceInfo> {
        if !self.polling.swap(true, Ordering::SeqCst) {
            let layer = self.clone();
            let update = tokio::spawn(async move {
                let mut devices: Vec<DeviceInfo> = layer.get("/devices", &[]).await.unwrap_or_default();
                for device in &mut devices {
                    // The helper is the same everywhere; ImageCaptureCore exists on macOS only.
                    device.protocol = crate::platform::iphone_protocol().into();
                }
                *layer.latest.write().unwrap_or_else(|e| e.into_inner()) = devices;
                layer.polling.store(false, Ordering::SeqCst);
            });
            let _ = tokio::time::timeout(POLL_WAIT, update).await;
        }
        self.latest()
    }

    pub async fn media(&self, device_id: &str, folder: &str) -> DeviceResult<Vec<MediaItem>> {
        let path = format!("/devices/{}/media", serial(device_id));
        let query = [("folder", folder)];
        let items: Vec<MediaItem> = self.get(&path, if folder.is_empty() { &[] } else { &query }).await?;
        let mut versions = self.versions.write().unwrap_or_else(|e| e.into_inner());
        for item in &items {
            let modified = item.modified_at.as_deref().unwrap_or_default();
            versions.insert(
                format!("{device_id}/{}", item.relative_path),
                format!("{}-{modified}", item.size_bytes),
            );
        }
        Ok(items)
    }

    pub fn known_version(&self, device_id: &str, relative_path: &str) -> Option<String> {
        let versions = self.versions.read().unwrap_or_else(|e| e.into_inner());
        versions.get(&format!("{device_id}/{relative_path}")).cloned()
    }

    pub async fn folders(&self, device_id: &str) -> DeviceResult<Vec<FolderNode>> {
        self.get(&format!("/devices/{}/folders", serial(device_id)), &[]).await
    }

    pub async fn probe(&self, device_id: &str, relative_path: &str) -> Option<ProbeInfo> {
        let path = format!("/devices/{}/probe", serial(device_id));
        self.get(&path, &[("path", relative_path)]).await.ok()
    }

    pub async fn thumb(&self, device_id: &str, relative_path: &str) -> DeviceResult<Vec<u8>> {
        let path = format!("/devices/{}/thumb", serial(device_id));
        let request = self.request(Method::GET, &path, &[("path", relative_path)]).await?;
        let response = request.timeout(LISTING_TIMEOUT).send().await.map_err(unreachable)?;
        let bytes = Self::checked(response).await?.bytes().await.map_err(unreachable)?;
        Ok(bytes.to_vec())
    }

    /// Passes the range request through and relays the helper's answer, `206` included.
    pub async fn stream(
        &self,
        device_id: &str,
        relative_path: &str,
        request: StreamRequest,
    ) -> DeviceResult<Response<Body>> {
        let method = if request.head { Method::HEAD } else { Method::GET };
        let path = format!("/devices/{}/stream", serial(device_id));
        let mut upstream = self.request(method, &path, &[("path", relative_path)]).await?;
        if let Some(range) = request.range {
            upstream = upstream.header(header::RANGE, range);
        }
        if let Some(tag) = request.if_range {
            upstream = upstream.header(header::IF_RANGE, tag);
        }
        // No overall timeout: a paused player legitimately keeps its request open.
        let response = upstream.send().await.map_err(unreachable)?;
        let status = response.status();
        if !status.is_success() && status != reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
            return Err(Self::checked(response).await.err().unwrap_or_else(DeviceError::not_found));
        }
        let mut builder = Response::builder().status(status);
        for name in [
            header::CONTENT_TYPE,
            header::CONTENT_LENGTH,
            header::CONTENT_RANGE,
            header::ACCEPT_RANGES,
            header::ETAG,
            header::CACHE_CONTROL,
            header::X_CONTENT_TYPE_OPTIONS,
            header::CONTENT_SECURITY_POLICY,
        ] {
            if let Some(value) = response.headers().get(&name) {
                builder = builder.header(name, value);
            }
        }
        let body = if request.head { Body::empty() } else { Body::from_stream(response.bytes_stream()) };
        builder.body(body).map_err(|e| DeviceError::new(502, e.to_string()))
    }

    /// Asks the helper for a verified copy at `dest`, which it confines to `.mosaic/selected_media/`.
    pub async fn pull(
        &self,
        device_id: &str,
        relative_path: &str,
        dest: &str,
    ) -> DeviceResult<(u64, String)> {
        let path = format!("/devices/{}/pull", serial(device_id));
        let request = self.request(Method::POST, &path, &[]).await?;
        let request = request.json(&json!({ "path": relative_path, "dest": dest }));
        let response = Self::checked(request.send().await.map_err(unreachable)?).await?;
        let body: Value = response.json().await.map_err(unreachable)?;
        match (body["sizeBytes"].as_u64(), body["sha256"].as_str()) {
            (Some(size), Some(sha256)) => Ok((size, sha256.to_string())),
            _ => Err(DeviceError::new(502, "The iPhone bridge returned an unexpected reply.")),
        }
    }

    pub async fn shutdown(&self) {
        self.daemon.shutdown().await;
    }
}
