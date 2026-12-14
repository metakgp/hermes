mod config;
mod download;
mod global;
mod network;
mod state;
mod utils;
use iroh::EndpointId;
use network::protocol::{client::list_remote_files, TreeNode};
use std::{path::PathBuf, str::FromStr, sync::Arc};
use tokio::sync::Mutex;
use tracing::{debug, error, info, instrument, trace, warn};

use crate::download::{DownloadItem, DownloadManager, DownloadRequest};
use crate::state::{AppState, AppStateWrapper, PeerSerializable};
use anyhow::Result;
use tauri::Manager;

#[instrument(skip(state), ret, err)]
#[tauri::command]
async fn add_path(path: String, state: tauri::State<'_, AppStateWrapper>) -> Result<(), String> {
    let state = state.0.lock().await;
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        return Err("Path must be absolute".to_string());
    }
    if !path.exists() {
        return Err("Path does not exist".to_string());
    }
    state
        .file_protocol
        .clone()
        .ok_or("File protocol not initialized")?
        .import(path)
        .await
        .map_err(|err| err.to_string())?;
    Ok(())
}

#[instrument(skip(state), ret, err)]
#[tauri::command]
async fn get_uploaded_files_tree(
    state: tauri::State<'_, AppStateWrapper>,
) -> Result<Vec<network::protocol::TreeNode>, String> {
    let state = state.0.lock().await;
    let file_protocol = state
        .file_protocol
        .as_ref()
        .ok_or("File protocol not initialized")?;

    file_protocol
        .get_files_tree(None)
        .await
        .map_err(|e| format!("Failed to get files tree: {}", e))
}

#[instrument(skip(state), ret, err)]
#[tauri::command]
async fn ping_peer(
    peer_id: String,
    state: tauri::State<'_, AppStateWrapper>,
) -> Result<(), String> {
    let state = state.0.lock().await;
    if state.router.is_none() {
        return Err("Endpoint not initialized".to_string());
    }
    let endpoint = state.router.clone().unwrap().endpoint().clone();
    let node_id =
        EndpointId::from_str(peer_id.as_str()).map_err(|_| "Invalid node ID".to_string())?;
    let node_addr = state.get_node_addr(node_id).await.map_err(|err| err.to_string())?;
    crate::network::protocol::client::ping_peer(&endpoint, node_addr)
        .await
        .map_err(|err| err.to_string())
}

#[instrument(skip(state, app), ret, err)]
#[tauri::command]
async fn set_username(
    username: String,
    state: tauri::State<'_, AppStateWrapper>,
    app: tauri::AppHandle,
) -> Result<(), String> {
    let mut state = state.0.lock().await;
    state
        .start_with_username(app, username.clone())
        .await
        .map_err(|err| err.to_string())?;
    state.config.username = Some(username);
    state.save_config().map_err(|err| err.to_string())?;
    Ok(())
}

#[instrument(skip_all, ret, err)]
#[tauri::command]
async fn get_username(state: tauri::State<'_, AppStateWrapper>) -> Result<String, String> {
    let state = state.0.lock().await;
    state
        .get_username()
        .ok_or_else(|| "Username not set".to_string())
}

#[instrument(skip_all, ret, err)]
#[tauri::command]
async fn get_downloads_folder(state: tauri::State<'_, AppStateWrapper>) -> Result<String, String> {
    let state = state.0.lock().await;
    Ok(state.config.downloads_folder.to_string_lossy().into_owned())
}

#[instrument(skip(state), ret, err)]
#[tauri::command]
async fn set_downloads_folder(
    path: String,
    state: tauri::State<'_, AppStateWrapper>,
) -> Result<String, String> {
    let dir = PathBuf::from(&path);
    if !dir.is_absolute() {
        return Err("Path must be absolute".to_string());
    }
    if !dir.is_dir() {
        return Err("Path must be an existing directory".to_string());
    }
    let mut state = state.0.lock().await;
    state.config.downloads_folder = dir.clone();
    if let Some(dl) = &state.download_manager {
        dl.set_downloads_folder(dir);
    }
    state.save_config().map_err(|err| err.to_string())?;
    Ok(path)
}

#[instrument(skip_all, ret, err)]
#[tauri::command]
async fn get_config_path(state: tauri::State<'_, AppStateWrapper>) -> Result<String, String> {
    let state = state.0.lock().await;
    Ok(state.config_path.to_string_lossy().into_owned())
}

