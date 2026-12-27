//! Authenticated loopback server for thumbnails, clips and the `media-bridge` CLI.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use tower_http::cors::{AllowOrigin, CorsLayer};

use crate::devices::{extension, media_type, DeviceError, DeviceResult};
use crate::models::BridgeInfo;
use crate::platform;
use crate::range::{file_response, StreamRequest};
use crate::state::AppCore;
use crate::storage;

/// The packaged app and the Vite dev server. `<img>` and `<video>` need no CORS at all.
const ORIGINS: [&str; 4] =
    ["tauri://localhost", "http://tauri.localhost", "http://localhost:1420", "http://127.0.0.1:1420"];

type Core = State<Arc<AppCore>>;

impl IntoResponse for DeviceError {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let code = status.canonical_reason().unwrap_or("error").to_lowercase().replace(' ', "_");
        (status, Json(json!({ "ok": false, "error": code, "message": self.message }))).into_response()
    }
}

fn internal(message: String) -> DeviceError {
    DeviceError::new(409, message)
}

/// Compares without revealing how many leading characters matched.
fn same_token(offered: &str, expected: &str) -> bool {
    offered.len() == expected.len()
        && offered.bytes().zip(expected.bytes()).fold(0, |diff, (a, b)| diff | (a ^ b)) == 0
}

fn is_authorized(uri: &Uri, headers: &HeaderMap, expected: &str) -> bool {
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, token)| token.trim());
    let query = uri.query().unwrap_or_default().split('&').find_map(|pair| pair.strip_prefix("token="));
    bearer.into_iter().chain(query).any(|token| same_token(token, expected))
}

/// Rejects foreign `Host` names, which is how a web page would reach us through DNS rebinding.
fn is_local_host(headers: &HeaderMap) -> bool {
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or_default();
    matches!(host.rsplit_once(':').map_or(host, |(name, _)| name), "127.0.0.1" | "localhost")
}

async fn guard(State(core): Core, request: Request, next: Next) -> Response {
    if !is_local_host(request.headers()) {
        return DeviceError::new(403, "Only local requests are allowed.").into_response();
    }
    let token = core.urls.bridge().map(|b| b.token.as_str()).unwrap_or_default();
    let open = request.uri().path() == "/health";
    if !open && (token.is_empty() || !is_authorized(request.uri(), request.headers(), token)) {
        return DeviceError::new(401, "Missing or invalid token.").into_response();
    }
    next.run(request).await
}

async fn health(State(core): Core) -> Response {
    Json(json!({
        "ok": true,
        "workspace": core.workspace(),
        "bridgePort": core.urls.bridge().map(|b| b.port),
        "mode": core.mode,
        "pid": std::process::id(),
        "os": platform::os_id(),
        "autoApprove": core.settings().auto_approve,
    }))
    .into_response()
}

async fn devices(State(core): Core) -> Response {
    Json(core.devices.list().await).into_response()
}

#[derive(Deserialize)]
struct FolderQuery {
    folder: Option<String>,
}

async fn device_media(
    State(core): Core,
    Path(device_id): Path<String>,
    Query(query): Query<FolderQuery>,
) -> DeviceResult<Response> {
    Ok(Json(core.devices.media(&device_id, query.folder.as_deref()).await?).into_response())
}

async fn device_folders(State(core): Core, Path(device_id): Path<String>) -> DeviceResult<Response> {
    Ok(Json(core.devices.folders(&device_id).await?).into_response())
}

async fn media(
    State(core): Core,
    Path((device_id, path)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
) -> DeviceResult<Response> {
    let request = StreamRequest::new(&headers, method == Method::HEAD);
    core.devices.stream(&device_id, &path, request).await
}

async fn thumb(State(core): Core, Path((device_id, path)): Path<(String, String)>) -> DeviceResult<Response> {
    let bytes = core.devices.thumb(&device_id, &path).await?;
    let headers = [
        (header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg")),
        // Mosaic's bounded LRU is the only place thumbnails persist.
        (header::CACHE_CONTROL, HeaderValue::from_static("private, no-store")),
        (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
    ];
    Ok((headers, Body::from(bytes)).into_response())
}

#[derive(Deserialize)]
struct LocalQuery {
    bucket: String,
    path: String,
}

async fn local_file(
    State(core): Core,
    Query(query): Query<LocalQuery>,
    method: Method,
    headers: HeaderMap,
) -> DeviceResult<Response> {
    let workspace = core.require_workspace().map_err(internal)?;
    let path = storage::resolve_entry(&workspace, &query.bucket, &query.path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::InvalidInput {
            DeviceError::new(400, e.to_string())
        } else {
            DeviceError::new(404, "That file no longer exists.")
        }
    })?;
    let request = StreamRequest::new(&headers, method == Method::HEAD);
    let (_, mime) = media_type(&extension(&query.path));
    Ok(file_response(&path, mime, &request, ()).await?)
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct PullBody {
    media_ids: Option<Vec<String>>,
}

async fn pull_approved(State(core): Core, body: Bytes) -> DeviceResult<Response> {
    let body: PullBody = if body.is_empty() {
        PullBody::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|_| DeviceError::new(400, "Expected JSON like {\"mediaIds\": [\"...\"]}."))?
    };
    // Finishes even if the caller hangs up, so no copy is left half recorded.
    let result = tokio::spawn(async move { core.pull_approved(body.media_ids).await })
        .await
        .map_err(|e| DeviceError::new(500, e.to_string()))?;
    Ok(Json(result.map_err(internal)?).into_response())
}

async fn clean_temp(State(core): Core) -> DeviceResult<Response> {
    Ok(Json(core.clear_storage("temp_cache").await.map_err(internal)?).into_response())
}

async fn settings(State(core): Core) -> Response {
    Json(core.settings()).into_response()
}

/// Takes any subset of the settings and answers with all of them.
async fn update_settings(State(core): Core, body: Bytes) -> DeviceResult<Response> {
    let refused = |message: String| DeviceError::new(400, message);
    let changes: Value = serde_json::from_slice(&body)
        .map_err(|_| refused("Expected JSON like {\"autoApprove\": false}.".into()))?;
    Ok(Json(core.patch_settings(changes, "agent").await.map_err(refused)?).into_response())
}

/// Only headless mode can be stopped from outside. The window belongs to the user.
async fn shutdown(State(core): Core) -> Response {
    if core.mode != "headless" {
        let message = "Mosaic is running in desktop UI mode. Close the app window to quit.";
        let body = json!({ "ok": false, "error": "desktop_mode", "message": message });
        return (StatusCode::CONFLICT, Json(body)).into_response();
    }
    // Stopping lets open responses finish, this one included.
    core.stop_requested.notify_one();
    Json(json!({ "ok": true, "stopping": true })).into_response()
}

pub fn router(core: Arc<AppCore>) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::list(ORIGINS.map(HeaderValue::from_static)))
        .allow_methods([Method::GET, Method::HEAD, Method::POST])
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE, header::RANGE, header::IF_RANGE])
        .expose_headers([header::ACCEPT_RANGES, header::CONTENT_LENGTH, header::CONTENT_RANGE, header::ETAG]);
    // axum answers HEAD through the GET routes; handlers check the method to skip the body.
    Router::new()
        .route("/health", get(health))
        .route("/api/devices", get(devices))
        .route("/api/devices/{device_id}/media", get(device_media))
        .route("/api/devices/{device_id}/folders", get(device_folders))
        .route("/media/{device_id}/{*path}", get(media))
        .route("/thumb/{device_id}/{*path}", get(thumb))
        .route("/local/file", get(local_file))
        .route("/api/pull-approved", post(pull_approved))
        .route("/api/clean-temp", post(clean_temp))
        .route("/api/settings", get(settings).post(update_settings))
        .route("/api/shutdown", post(shutdown))
        .layer(middleware::from_fn_with_state(core.clone(), guard))
        // Outermost, so preflight requests are answered before the token check.
        .layer(cors)
        .with_state(core)
}

