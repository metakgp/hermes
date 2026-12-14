use anyhow::{Context, Result};
use iroh::endpoint::presets;
use iroh::protocol::Router;
use iroh::{Endpoint, EndpointAddr, EndpointId};
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{AppHandle, Emitter};
use tokio::sync::Mutex;

use crate::config::{default_config_path, AppConfig};
use crate::download::DownloadManager;
use crate::network::discovery::run_discovery;
use crate::network::protocol::FileProtocol;
use crate::network::protocol::ALPN;
use iroh_blobs::store::fs::FsStore;
use iroh_blobs::BlobsProtocol;
use iroh_mdns_address_lookup::MdnsAddressLookup;

#[derive(Debug)]
pub struct AppState {
    pub router: Option<iroh::protocol::Router>,
    pub mdns: Option<MdnsAddressLookup>,
    pub config: AppConfig,
    pub config_path: PathBuf,
    username: Option<String>,
    discovery_task: Option<tokio::task::JoinHandle<()>>,
    pub file_protocol: Option<FileProtocol>,
    pub download_manager: Option<DownloadManager>,
    pub peers: Arc<Mutex<Vec<Peer>>>,
}

pub struct AppStateWrapper(pub Arc<Mutex<AppState>>);

impl AppState {
    pub fn new() -> Result<Self> {
        let config_path = default_config_path();
        let config = AppConfig::load_from(&config_path);
        if !config_path.exists() {
            let _ = config.save_to(&config_path);
        }
        Ok(Self {
            peers: Arc::new(Mutex::new(Vec::new())),
            router: None,
            mdns: None,
            config,
            config_path,
            username: None,
            discovery_task: None,
            file_protocol: None,
            download_manager: None,
        })
    }

    pub fn save_config(&self) -> Result<()> {
        self.config.save_to(&self.config_path)
    }

    pub async fn start_with_username(&mut self, app: AppHandle, username: String) -> Result<()> {
        if self.router.is_none() {
            self.spawn_endpoint(app.clone()).await?;
        }
        self.update_username(username)?;
        self.start_discovery(app);
        Ok(())
    }

    pub async fn spawn_endpoint(&mut self, app: AppHandle) -> Result<()> {
        if self.router.is_some() {
            return Ok(());
        }
        let blobs_data_dir = crate::global::APP_DATA_DIR.join("blobs");
        let endpoint = Endpoint::builder(presets::Minimal).bind().await?;
        let mdns = MdnsAddressLookup::builder().build(endpoint.id())?;
        let stream = mdns.subscribe().await;
        endpoint
            .address_lookup()
            .context("Address lookup not initialized")?
            .add(mdns.clone());
        let fs_store = FsStore::load(&blobs_data_dir).await?;
        let blobs = BlobsProtocol::new(&fs_store, None);
        let store: iroh_blobs::api::Store = fs_store.into();

        // TODO Recover uploaded_files from previous session
        let proto = FileProtocol::new(store.clone());
        let (dl_tx, mut dl_rx) = tokio::sync::mpsc::unbounded_channel();
        let download_manager = DownloadManager::new(
            store,
            endpoint.clone(),
            self.config.downloads_folder.clone(),
            dl_tx,
        );
        let dl_app = app.clone();
        tokio::spawn(async move {
            while let Some(item) = dl_rx.recv().await {
                let _ = dl_app.emit("download::updated", item);
            }
        });

        let router = Router::builder(endpoint.clone())
            .accept(iroh_blobs::ALPN, blobs.clone())
            .accept(ALPN, proto.clone())
            .spawn();

        let peers = Arc::clone(&self.peers);
        self.router = Some(router);
        self.mdns = Some(mdns);
        self.file_protocol = Some(proto.clone());
        self.download_manager = Some(download_manager);
        self.discovery_task = Some(tokio::spawn(async move {
            run_discovery(app, peers, stream).await;
        }));
        Ok(())
    }

    pub fn update_username(&mut self, username: String) -> Result<()> {
        match &mut self.router {
            Some(router) => {
                router
                    .endpoint()
                    .set_user_data_for_address_lookup(Some(username.clone().try_into()?));
                self.username = Some(username);
                Ok(())
            }
            None => {
                println!("No endpoint");
                Err(anyhow::anyhow!("No endpoint"))
            }
        }
    }

    pub fn get_username(&self) -> Option<String> {
        self.username.clone().or_else(|| self.config.username.clone())
    }

    pub async fn get_peers(&mut self, app: AppHandle) -> Result<Vec<PeerSerializable>> {
        if self.discovery_task.is_none() {
            self.start_discovery(app);
        }
        Ok(self
            .peers
            .lock()
            .await
            .clone()
            .iter()
            .map(|p| p.clone().into())
            .collect())
    }
    pub fn start_discovery(&mut self, app: AppHandle) {
        if let Some(guard) = &self.discovery_task {
            if !guard.is_finished() {
                // Already running
                return;
            }
        }

        let Some(mdns) = self.mdns.clone() else {
            return;
        };
        let peers = Arc::clone(&self.peers);
        self.discovery_task = Some(tokio::spawn(async move {
            let stream = mdns.subscribe().await;
            run_discovery(app, peers, stream).await;
        }));
    }

    pub async fn get_node_addr(&self, node_id: EndpointId) -> Result<EndpointAddr> {
        self.peers
            .lock()
            .await
            .iter()
            .find_map(|peer| {
                if peer.node_addr.id == node_id {
                    Some(peer.node_addr.clone())
                } else {
                    None
                }
            })
            .context("Peer not found")
    }
}

#[derive(Clone, Debug)]
pub struct Peer {
    pub username: String,
    pub node_addr: EndpointAddr,
}

#[derive(Clone, serde::Serialize, Debug)]
pub struct PeerSerializable {
    pub username: String,
    pub node_id: EndpointId,
}

impl From<Peer> for PeerSerializable {
    fn from(peer: Peer) -> Self {
        Self {
            username: peer.username,
            node_id: peer.node_addr.id,
        }
    }
}