#[instrument(skip(state), ret, err)]
#[tauri::command]
async fn download_files(
    node_id: EndpointId,
    items: Vec<DownloadRequest>,
    state: tauri::State<'_, AppStateWrapper>,
) -> Result<Vec<DownloadItem>, String> {
    let state = state.0.lock().await;
    let dl = state
        .download_manager
        .as_ref()
        .ok_or("Download manager not initialized")?;
    dl.enqueue(node_id, items).map_err(|err| err.to_string())
}

#[instrument(skip_all, ret, err)]
#[tauri::command]
async fn get_downloads(
    state: tauri::State<'_, AppStateWrapper>,
) -> Result<Vec<DownloadItem>, String> {
    let state = state.0.lock().await;
    Ok(state
        .download_manager
        .as_ref()
        .map(DownloadManager::list)
        .unwrap_or_default())
}

#[instrument(skip(state), ret, err)]
#[tauri::command]
async fn cancel_download(
    id: u64,
    state: tauri::State<'_, AppStateWrapper>,
) -> Result<(), String> {
    let state = state.0.lock().await;
    let dl = state
        .download_manager
        .as_ref()
        .ok_or("Download manager not initialized")?;
    dl.cancel(id).map_err(|err| err.to_string())
}

#[instrument(skip(state), ret, err)]
#[tauri::command]
async fn get_remote_files(
    state: tauri::State<'_, AppStateWrapper>,
    node_id: EndpointId,
) -> Result<Vec<TreeNode>, String> {
    let state = state.0.lock().await;
    let endpoint = state
        .router
        .clone()
        .ok_or("Endpoint not initialized")?
        .endpoint()
        .clone();
    let node_addr = state.get_node_addr(node_id).await.map_err(|err| err.to_string())?;
    list_remote_files(&endpoint, node_addr, None)
        .await
        .map_err(|err| err.to_string())
}

#[instrument(skip_all, ret, err)]
#[tauri::command]
async fn clear_files(state: tauri::State<'_, AppStateWrapper>) -> Result<(), String> {
    let mut state = state.0.lock().await;
    state
        .file_protocol
        .as_mut()
        .ok_or("File protocol not initialized")?
        .clear_all_files()
        .await
        .map_err(|err| err.to_string())?;
    Ok(())
}

#[instrument(skip_all, ret, err)]
#[tauri::command]
async fn remove_files(
    state: tauri::State<'_, AppStateWrapper>,
    node_hashes: Vec<String>
) -> Result<(), String> {
    let mut state = state.0.lock().await;

    let file_protocol = state.file_protocol.as_mut().ok_or("No file protocol found")?;

    file_protocol
        .remove_by_hashes(&node_hashes)
        .await
        .map_err(|e| e.to_string())?;

    Ok(())
}

#[instrument(skip_all, ret, err)]
#[tauri::command]
async fn get_peers(
    state: tauri::State<'_, AppStateWrapper>,
    app: tauri::AppHandle,
) -> Result<Vec<PeerSerializable>, String> {
    let mut state = state.0.lock().await;
    state.get_peers(app).await.map_err(|err| err.to_string())
}

#[tauri::command]
fn log(level: String, message: String, context: Option<serde_json::Value>) {
    match level.as_str() {
        "error" => error!(message, ?context),
        "warn" => warn!(message, ?context),
        "info" => info!(message, ?context),
        "debug" => debug!(message, ?context),
        "trace" => trace!(message, ?context),
        _ => info!(message, ?context),
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            #[cfg(debug_assertions)] // only include this code on debug builds
            {
                let window = app.get_webview_window("main").unwrap();
                window.open_devtools();
            }
            let app_state = AppState::new().expect("Failed to create AppState");
            let saved_username = app_state.config.username.clone();
            app.manage(AppStateWrapper(Arc::new(Mutex::new(app_state))));
            if let Some(username) = saved_username {
                let app_handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let state = app_handle.state::<AppStateWrapper>();
                    let mut state = state.0.lock().await;
                    if let Err(err) = state.start_with_username(app_handle.clone(), username).await
                    {
                        error!("Failed to auto-start with saved username: {err}");
                    }
                });
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            set_username,
            get_username,
            get_downloads_folder,
            set_downloads_folder,
            get_config_path,
            add_path,
            clear_files,
            get_peers,
            log,
            ping_peer,
            get_uploaded_files_tree,
            get_remote_files,
            remove_files,
            download_files,
            get_downloads,
            cancel_download
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}