use anyhow::{anyhow, bail, Result};
use futures_lite::StreamExt;
use iroh::{Endpoint, EndpointId};
use iroh_blobs::api::downloader::{DownloadProgressItem, Shuffled};
use iroh_blobs::api::Store;
use iroh_blobs::{Hash, HashAndFormat};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

#[derive(Debug, Clone, Deserialize)]
pub struct DownloadRequest {
    pub hash: String,
    pub path: String,
    pub size: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "state", content = "error")]
pub enum DownloadStatus {
    Downloading,
    Completed,
    Failed(String),
    Cancelled,
}

#[derive(Debug, Clone, Serialize)]
pub struct DownloadItem {
    pub id: u64,
    pub node_id: EndpointId,
    pub path: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub status: DownloadStatus,
}

#[derive(Debug, Clone)]
pub struct DownloadManager {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    store: Store,
    endpoint: Endpoint,
    downloads_folder: Mutex<PathBuf>,
    events_tx: mpsc::UnboundedSender<DownloadItem>,
    next_id: AtomicU64,
    items: Mutex<HashMap<u64, DownloadItem>>,
    tasks: Mutex<HashMap<u64, AbortHandle>>,
}

impl DownloadManager {
    pub fn new(
        store: Store,
        endpoint: Endpoint,
        downloads_folder: PathBuf,
        events_tx: mpsc::UnboundedSender<DownloadItem>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                store,
                endpoint,
                downloads_folder: Mutex::new(downloads_folder),
                events_tx,
                next_id: AtomicU64::new(1),
                items: Mutex::new(HashMap::new()),
                tasks: Mutex::new(HashMap::new()),
            }),
        }
    }

    pub fn set_downloads_folder(&self, dir: PathBuf) {
        *self.inner.downloads_folder.lock().unwrap() = dir;
    }

    pub fn list(&self) -> Vec<DownloadItem> {
        let mut list: Vec<DownloadItem> = self.inner.items.lock().unwrap().values().cloned().collect();
        list.sort_by_key(|item| item.id);
        list
    }

    pub fn enqueue(
        &self,
        node_id: EndpointId,
        requests: Vec<DownloadRequest>,
    ) -> Result<Vec<DownloadItem>> {
        let mut validated = Vec::with_capacity(requests.len());
        for req in requests {
            let hash = Hash::from_str(&req.hash)
                .map_err(|e| anyhow!("Invalid hash '{}': {e}", req.hash))?;
            let rel_path = sanitize_rel_path(&req.path)?;
            validated.push((hash, rel_path, req.path, req.size));
        }

        let base_dir = self.inner.downloads_folder.lock().unwrap().clone();
        let mut created = Vec::with_capacity(validated.len());

        for (hash, rel_path, display_path, size) in validated {
            let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
            let dest = base_dir.join(rel_path);
            let item = DownloadItem {
                id,
                node_id,
                path: display_path,
                downloaded_bytes: 0,
                total_bytes: size,
                status: DownloadStatus::Downloading,
            };

            self.inner.items.lock().unwrap().insert(id, item.clone());
            let _ = self.inner.events_tx.send(item.clone());
            created.push(item);

            let inner = Arc::clone(&self.inner);
            let handle = tokio::spawn(async move {
                run_download(Arc::clone(&inner), id, node_id, hash, dest).await;
                inner.tasks.lock().unwrap().remove(&id);
            });
            self.inner
                .tasks
                .lock()
                .unwrap()
                .insert(id, handle.abort_handle());
        }

        Ok(created)
    }

    pub fn cancel(&self, id: u64) -> Result<()> {
        if let Some(handle) = self.inner.tasks.lock().unwrap().remove(&id) {
            handle.abort();
        }
        let mut items = self.inner.items.lock().unwrap();
        let item = items
            .get_mut(&id)
            .ok_or_else(|| anyhow!("Download {id} not found"))?;
        if item.status == DownloadStatus::Downloading {
            item.status = DownloadStatus::Cancelled;
            let _ = self.inner.events_tx.send(item.clone());
        }
        Ok(())
    }
}

async fn run_download(
    inner: Arc<Inner>,
    id: u64,
    node_id: EndpointId,
    hash: Hash,
    dest: PathBuf,
) {
    match fetch_and_export(&inner, id, node_id, hash, &dest).await {
        Ok(exported_bytes) => {
            update_item(&inner, id, |item| {
                item.downloaded_bytes = exported_bytes;
                if item.total_bytes.is_none() {
                    item.total_bytes = Some(exported_bytes);
                }
                item.status = DownloadStatus::Completed;
            });
        }
        Err(err) => {
            update_item(&inner, id, |item| {
                item.status = DownloadStatus::Failed(err.to_string());
            });
        }
    }
}

async fn fetch_and_export(
    inner: &Inner,
    id: u64,
    node_id: EndpointId,
    hash: Hash,
    dest: &Path,
) -> Result<u64> {
    let mut stream = inner
        .store
        .downloader(&inner.endpoint)
        .download(HashAndFormat::raw(hash), Shuffled::new(vec![node_id]))
        .stream()
        .await?;

    while let Some(ev) = stream.next().await {
        match ev {
            DownloadProgressItem::Progress(bytes) => {
                update_item(inner, id, |item| {
                    item.downloaded_bytes = bytes;
                });
            }
            DownloadProgressItem::Error(err) => return Err(err.into()),
            DownloadProgressItem::DownloadError => bail!("Download failed"),
            _ => {}
        }
    }

    if let Some(parent) = dest.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let exported = inner.store.blobs().export(hash, dest).await?;
    Ok(exported)
}

