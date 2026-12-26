//! Mosaic's native backend: read-only device access, the loopback media server, the
//! workspace shared with agents, and storage cleanup.

mod cache;
mod daemon;
mod devices;
mod health;
mod http_server;
mod models;
mod preview;
mod probe;
mod pull;
mod range;
mod state;
mod storage;
mod thumbs;
mod tools;
mod urls;
mod workspace;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tauri::{AppHandle, Emitter, Manager, RunEvent};
use tauri_plugin_opener::OpenerExt;

use models::*;
use state::{AppCore, Paths};

type Core<'a> = tauri::State<'a, Arc<AppCore>>;
type CommandResult<T> = Result<T, String>;

#[tauri::command]
async fn get_bridge_info(core: Core<'_>) -> CommandResult<BridgeInfo> {
    core.urls.bridge().cloned().ok_or_else(|| "The local media bridge is not running.".into())
}

#[tauri::command]
async fn get_settings(core: Core<'_>) -> CommandResult<AppSettings> {
    Ok(core.settings())
}

#[tauri::command]
async fn update_settings(core: Core<'_>, settings: AppSettings) -> CommandResult<AppSettings> {
    Ok(core.update_settings(settings).await)
}

#[tauri::command]
async fn list_recent_workspaces(core: Core<'_>) -> CommandResult<Vec<WorkspaceSummary>> {
    Ok(core.recent_workspaces().await)
}

#[tauri::command]
async fn open_or_create_workspace(core: Core<'_>, path: String) -> CommandResult<WorkspaceInfo> {
    core.open_workspace(&path).await
}

#[tauri::command]
async fn get_active_workspace(core: Core<'_>) -> CommandResult<Option<WorkspaceInfo>> {
    Ok(core.workspace().map(|root| workspace::info(&root)))
}

#[tauri::command]
async fn list_devices(core: Core<'_>) -> CommandResult<Vec<DeviceInfo>> {
    Ok(core.devices.list().await)
}

#[tauri::command]
async fn add_local_folder_device(core: Core<'_>, path: String) -> CommandResult<DeviceInfo> {
    let device = core.devices.volumes.add_local_folder(Path::new(&path)).await.map_err(|e| e.to_string())?;
    core.refresh_devices().await;
    Ok(device)
}

#[tauri::command]
async fn list_device_media(
    core: Core<'_>,
    device_id: String,
    folder_path: Option<String>,
) -> CommandResult<Vec<MediaItem>> {
    core.devices.media(&device_id, folder_path.as_deref()).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn list_device_folders(core: Core<'_>, device_id: String) -> CommandResult<Vec<FolderNode>> {
    core.devices.folders(&device_id).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn get_selection(core: Core<'_>) -> CommandResult<SelectionFile> {
    core.selection().await
}

#[tauri::command]
async fn save_selection(core: Core<'_>, selection: SelectionFile) -> CommandResult<SelectionFile> {
    core.save_selection(selection).await
}

#[tauri::command]
async fn get_agent_status(core: Core<'_>) -> CommandResult<StatusFile> {
    core.status().await
}

#[tauri::command]
async fn pull_approved_media(core: Core<'_>, media_ids: Option<Vec<String>>) -> CommandResult<PullResult> {
    core.pull_approved(media_ids).await
}

#[tauri::command]
async fn list_outputs(core: Core<'_>) -> CommandResult<Vec<OutputFile>> {
    Ok(core.outputs().await)
}

#[tauri::command]
async fn get_storage_inventory(core: Core<'_>) -> CommandResult<StorageInventory> {
    Ok(core.inventory().await)
}

#[tauri::command]
async fn clear_storage_bucket(core: Core<'_>, bucket: String) -> CommandResult<StorageInventory> {
    core.clear_storage(&bucket).await
}

#[tauri::command]
async fn delete_storage_entry(
    core: Core<'_>,
    bucket: String,
    relative_path: String,
) -> CommandResult<StorageInventory> {
    core.delete_storage_entry(&bucket, relative_path).await
}

#[tauri::command]
async fn run_health_check(core: Core<'_>) -> CommandResult<HealthReport> {
    Ok(core.health_report().await)
}

/// Accepts an absolute path, or one relative to the open workspace.
#[tauri::command]
async fn reveal_in_finder(app: AppHandle, core: Core<'_>, path: String) -> CommandResult<()> {
    let path = core.workspace().unwrap_or_default().join(path);
    if !path.is_absolute() || !path.exists() {
        return Err("That file is not on this Mac.".into());
    }
    app.opener().reveal_item_in_dir(path).map_err(|e| e.to_string())
}

/// Folders that may hold `scripts/`, `templates/` and `helpers/`: the repository while
/// developing, the app bundle once packaged.
fn asset_roots(app: &AppHandle) -> Vec<PathBuf> {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).parent().map(Path::to_path_buf);
    let bundle = app.path().resource_dir().ok();
    let roots = if cfg!(debug_assertions) { [repository, bundle] } else { [bundle, repository] };
    roots.into_iter().flatten().collect()
}

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let handle = app.handle().clone();
    let identifier = &app.config().identifier;
    let missing = |what: &str| format!("macOS did not report a {what} folder");
    let paths = Paths {
        config_file: dirs::config_dir()
            .ok_or_else(|| missing("settings"))?
            .join(identifier)
            .join("config.json"),
        cache_dir: dirs::cache_dir().ok_or_else(|| missing("cache"))?.join(identifier),
        volumes_root: "/Volumes".into(),
        assets: asset_roots(&handle),
    };
    let events = handle.clone();
    let core = AppCore::new(
        paths,
        Arc::new(move |event, payload| {
            if let Err(error) = events.emit(event, payload) {
                eprintln!("mosaic: could not emit {event}: {error}");
            }
        }),
    )?;
    tauri::async_runtime::block_on(async {
        http_server::start(&core).await?;
        // Continue where the user left off, but never recreate a folder they removed.
        let last = core.config().recent_workspaces.first().map(|w| w.path.clone());
        if let Some(path) = last.filter(|path| Path::new(path).is_dir()) {
            if let Err(error) = core.open_workspace(&path).await {
                eprintln!("mosaic: {error}");
            }
        }
        Ok::<_, std::io::Error>(())
    })?;
    tauri::async_runtime::spawn(core.clone().poll_devices());
    app.manage(core);
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(setup)
        .invoke_handler(tauri::generate_handler![
            get_bridge_info,
            get_settings,
            update_settings,
            list_recent_workspaces,
            open_or_create_workspace,
            get_active_workspace,
            list_devices,
            add_local_folder_device,
            list_device_media,
            list_device_folders,
            get_selection,
            save_selection,
            get_agent_status,
            pull_approved_media,
            list_outputs,
            get_storage_inventory,
            clear_storage_bucket,
            delete_storage_entry,
            run_health_check,
            reveal_in_finder,
        ])
        .build(tauri::generate_context!())
        .expect("Mosaic could not start")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                if let Some(core) = app.try_state::<Arc<AppCore>>() {
                    tauri::async_runtime::block_on(core.shutdown());
                }
            }
        });
}