/// Binds a free loopback port and serves in the background.
pub async fn start(core: &Arc<AppCore>) -> std::io::Result<BridgeInfo> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let bridge = BridgeInfo {
        base_url: format!("http://127.0.0.1:{port}"),
        token: hex::encode(rand::random::<[u8; 32]>()),
        port,
    };
    core.urls.set(bridge.clone());
    let app = router(core.clone());
    let mut closing = core.closing.subscribe();
    let server = tokio::spawn(async move {
        let stop = async move {
            let _ = closing.wait_for(|closing| *closing).await;
        };
        if let Err(error) = axum::serve(listener, app).with_graceful_shutdown(stop).await {
            log!("media server stopped: {error}");
        }
    });
    *core.server.lock().unwrap_or_else(|e| e.into_inner()) = Some(server);
    Ok(bridge)
}

#[cfg(test)]
mod tests {
    use std::path::{Path as FsPath, PathBuf};
    use std::sync::Mutex;
    use std::time::Duration;

    use reqwest::{Client, Response, StatusCode};

    use super::*;
    use crate::models::{MediaItem, PullResult, SelectionFile, SelectionItem, StatusFile};
    use crate::state::Paths;
    use crate::workspace::{bridge_path, data_dir, read_json, settings_path, status_path, write_json};

    type Events = Arc<Mutex<Vec<(String, Value)>>>;

    struct App {
        dir: tempfile::TempDir,
        core: Arc<AppCore>,
        bridge: BridgeInfo,
        client: Client,
        events: Events,
    }

    impl App {
        async fn start() -> Self {
            Self::with_assets(Vec::new()).await
        }

        async fn with_assets(assets: Vec<PathBuf>) -> Self {
            Self::with_mode(assets, "desktop").await
        }

        async fn with_mode(assets: Vec<PathBuf>, mode: &'static str) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let events = Events::default();
            let sink = events.clone();
            let core = AppCore::new(
                Paths {
                    config_file: dir.path().join("config/config.json"),
                    cache_dir: dir.path().join("cache"),
                    volumes_root: dir.path().join("no-volumes"),
                    assets,
                },
                mode,
                Arc::new(move |event, payload| sink.lock().unwrap().push((event.into(), payload))),
            )
            .unwrap();
            let bridge = super::start(&core).await.unwrap();
            let client = Client::builder().no_proxy().build().unwrap();
            Self { dir, core, bridge, client, events }
        }

        async fn open_workspace(&self) -> PathBuf {
            let path = self.dir.path().join("ws");
            self.core.open_workspace(path.to_str().unwrap()).await.unwrap().path.into()
        }

        /// A stand-in for a connected device holding one 1000-byte clip and a photo.
        async fn add_device(&self) -> String {
            let device = self.dir.path().join("device/DCIM/100 APPLE");
            std::fs::create_dir_all(&device).unwrap();
            let bytes: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
            std::fs::write(device.join("IMG #1.MOV"), bytes).unwrap();
            let root = self.dir.path().join("device");
            self.core.devices.volumes.add_local_folder(&root).await.unwrap().id
        }

        async fn post(&self, path: &str, body: &str) -> (StatusCode, Value) {
            let request = self.client.post(format!("{}{path}", self.bridge.base_url));
            let request = request.bearer_auth(&self.bridge.token).body(body.to_string());
            let response = request.send().await.unwrap();
            (response.status(), response.json().await.unwrap())
        }

        async fn get(&self, url: &str, range: Option<&str>) -> Response {
            let mut request = self.client.get(url);
            if let Some(range) = range {
                request = request.header("Range", range);
            }
            request.send().await.unwrap()
        }