fn update_item(inner: &Inner, id: u64, f: impl FnOnce(&mut DownloadItem)) {
    let mut items = inner.items.lock().unwrap();
    if let Some(item) = items.get_mut(&id) {
        f(item);
        let _ = inner.events_tx.send(item.clone());
    }
}

pub(crate) fn sanitize_rel_path(raw: &str) -> Result<PathBuf> {
    let mut clean = PathBuf::new();
    for comp in Path::new(raw).components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!("Invalid download path: '{raw}'");
            }
        }
    }
    if clean.as_os_str().is_empty() {
        bail!("Download path cannot be empty");
    }
    Ok(clean)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroh::{address_lookup::MemoryLookup, endpoint::presets, protocol::Router};
    use iroh_blobs::{store::mem::MemStore, BlobsProtocol};
    use tempfile::tempdir;

    async fn spawn_blobs_peer(
        lookup: &MemoryLookup,
    ) -> Result<(Router, MemStore, iroh::EndpointAddr)> {
        let endpoint = Endpoint::builder(presets::Minimal)
            .address_lookup(lookup.clone())
            .bind()
            .await?;
        let store = MemStore::new();
        let blobs = BlobsProtocol::new(&store, None);
        let router = Router::builder(endpoint)
            .accept(iroh_blobs::ALPN, blobs)
            .spawn();
        let addr = router.endpoint().addr();
        lookup.add_endpoint_info(addr.clone());
        Ok((router, store, addr))
    }

    #[test]
    fn sanitize_rel_path_rejects_traversal_and_absolute_paths() {
        assert_eq!(
            sanitize_rel_path("docs/nested/note.txt").unwrap(),
            PathBuf::from("docs").join("nested").join("note.txt")
        );
        assert!(sanitize_rel_path("../secret.txt").is_err());
        assert!(sanitize_rel_path("docs/../../escape").is_err());
        assert!(sanitize_rel_path("/etc/passwd").is_err());
        assert!(sanitize_rel_path("").is_err());
    }

    #[tokio::test]
    async fn p2p_download_and_export_nested_file() -> Result<()> {
        let lookup = MemoryLookup::new();
        let (sender_router, sender_store, sender_addr) = spawn_blobs_peer(&lookup).await?;
        let (receiver_router, receiver_store, _receiver_addr) = spawn_blobs_peer(&lookup).await?;

        let payload = b"hello from hermes download test";
        let tag = sender_store.blobs().add_slice(payload).with_tag().await?;

        let dl_dir = tempdir()?;
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mgr = DownloadManager::new(
            receiver_store.into(),
            receiver_router.endpoint().clone(),
            dl_dir.path().to_path_buf(),
            tx,
        );

        let created = mgr.enqueue(
            sender_addr.id,
            vec![DownloadRequest {
                hash: tag.hash.to_string(),
                path: "docs/nested/hello.txt".to_string(),
                size: Some(payload.len() as u64),
            }],
        )?;
        assert_eq!(created.len(), 1);
        let id = created[0].id;

        let final_item = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while let Some(ev) = rx.recv().await {
                if ev.id == id
                    && matches!(ev.status, DownloadStatus::Completed | DownloadStatus::Failed(_))
                {
                    return ev;
                }
            }
            panic!("event channel closed unexpectedly");
        })
        .await?;

        assert_eq!(final_item.status, DownloadStatus::Completed);
        assert_eq!(final_item.downloaded_bytes, payload.len() as u64);

        let exported_bytes = std::fs::read(dl_dir.path().join("docs/nested/hello.txt"))?;
        assert_eq!(exported_bytes, payload);

        sender_router.shutdown().await?;
        receiver_router.shutdown().await?;
        Ok(())
    }

    #[tokio::test]
    async fn cancel_marks_active_download_cancelled() -> Result<()> {
        let lookup = MemoryLookup::new();
        let (router, store, _addr) = spawn_blobs_peer(&lookup).await?;
        let dl_dir = tempdir()?;
        let (tx, _rx) = mpsc::unbounded_channel();
        let mgr = DownloadManager::new(
            store.into(),
            router.endpoint().clone(),
            dl_dir.path().to_path_buf(),
            tx,
        );

        // Non-existent remote peer keeps the task pending so cancel catches it in Downloading state.
        let unreachable_id = iroh::SecretKey::from_bytes(&[7u8; 32]).public();
        let created = mgr.enqueue(
            unreachable_id,
            vec![DownloadRequest {
                hash: Hash::EMPTY.to_string(),
                path: "pending.bin".to_string(),
                size: Some(10),
            }],
        )?;
        let id = created[0].id;
        mgr.cancel(id)?;

        let list = mgr.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].status, DownloadStatus::Cancelled);

        router.shutdown().await?;
        Ok(())
    }
}