        /// Lists until background probing has filled in the file's duration.
        async fn probed(&self, device: &str, path: &str) -> MediaItem {
            for _ in 0..100 {
                let items = self.core.devices.media(device, None).await.unwrap();
                let item = items.into_iter().find(|item| item.relative_path == path).unwrap();
                if item.duration_sec.is_some() {
                    return item;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            panic!("{path} was never probed");
        }

        async fn wait_for(&self, event: &str, check: impl Fn(&Value) -> bool) {
            for _ in 0..100 {
                if self.events.lock().unwrap().iter().any(|(e, payload)| e == event && check(payload)) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            panic!("never saw a matching {event}");
        }
    }

    fn header<'a>(response: &'a Response, name: &str) -> &'a str {
        response.headers().get(name).map(|v| v.to_str().unwrap()).unwrap_or_default()
    }

    /// Silence as 8-bit mono at 8 kHz.
    fn wav(seconds: u32) -> Vec<u8> {
        let size = seconds * 8000;
        let mut bytes = b"RIFF".to_vec();
        bytes.extend((36 + size).to_le_bytes());
        bytes.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        bytes.extend([8000u32.to_le_bytes(), 8000u32.to_le_bytes()].concat());
        bytes.extend(b"\x01\0\x08\0data");
        bytes.extend(size.to_le_bytes());
        bytes.resize(44 + size as usize, 128);
        bytes
    }

    fn pick(item: &MediaItem, status: &str) -> SelectionItem {
        SelectionItem {
            media_id: item.id.clone(),
            device_id: item.device_id.clone(),
            relative_path: item.relative_path.clone(),
            filename: item.filename.clone(),
            kind: item.kind.clone(),
            size_bytes: item.size_bytes,
            status: status.into(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn every_route_except_health_needs_the_token() {
        let app = App::start().await;
        let base = &app.bridge.base_url;
        assert_eq!(app.bridge.token.len(), 64);
        assert_eq!(app.get(&format!("{base}/health"), None).await.status(), 200);
        for path in [
            "/api/devices",
            "/api/settings",
            "/media/a/b.mov",
            "/thumb/a/b.mov",
            "/local/file?bucket=output&path=a",
            "/nope",
        ] {
            assert_eq!(app.get(&format!("{base}{path}"), None).await.status(), 401, "{path}");
        }
        for path in ["/api/clean-temp", "/api/settings", "/api/shutdown"] {
            let post = app.client.post(format!("{base}{path}")).send().await.unwrap();
            assert_eq!(post.status(), 401, "{path}");
        }
        assert_eq!(app.get(&format!("{base}/api/devices?token=wrong"), None).await.status(), 401);
        let url = format!("{base}/api/devices");
        assert_eq!(app.client.get(&url).bearer_auth(&app.bridge.token).send().await.unwrap().status(), 200);
        let rebound = app.client.get(format!("{base}/health")).header("Host", "evil.example").send().await;
        assert_eq!(rebound.unwrap().status(), 403);
    }

    #[tokio::test]
    async fn cors_only_admits_the_app() {
        let app = App::start().await;
        let ask = |origin: &'static str| {
            app.client
                .request(Method::OPTIONS, format!("{}/api/devices", app.bridge.base_url))
                .header("Origin", origin)
                .header("Access-Control-Request-Method", "GET")
                .send()
        };
        let allowed = ask("tauri://localhost").await.unwrap();
        assert_eq!(header(&allowed, "access-control-allow-origin"), "tauri://localhost");
        let foreign = ask("https://evil.example").await.unwrap();
        assert_eq!(header(&foreign, "access-control-allow-origin"), "");
    }

    #[tokio::test]
    async fn streams_true_byte_ranges_from_a_device() {
        let app = App::start().await;
        let device = app.add_device().await;
        let items = app.core.devices.media(&device, None).await.unwrap();
        assert_eq!(items.len(), 1);
        let url = &items[0].stream_url;

        let full = app.get(url, None).await;
        assert_eq!((full.status(), header(&full, "accept-ranges")), (StatusCode::OK, "bytes"));
        assert_eq!(header(&full, "content-type"), "video/quicktime");
        let bytes = full.bytes().await.unwrap();
        assert_eq!(bytes.len(), 1000);

        let part = app.get(url, Some("bytes=100-199")).await;
        assert_eq!(part.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(header(&part, "content-range"), "bytes 100-199/1000");
        assert_eq!(header(&part, "content-length"), "100");
        assert_eq!(part.bytes().await.unwrap(), bytes[100..200]);

        let tail = app.get(url, Some("bytes=-10")).await;
        assert_eq!(header(&tail, "content-range"), "bytes 990-999/1000");
        assert_eq!(tail.bytes().await.unwrap(), bytes[990..]);

        let beyond = app.get(url, Some("bytes=1000-")).await;
        assert_eq!(beyond.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(header(&beyond, "content-range"), "bytes */1000");

        let head = app.client.head(url).header("Range", "bytes=0-1").send().await.unwrap();
        assert_eq!((head.status(), header(&head, "content-length")), (StatusCode::PARTIAL_CONTENT, "2"));

        let escape = url.replace("DCIM/", "..%2F..%2F");
        assert_eq!(app.get(&escape, None).await.status(), 400);
        let folders = app.core.devices.folders(&device).await.unwrap();
        assert_eq!(folders[0].children[0].children[0].path, "DCIM/100 APPLE");
        let scoped = app.core.devices.media(&device, Some("DCIM/100 APPLE")).await.unwrap();
        assert_eq!(scoped.len(), 1);
    }

    #[tokio::test]
    async fn streams_audio_and_other_files_without_thumbnails() {
        let app = App::start().await;
        let root = app.dir.path().join("card");
        std::fs::create_dir_all(root.join("Audio/Memos")).unwrap();
        let bytes: Vec<u8> = (0..500u32).map(|i| (i % 251) as u8).collect();
        let files = [
            ("Audio/song.mp3", "audio", "audio/mpeg"),
            ("Audio/Memos/memo.m4a", "audio", "audio/mp4"),
            ("notes.pdf", "other", "application/pdf"),
            ("page.html", "other", "application/octet-stream"),
            ("README", "other", "application/octet-stream"),
            ("logo.svg", "photo", "image/svg+xml"),
        ];
        for (name, ..) in files {
            std::fs::write(root.join(name), &bytes).unwrap();
        }
        let state = || -> Vec<_> {
            let walk = walkdir::WalkDir::new(&root).sort_by_file_name();
            let entries = walk.into_iter().map(|entry| entry.unwrap());
            entries.map(|e| (e.path().to_owned(), e.metadata().unwrap().modified().unwrap())).collect()
        };
        let before = state();
        let device = app.core.devices.volumes.add_local_folder(&root).await.unwrap();
        assert_eq!((device.item_count, device.total_bytes), (Some(6), Some(3000)));

        let items = app.core.devices.media(&device.id, None).await.unwrap();
        assert_eq!(items.len(), files.len());
        for (name, kind, mime) in files {
            let item = items.iter().find(|item| item.relative_path == name).unwrap();
            assert_eq!((item.kind.as_str(), item.mime_type.as_str()), (kind, mime), "{name}");
            let part = app.get(&item.stream_url, Some("bytes=100-199")).await;
            assert_eq!(part.status(), StatusCode::PARTIAL_CONTENT, "{name}");
            assert_eq!(header(&part, "content-type"), mime);
            assert_eq!(header(&part, "accept-ranges"), "bytes");
            assert_eq!(header(&part, "content-range"), "bytes 100-199/500");
            let sandbox = if name == "logo.svg" { "sandbox" } else { "" };
            assert_eq!(header(&part, "content-security-policy"), sandbox, "{name}");
            assert_eq!(part.bytes().await.unwrap(), bytes[100..200]);
            if kind != "photo" {
                assert_eq!(item.thumb_url, "", "{name}");
                let thumb = app.get(&app.core.urls.thumb(&device.id, name), None).await;
                assert_eq!(thumb.status(), StatusCode::NOT_FOUND, "{name}");
            }
        }

        let tree = app.core.devices.folders(&device.id).await.unwrap().remove(0);
        let audio = &tree.children[0];
        assert_eq!((tree.item_count, tree.total_bytes), (6, 3000));
        assert_eq!((audio.path.as_str(), audio.item_count, audio.total_bytes), ("Audio", 2, 1000));
        assert_eq!((audio.children[0].path.as_str(), audio.children[0].total_bytes), ("Audio/Memos", 500));
        assert_eq!(state(), before, "browsing must not change the device");
    }

    #[tokio::test]
    async fn pulls_approved_audio_and_files_without_an_extension() {
        let app = App::start().await;
        let ws = app.open_workspace().await;
        let root = app.dir.path().join("card");
        for folder in ["a", "b"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
            std::fs::write(root.join(folder).join("README"), folder).unwrap();
        }
        std::fs::write(root.join("song.mp3"), b"music").unwrap();
        std::fs::write(root.join("empty.txt"), b"").unwrap();
        let device = app.core.devices.volumes.add_local_folder(&root).await.unwrap().id;
        let items = app.core.devices.media(&device, None).await.unwrap();
        let items: Vec<_> = items.iter().map(|item| pick(item, "approved")).collect();
        app.core.save_selection(SelectionFile { items, ..Default::default() }).await.unwrap();
        let result = app.core.pull_approved(None).await.unwrap();
        assert_eq!((result.pulled.len(), result.failed.len(), result.total_bytes), (4, 0, 7), "{result:?}");
        let folder = data_dir(&ws).join("selected_media");
        assert_eq!(std::fs::read(folder.join("song.mp3")).unwrap(), b"music");
        let names = std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap());
        assert!(names.into_iter().all(|name| !name.ends_with('.')), "no stray dot without an extension");
    }

    #[tokio::test]
    async fn late_metadata_announces_its_device_every_time() {
        let app = App::start().await;
        let device = app.add_device().await;
        let announced = || {
            let events = app.events.lock().unwrap();
            events.iter().filter(|(e, p)| e == "media:updated" && p == &json!({ "deviceId": device })).count()
        };
        for round in 0..2 {
            let slow = app.core.devices.prober.hold().await;
            app.core.devices.media(&device, None).await.unwrap();
            assert_eq!(announced(), round, "nothing to announce while probing");
            drop(slow);
            for _ in 0..100 {
                if announced() > round {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            assert_eq!(announced(), round + 1);
            // The clip is not a real video, so it can be probed again.
            app.core.devices.prober.forget_failures();
        }
    }

    #[tokio::test]
    async fn local_files_stay_inside_their_bucket() {
        let app = App::start().await;
        let ws = app.open_workspace().await;
        std::fs::write(data_dir(&ws).join("output/cut v1.mp4"), b"0123456789").unwrap();
        let url = app.core.urls.local("output", "cut v1.mp4");
        let part = app.get(&url, Some("bytes=2-4")).await;
        assert_eq!(
            (part.status(), header(&part, "content-type")),
            (StatusCode::PARTIAL_CONTENT, "video/mp4")
        );
        assert_eq!(part.bytes().await.unwrap(), "234");
        for (bucket, path) in
            [("output", "../status.json"), ("output", "/etc/hosts"), ("..", "x"), ("thumbs", "x")]
        {
            let url = app.core.urls.local(bucket, path);
            assert_eq!(app.get(&url, None).await.status(), 400, "{bucket} {path}");
        }
        assert_eq!(app.get(&app.core.urls.local("output", "gone.mp4"), None).await.status(), 404);
    }

    #[tokio::test]
    async fn pulls_only_approved_clips_and_verifies_them() {
        let app = App::start().await;
        let ws = app.open_workspace().await;
        let device = app.add_device().await;
        let item = app.core.devices.media(&device, None).await.unwrap().remove(0);
        let save = |status: &str| SelectionFile { items: vec![pick(&item, status)], ..Default::default() };
        let pull = || async {
            let url = format!("{}/api/pull-approved", app.bridge.base_url);
            let response = app.client.post(url).bearer_auth(&app.bridge.token).send().await.unwrap();
            response.json::<PullResult>().await.unwrap()
        };

        app.core.save_selection(save("ai_pick")).await.unwrap();
        assert!(pull().await.pulled.is_empty(), "AI picks are not approvals");
        let refused = app.core.pull_approved(Some(vec![item.id.clone()])).await.unwrap();
        assert_eq!((refused.pulled.len(), refused.failed.len()), (0, 1));
        assert_eq!(std::fs::read_dir(data_dir(&ws).join("selected_media")).unwrap().count(), 0);

        let (saved, count) = app.core.approve_pending([item.id.clone()].into()).await.unwrap();
        assert_eq!(count, 1);
        assert!(saved.items[0].is_approved());
        app.wait_for("selection:updated", |s| s["items"][0]["status"] == "approved").await;
        assert_eq!(std::fs::read_dir(data_dir(&ws).join("selected_media")).unwrap().count(), 0);
        let first = pull().await;
        assert_eq!((first.pulled.len(), first.total_bytes), (1, 1000), "{first:?}");
        let copy = data_dir(&ws).join("selected_media/IMG #1.MOV");
        assert_eq!(first.pulled[0].local_path, copy.to_string_lossy());
        assert_eq!(first.pulled[0].sha256, crate::pull::sha256_file(&copy).await.unwrap());
        let selection = app.core.selection().await.unwrap();
        assert_eq!(
            selection.items[0].pulled_local_path.as_deref(),
            Some(".mosaic/selected_media/IMG #1.MOV")
        );

        // A second pull keeps the verified copy; a damaged one is replaced.
        let modified = copy.metadata().unwrap().modified().unwrap();
        assert_eq!(pull().await.pulled.len(), 1);
        assert_eq!(copy.metadata().unwrap().modified().unwrap(), modified);
        std::fs::write(&copy, b"damaged").unwrap();
        assert_eq!(pull().await.pulled.len(), 1);
        assert_eq!(copy.metadata().unwrap().len(), 1000);
        assert_eq!(
            std::fs::read_dir(data_dir(&ws).join("selected_media")).unwrap().count(),
            1,
            "no partial files"
        );

        // Deleting the copy updates the selection and leaves the device alone.
        app.core.delete_storage_entry("selected_media", "IMG #1.MOV".into()).await.unwrap();
        let selection = app.core.selection().await.unwrap();
        assert_eq!(selection.items[0].pulled_local_path, None);
        assert!(app.dir.path().join("device/DCIM/100 APPLE/IMG #1.MOV").exists());
    }

    #[tokio::test]
    async fn clearing_everything_never_touches_a_device() {
        let app = App::start().await;
        let ws = app.open_workspace().await;
        app.add_device().await;
        for file in ["temp_cache/a.wav", "selected_media/b.mov", "output/c.mp4"] {
            std::fs::write(data_dir(&ws).join(file), b"12345").unwrap();
        }
        app.core.devices.cache.put("t", "1", b"thumb").unwrap();
        let before = app.core.inventory().await;
        assert_eq!(before.temp_cache.entries.as_ref().unwrap()[0].category, "audio");
        assert_eq!(before.total_local_bytes, 20 + before.state_files_bytes);

        let after = app.core.clear_storage("all_local").await.unwrap();
        assert_eq!(after.total_local_bytes, after.state_files_bytes);
        assert!(after.last_cleaned_at.is_some());
        let status = app.core.status().await.unwrap();
        assert_eq!(status.temp_cache_bytes, 0);
        assert!(status.temp_cleared_at.is_some());
        assert!(app.dir.path().join("device/DCIM/100 APPLE/IMG #1.MOV").exists());
        assert!(app.core.clear_storage("/Volumes").await.is_err());
    }

    #[tokio::test]
    async fn a_finished_render_clears_temp_files_and_emits_events() {
        let app = App::start().await;
        let ws = app.open_workspace().await;
        let bridge: Value = read_json(&bridge_path(&ws)).unwrap().unwrap();
        assert_eq!(bridge["token"], app.bridge.token.as_str());
        assert_eq!(bridge["workspacePath"], ws.to_str().unwrap());
        let write = |state: &str| {
            let status = StatusFile { state: state.into(), ..Default::default() };
            write_json(&status_path(&ws), &status, 0o644).unwrap();
        };

        std::fs::create_dir(data_dir(&ws).join("temp_cache/frames")).unwrap();
        std::fs::write(data_dir(&ws).join("temp_cache/frames/1.jpg"), b"frame").unwrap();
        write("rendering");
        app.wait_for("status:updated", |s| s["state"] == "rendering").await;
        app.wait_for("storage:updated", |s| s["tempCache"]["bytes"] == 5).await;
        assert!(data_dir(&ws).join("temp_cache/frames/1.jpg").exists(), "still rendering");

        std::fs::write(data_dir(&ws).join("output/finished.mp4"), b"test").unwrap();
        write("completed");
        app.wait_for("status:updated", |s| s["state"] == "completed" && !s["tempClearedAt"].is_null()).await;
        app.wait_for("outputs:updated", |files| files[0]["name"] == "finished.mp4").await;
        assert!(
            !data_dir(&ws).join("temp_cache/frames").exists() && data_dir(&ws).join("temp_cache").is_dir()
        );

        app.core.shutdown().await;
        assert!(!bridge_path(&ws).exists());
    }

    #[tokio::test]
    async fn quitting_clears_temp_files_only_when_asked() {
        for clear in [true, false] {
            let app = App::start().await;
            let ws = app.open_workspace().await;
            let mut settings = app.core.settings();
            settings.auto_clear_temp_on_quit = clear;
            app.core.patch_settings(serde_json::to_value(settings).unwrap(), "user").await.unwrap();
            std::fs::write(data_dir(&ws).join("temp_cache/a.wav"), b"x").unwrap();
            app.core.shutdown().await;
            assert_eq!(data_dir(&ws).join("temp_cache/a.wav").exists(), !clear);
        }
    }

    #[tokio::test]
    async fn health_describes_the_running_mosaic() {
        for mode in ["desktop", "headless"] {
            let app = App::with_mode(Vec::new(), mode).await;
            let url = format!("{}/health", app.bridge.base_url);
            let health: Value = app.get(&url, None).await.json().await.unwrap();
            assert_eq!((&health["ok"], &health["mode"]), (&json!(true), &json!(mode)));
            assert_eq!(health["pid"], std::process::id());
            assert_eq!((&health["os"], &health["autoApprove"]), (&json!(platform::os_id()), &json!(true)));
        }
    }

    #[tokio::test]
    async fn auto_approval_follows_the_app_the_api_and_the_workspace_file() {
        let app = App::start().await;
        let ws = app.open_workspace().await;
        let file = || read_json::<Value>(&settings_path(&ws)).unwrap().unwrap();
        let config = || read_json::<Value>(&app.dir.path().join("config/config.json")).unwrap().unwrap();
        assert_eq!((&file()["autoApprove"], &file()["updatedBy"]), (&json!(true), &json!("user")));

        // The API changes one field and keeps the rest.
        let (status, saved) = app.post("/api/settings", r#"{"autoApprove":false}"#).await;
        assert_eq!((status, &saved["autoApprove"]), (StatusCode::OK, &json!(false)));
        assert_eq!(saved["theme"], app.core.settings().theme);
        assert_eq!((&file()["autoApprove"], &file()["updatedBy"]), (&json!(false), &json!("agent")));
        assert_eq!(config()["settings"]["autoApprove"], false);
        app.wait_for("settings:updated", |s| s["autoApprove"] == false).await;
        let (_, saved) = app.post("/api/settings", r#"{"theme":"light-paper"}"#).await;
        assert_eq!(saved["autoApprove"], false, "a caller that leaves it out does not turn it on");
        let url = format!("{}/api/settings?token={}", app.bridge.base_url, app.bridge.token);
        assert_eq!(app.get(&url, None).await.json::<Value>().await.unwrap(), saved);
        for bad in ["", "[]", "{", r#"{"autoApprove":"yes"}"#, r#"{"autoApprove":null}"#] {
            assert_eq!(app.post("/api/settings", bad).await.0, StatusCode::BAD_REQUEST, "{bad}");
        }
        assert!(!app.core.settings().auto_approve);

        // The window.
        app.core.patch_settings(json!({ "autoApprove": true }), "user").await.unwrap();
        assert_eq!((&file()["autoApprove"], &file()["updatedBy"]), (&json!(true), &json!("user")));

        // `media-bridge` writes the file itself when it does not go through the app.
        app.events.lock().unwrap().clear();
        write_json(&settings_path(&ws), &json!({ "version": 1, "autoApprove": false }), 0o644).unwrap();
        app.wait_for("settings:updated", |s| s["autoApprove"] == false).await;
        assert!(!app.core.settings().auto_approve);
        assert_eq!(config()["settings"]["autoApprove"], false);
    }

    #[tokio::test]
    async fn a_workspace_brings_its_own_auto_approval() {
        let app = App::start().await;
        let careful = app.dir.path().join("careful");
        std::fs::create_dir_all(data_dir(&careful)).unwrap();
        write_json(&settings_path(&careful), &json!({ "version": 1, "autoApprove": false }), 0o644).unwrap();
        app.core.open_workspace(careful.to_str().unwrap()).await.unwrap();
        app.wait_for("settings:updated", |s| s["autoApprove"] == false).await;
        let ws = app.open_workspace().await;
        let shared: Value = read_json(&settings_path(&ws)).unwrap().unwrap();
        assert_eq!(shared["autoApprove"], false, "a new workspace starts with the current choice");
    }

    #[tokio::test]
    async fn only_headless_mode_can_be_stopped_over_http() {
        let desktop = App::start().await;
        let (status, body) = desktop.post("/api/shutdown", "").await;
        assert_eq!((status, &body["error"]), (StatusCode::CONFLICT, &json!("desktop_mode")));
        let headless = App::with_mode(Vec::new(), "headless").await;
        let (status, body) = headless.post("/api/shutdown", "").await;
        assert_eq!((status, body), (StatusCode::OK, json!({ "ok": true, "stopping": true })));
        let soon = Duration::from_secs(2);
        assert!(tokio::time::timeout(soon, headless.core.stop_requested.notified()).await.is_ok());
        let never = Duration::from_millis(100);
        assert!(tokio::time::timeout(never, desktop.core.stop_requested.notified()).await.is_err());
    }

    #[tokio::test]
    async fn health_report_covers_every_contract_check() {
        let app = App::start().await;
        app.open_workspace().await;
        let report = app.core.health_report().await;
        let ids: Vec<_> = report.checks.iter().map(|c| c.id.as_str()).collect();
        let own: &[&str] = match platform::os_id() {
            "macos" => &["iccore"],
            "linux" => &["usbmuxd", "photo_tools"],
            _ => &["photo_tools"],
        };
        let expected =
            [&["ffmpeg", "pymobiledevice3"], own, &["adb", "libmtp", "volumes", "editing_tools", "bridge"]];
        assert_eq!(ids, expected.concat());
        assert_eq!(report.overall_total as usize, ids.len());
        assert_eq!(report.required_total, if platform::os_id() == "windows" { 4 } else { 5 });
        let summary = &report.system_summary;
        assert_eq!((summary.os.as_str(), summary.mode.as_str()), (platform::os_id(), "desktop"));
        for check in &report.checks {
            assert!(
                matches!(check.id.as_str(), "editing_tools" | "photo_tools" | "adb" | "libmtp")
                    != check.required
            );
        }
        let bridge = report.checks.last().unwrap();
        assert_eq!((bridge.status.as_str(), report.system_summary.workspace_files_ready), ("ready", true));
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
    }

    /// The CLI agents use, talking to this server and sharing the workspace files.
    #[tokio::test]
    async fn media_bridge_cli_works_against_the_server() {
        let cli = FsPath::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/media-bridge");
        let Some(python) = crate::tools::find_binary("python3").filter(|_| cli.exists()) else {
            eprintln!("skipped: media-bridge is not available");
            return;
        };
        let app = App::start().await;
        let ws = app.open_workspace().await;
        let device = app.add_device().await;
        app.core.refresh_devices().await;
        let item = app.core.devices.media(&device, None).await.unwrap().remove(0);
        let selection = SelectionFile { items: vec![pick(&item, "approved")], ..Default::default() };
        app.core.save_selection(selection).await.unwrap();
        let run = |args: &'static [&'static str]| {
            let mut command = tokio::process::Command::new(&python);
            command.arg(&cli).args(args).arg("--workspace").arg(&ws).current_dir(&ws);
            async move {
                let output = command.output().await.unwrap();
                let text = String::from_utf8_lossy(&output.stdout).into_owned();
                assert!(output.status.success(), "{text}{}", String::from_utf8_lossy(&output.stderr));
                text
            }
        };
        assert!(run(&["devices"]).await.contains(&device), "listed through the app, not directly");
        run(&["pull-approved"]).await;
        app.wait_for("selection:updated", |s| !s["items"][0]["pulledLocalPath"].is_null()).await;
        assert_eq!(std::fs::metadata(data_dir(&ws).join("selected_media/IMG #1.MOV")).unwrap().len(), 1000);
        // The app accepts the copy the CLI made instead of making another one.
        assert_eq!(app.core.pull_approved(None).await.unwrap().pulled.len(), 1);
        assert_eq!(app.core.inventory().await.selected_media.item_count, 1);
    }

    /// Runs the real helper against the simulated phones in `scripts/tests/fake_iphone.py`.
    #[tokio::test]
    async fn proxies_an_iphone_end_to_end() {
        let fake = FsPath::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/tests/fake_iphone.py");
        if !fake.exists() || crate::daemon::find_python().is_none() {
            eprintln!("skipped: the simulated iPhone is not available");
            return;
        }
        let assets = tempfile::tempdir().unwrap();
        let phone = assets.path().join("phone/DCIM/100APPLE");
        std::fs::create_dir_all(&phone).unwrap();
        let bytes: Vec<u8> = (0..700_000u32).map(|i| (i % 249) as u8).collect();
        std::fs::write(phone.join("IMG_0001.MOV"), &bytes).unwrap();
        let icon = FsPath::new(env!("CARGO_MANIFEST_DIR")).join("icons/128x128.png");
        std::fs::create_dir(assets.path().join("phone/DCIM/101APPLE")).unwrap();
        std::fs::copy(icon, assets.path().join("phone/DCIM/101APPLE/IMG_0002.PNG")).unwrap();
        let extras = assets.path().join("phone/DCIM/102MIXED/Memos");
        std::fs::create_dir_all(&extras).unwrap();
        std::fs::write(extras.join("memo.wav"), wav(2)).unwrap();
        std::fs::write(extras.join("../notes.pdf"), b"%PDF").unwrap();
        std::fs::create_dir(assets.path().join("scripts")).unwrap();
        std::fs::write(
            assets.path().join("scripts/iphone_afc_helper.py"),
            format!(
                "import os, runpy\nos.environ.update(FAKE_ROOT={:?}, FAKE_DEVICES='GOOD=ready,LOCK=passcode')\n\
                 runpy.run_path({:?}, run_name='__main__')\n",
                assets.path().join("phone"),
                fake.canonicalize().unwrap(),
            ),
        )
        .unwrap();

        let app = App::with_assets(vec![assets.path().to_path_buf()]).await;
        let ws = app.open_workspace().await;
        let mut devices = Vec::new();
        for _ in 0..40 {
            devices = app.core.devices.refresh().await.0;
            devices.retain(|d| d.kind == "iphone");
            if !devices.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let state = |id: &str| devices.iter().find(|d| d.id == id).map(|d| d.status.as_str());
        assert_eq!((state("iphone:GOOD"), state("iphone:LOCK")), (Some("ready"), Some("locked")));
        assert_eq!(app.core.devices.media("iphone:LOCK", None).await.unwrap_err().status, 423);

        let item = app.core.devices.media("iphone:GOOD", Some("DCIM/100APPLE")).await.unwrap().remove(0);
        assert!(item.stream_url.starts_with(&app.bridge.base_url), "never exposes the helper itself");
        assert_eq!(item.id, crate::devices::media_id("iphone:GOOD", "DCIM/100APPLE/IMG_0001.MOV"));
        let part = app.get(&item.stream_url, Some("bytes=300000-400000")).await;
        assert_eq!(part.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(header(&part, "content-range"), "bytes 300000-400000/700000");
        assert_eq!(header(&part, "accept-ranges"), "bytes");
        assert!(part.bytes().await.unwrap() == bytes[300_000..=400_000]);
        let beyond = app.get(&item.stream_url, Some("bytes=700000-")).await;
        assert_eq!(
            (beyond.status(), header(&beyond, "content-range")),
            (StatusCode::RANGE_NOT_SATISFIABLE, "bytes */700000")
        );
        let head = app.client.head(&item.stream_url).send().await.unwrap();
        assert_eq!((head.status(), header(&head, "content-length")), (StatusCode::OK, "700000"));

        let tree = app.core.devices.folders("iphone:GOOD").await.unwrap().remove(0);
        let mixed = tree.children.iter().find(|c| c.path == "DCIM/102MIXED").unwrap();
        assert_eq!((tree.path.as_str(), tree.item_count), ("DCIM", 4));
        assert_eq!(tree.total_bytes, tree.children.iter().map(|c| c.total_bytes).sum::<u64>());
        assert_eq!((mixed.item_count, mixed.total_bytes), (2, wav(2).len() as u64 + 4));
        assert_eq!(mixed.children[0].total_bytes, wav(2).len() as u64);

        let mut extras = app.core.devices.media("iphone:GOOD", Some("DCIM/102MIXED")).await.unwrap();
        extras.sort_by(|a, b| a.kind.cmp(&b.kind));
        for (item, mime) in extras.iter().zip(["audio/wav", "application/pdf"]) {
            let part = app.get(&item.stream_url, Some("bytes=0-3")).await;
            assert_eq!((part.status(), header(&part, "content-type")), (StatusCode::PARTIAL_CONTENT, mime));
            assert_eq!(item.thumb_url, "");
            let thumb = app.get(&app.core.urls.thumb("iphone:GOOD", &item.relative_path), None).await;
            assert_eq!(thumb.status(), StatusCode::NOT_FOUND);
        }
        if crate::tools::find_binary("ffprobe").is_some() {
            let memo = app.probed("iphone:GOOD", "DCIM/102MIXED/Memos/memo.wav").await;
            assert_eq!((memo.duration_sec, memo.codec.as_deref()), (Some(2.0), Some("pcm_u8")));
        }

        let photo = app.core.devices.media("iphone:GOOD", Some("DCIM/101APPLE")).await.unwrap().remove(0);
        for _ in 0..2 {
            let thumb = app.get(&photo.thumb_url, None).await;
            assert!(thumb.status() == 200 && thumb.bytes().await.unwrap().starts_with(&[0xff, 0xd8]));
        }
        assert_eq!(app.core.devices.cache.stats().1, 1);

        let selection = SelectionFile { items: vec![pick(&item, "approved")], ..Default::default() };
        app.core.save_selection(selection).await.unwrap();
        let result = app.core.pull_approved(None).await.unwrap();
        assert_eq!((result.pulled.len(), result.total_bytes), (1, 700_000), "{result:?}");
        assert!(std::fs::read(data_dir(&ws).join("selected_media/IMG_0001.MOV")).unwrap() == bytes);
        app.core.shutdown().await;
    }

    /// End to end with the real ffmpeg, ffprobe and sips; skipped where they are missing.
    #[tokio::test]
    async fn renders_thumbnails_and_metadata_with_real_tools() {
        if crate::tools::find_binary("ffmpeg").is_none() {
            eprintln!("skipped: ffmpeg is not installed");
            return;
        }
        let app = App::start().await;
        let folder = app.dir.path().join("card");
        std::fs::create_dir(&folder).unwrap();
        let make = |args: &[&str], name: &str| {
            let output = std::process::Command::new(crate::tools::find_binary("ffmpeg").unwrap())
                .args(["-v", "error", "-f", "lavfi", "-i"])
                .args(args)
                .arg(folder.join(name))
                .output()
                .unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        };
        make(&["testsrc=size=360x640:rate=30:duration=2", "-pix_fmt", "yuv420p"], "clip.mp4");
        make(&["testsrc=size=900x600:rate=1:duration=1", "-frames:v", "1"], "photo.png");
        make(&["sine=duration=3", "-c:a", "aac"], "song.m4a");
        std::fs::write(folder.join("notes.txt"), b"not media").unwrap();
        let device = app.core.devices.volumes.add_local_folder(FsPath::new(&folder)).await.unwrap().id;

        // A slow device answers without durations first, then announces them.
        let slow = app.core.devices.prober.hold().await;
        let early = app.core.devices.media(&device, None).await.unwrap();
        assert!(early.iter().all(|item| item.duration_sec.is_none()));
        drop(slow);
        app.wait_for("media:updated", |payload| payload["deviceId"] == device.as_str()).await;

        let items = app.core.devices.media(&device, None).await.unwrap();
        let clip = items.iter().find(|i| i.kind == "video").unwrap();
        assert_eq!((clip.width, clip.height, clip.fps), (Some(360), Some(640), Some(30.0)));
        assert_eq!((clip.duration_sec, clip.orientation.as_deref()), (Some(2.0), Some("vertical")));
        let song = app.probed(&device, "song.m4a").await;
        assert_eq!((song.kind.as_str(), song.codec.as_deref()), ("audio", Some("aac")));
        assert!((song.duration_sec.unwrap() - 3.0).abs() < 0.1, "{:?}", song.duration_sec);
        assert_eq!((song.width, song.orientation, song.is_4k), (None, None, None));
        let notes = items.iter().find(|i| i.kind == "other").unwrap();
        let modified = notes.modified_at.as_deref().unwrap();
        let key = format!("{device}|notes.txt|{}|{modified}", notes.size_bytes);
        assert_eq!(app.core.devices.prober.cached(&key), None, "never handed to ffprobe");
        for item in items.iter().filter(|i| matches!(i.kind.as_str(), "photo" | "video")) {
            let response = app.get(&item.thumb_url, None).await;
            assert_eq!(response.status(), 200, "{}", item.filename);
            assert_eq!(header(&response, "content-type"), "image/jpeg");
            assert!(response.bytes().await.unwrap().starts_with(&[0xff, 0xd8]));
        }
        assert_eq!(app.core.devices.cache.stats().1, 2);
        // Only some photo tools need the scratch folder, so it may never have been created.
        let scratch = std::fs::read_dir(app.dir.path().join("cache/scratch"));
        assert_eq!(scratch.map_or(0, Iterator::count), 0);
    }
}
