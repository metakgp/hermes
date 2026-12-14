use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use futures_lite::StreamExt;
use iroh::endpoint::{Connection, RecvStream, SendStream};
use iroh::protocol::{AcceptError, ProtocolHandler};
use iroh::EndpointAddr;
use iroh_blobs::api::blobs::{AddPathOptions, BlobStatus, ImportMode};
use iroh_blobs::api::{Store, Tag};
use iroh_blobs::format::collection::Collection;
use iroh_blobs::{BlobFormat, Hash};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tauri::AppHandle;
use tracing::{info, trace};
pub const ALPN: &[u8] = b"hermes/file-protocol/0";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TreeNode {
    id: String,
    name: String,
    hash: String,
    path: String,
    size: Option<u64>,
    modified: Option<DateTime<Utc>>,
    children: Option<Vec<TreeNode>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ProtocolRequestCommand {
    Ping,
    ListFileRequest { filter: Option<FileFilter> },
    Quit,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ProtocolResponseCommand {
    ListFileResponse { files: Vec<TreeNode> },
    Pong,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileFilter {
    pub name: Option<String>,
    /// (min_size, max_size)
    pub size_range: Option<(u64, u64)>,
    pub is_dir: Option<bool>,
    pub depth: Option<usize>,
}

#[derive(Serialize, Deserialize)]
pub struct VersionMessage<T> {
    version: u16,
    data: T,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProtocolVersion {
    supported_versions: Vec<u16>,
    current_version: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProgressMessage {
    pub file_name: String,
    pub bytes_uploaded: u64,
    pub total_bytes: u64,
    pub percentage: f32,
}

const CURRENT_PROTOCOL_VERSION: u16 = 1;
const SUPPORTED_VERSIONS: [u16; 1] = [CURRENT_PROTOCOL_VERSION];

#[derive(Debug, Clone)]
pub struct FileProtocol {
    store: Store,
    app_handle: AppHandle,
}

impl ProtocolHandler for FileProtocol {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        self.handle_connection(connection)
            .await
            .map_err(|e| std::io::Error::other(e).into())
    }
}

impl FileProtocol {
    pub fn new(store: Store, app: AppHandle) -> Self {
        Self {
            store,
            app_handle: app,
        }
    }

    async fn handle_connection(&self, connection: Connection) -> Result<()> {
        let node_id = connection.remote_id();
        trace!("accepted connection from {node_id}");
        let (mut send, mut recv) = connection.accept_bi().await?;

        // Could be used to handle different protocol versions in the future
        let _negotiated_version =
            negotiate_version(&mut send, &mut recv, ConnectionRole::Listener).await?;

        loop {
            let command: ProtocolRequestCommand = recv_msg(&mut recv).await?;
            match command {
                ProtocolRequestCommand::Ping => {
                    info!("Received ping, sending pong.");
                    let response = ProtocolResponseCommand::Pong;
                    send_msg(&mut send, &response).await?;
                }
                ProtocolRequestCommand::ListFileRequest { filter } => {
                    let files = if let Some(filter) = filter {
                        let uploaded_files = self.get_files_tree(filter.depth).await?;
                        // TODO implement filtering logic
                        uploaded_files
                    } else {
                        self.get_files_tree(None).await?
                    };
                    let response = ProtocolResponseCommand::ListFileResponse { files };
                    send_msg(&mut send, &response).await?;
                }
                ProtocolRequestCommand::Quit => {
                    trace!("Received quit command, closing connection.");
                    break;
                }
            }
        }

        Ok(())
    }

    pub async fn get_files_tree(&self, depth: Option<usize>) -> Result<Vec<TreeNode>> {
        let mut res = Vec::new();

        let mut tag_stream = self.store.tags().list().await?;
        // stream
        while let Some(tag) = tag_stream.next().await {
            let tag_info = tag?;
            let root_path = tag_info.name.to_string();
            let collection = Collection::load(tag_info.hash, &self.store).await?;

            for (name, hash) in collection.iter() {
                let path = PathBuf::from(&name);
                let mut node = &mut res;
                let len = path.iter().count();
                let mut cur_path = PathBuf::new();
                'inner: for (i, p) in path.iter().enumerate() {
                    cur_path.push(p);
                    let absolute_path =
                        root_path.clone() + "/" + cur_path.to_str().unwrap_or("unknown");
                    let id = Hash::new(&absolute_path);

                    let child_index = node.iter().position(|c: &TreeNode| c.id == id.to_string());

                    if let Some(idx) = child_index {
                        node = node[idx]
                            .children
                            .as_mut()
                            .expect("Node should have children");
                    } else {
                        let size = match self.store.blobs().status(*hash).await? {
                            BlobStatus::Complete { size } => Some(size),
                            BlobStatus::Partial { size } => size,
                            BlobStatus::NotFound => None,
                        };
                        let children = if i == len - 1 { None } else { Some(Vec::new()) };
                        let new_node = TreeNode {
                            id: id.to_string(),
                            name: p.to_string_lossy().to_string(),
                            hash: hash.to_string(),
                            path: cur_path.to_string_lossy().to_string(),
                            size,
                            children,
                            modified: None,
                        };
                        node.push(new_node);
                        if i == len - 1 {
                            break 'inner;
                        }
                        node = node
                            .last_mut()
                            .expect("Should exist see above line")
                            .children
                            .as_mut()
                            .expect("Node should have children");
                    }
                    if let Some(max_depth) = depth {
                        if i >= max_depth {
                            break 'inner;
                        }
                    }
                }
            }
        }
        Ok(res)
    }

    /// Import from a file or directory into the database.
    ///
    /// The returned tag always refers to a collection. If the input is a file, this
    /// is a collection with a single blob, named like the file.
    ///
    /// If the input is a directory, the collection contains all the files in the
    /// directory.
    pub async fn import(&self, path: impl AsRef<Path>) -> Result<(Tag, Hash)> {
        let path = path.as_ref();
        let mut files = Vec::new();
        if path.is_file() {
            let name = path
                .file_name()
                .context("Invalid file name")?
                .to_string_lossy()
                .into_owned();
            files.push((name, path.to_path_buf()));
        } else {
            let root = path.parent().unwrap_or(path);
            collect_files(root, path, &mut files)?;
        }

        let batch = self.store.blobs().batch().await?;
        let mut items = Vec::with_capacity(files.len());
        for (name, file_path) in files {
            let temp_tag = batch
                .add_path_with_opts(AddPathOptions {
                    path: file_path,
                    mode: ImportMode::TryReference,
                    format: BlobFormat::Raw,
                })
                .temp_tag()
                .await
                .context("Failed to import file or directory")?;
            items.push((name, temp_tag));
        }

        let collection: Collection = items
            .iter()
            .map(|(name, tt)| (name.clone(), tt.hash()))
            .collect();
        let collection_tt = collection.store(&self.store).await?;
        let tag = Tag::from(path.to_str().context("Not a valid UTF-8 path")?);
        let hash = collection_tt.hash();
        self.store
            .tags()
            .set(tag.clone(), collection_tt.hash_and_format())
            .await?;
        drop(items);
        drop(batch);
        info!("Imported {} with hash {}", path.display(), hash);
        Ok((tag, hash))
    }

    pub async fn clear_all_files(&mut self) -> Result<()> {
        self.store.tags().delete_all().await?;
        Ok(())
    }

    pub async fn remove_by_hashes(&mut self, node_hashes: &[String]) -> Result<()> {
        if node_hashes.is_empty() {
            return Ok(());
        }
        let mut remaining: std::collections::HashSet<&str> =
            node_hashes.iter().map(String::as_str).collect();
        let mut tag_stream = self.store.tags().list().await?;
        while let Some(tag) = tag_stream.next().await {
            let tag_info = tag?;
            let collection = Collection::load(tag_info.hash, &self.store).await?;
            let mut matched = false;
            for (_name, file_hash) in collection.iter() {
                if remaining.remove(file_hash.to_string().as_str()) {
                    matched = true;
                }
            }
            if matched {
                self.store.tags().delete(tag_info.name.clone()).await?;
                if remaining.is_empty() {
                    return Ok(());
                }
            }
        }
        let missing: Vec<&str> = remaining.into_iter().collect();
        Err(anyhow::anyhow!(
            "No tag found for file hash(es): {}",
            missing.join(", ")
        ))
    }

}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, out)?;
        } else if path.is_file() {
            let rel = path.strip_prefix(root)?;
            let name = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            out.push((name, path));
        }
    }
    Ok(())
}

enum ConnectionRole {
    Listener,
    Initiator,
}
// During connection setup
async fn negotiate_version(
    send: &mut SendStream,
    recv: &mut RecvStream,
    role: ConnectionRole,
) -> Result<u16> {
    let our_versions = ProtocolVersion {
        supported_versions: SUPPORTED_VERSIONS.to_vec(),
        current_version: CURRENT_PROTOCOL_VERSION,
    };
    let their_versions: ProtocolVersion = match role {
        ConnectionRole::Listener => {
            // If we are the listener, we wait for their versions first
            let result = recv_msg(recv).await?;
            send_msg(send, &our_versions).await?;
            result
        }
        ConnectionRole::Initiator => {
            // If we are the initiator, we send our versions first
            send_msg(send, &our_versions).await?;
            recv_msg(recv).await?
        }
    };

    // Find highest mutually supported version
    let negotiated = our_versions
        .supported_versions
        .iter()
        .filter(|v| their_versions.supported_versions.contains(v))
        .max()
        .ok_or_else(|| {
            anyhow::anyhow!(
                "No common protocol version found. Our versions: {:?}, their versions: {:?}",
                our_versions.supported_versions,
                their_versions.supported_versions
            )
        })?;

    Ok(*negotiated)
}

pub async fn recv_msg<T>(recv: &mut RecvStream) -> Result<T>
where
    T: DeserializeOwned,
{
    let mut incoming_len = [0u8; 8];
    recv.read_exact(&mut incoming_len).await?;
    let len = u64::from_le_bytes(incoming_len);

    let mut buffer = vec![0u8; len as usize];
    recv.read_exact(&mut buffer).await?;
    let msg: T = postcard::from_bytes(&buffer)?;
    Ok(msg)
}

async fn send_msg<T>(send: &mut SendStream, msg: &T) -> Result<()>
where
    T: Serialize,
{
    let encoded = postcard::to_stdvec(msg)?;
    send.write_all(&(encoded.len() as u64).to_le_bytes())
        .await?;
    send.write_all(&encoded).await?;
    Ok(())
}

///  Contains client-side functions for interacting with remote peers.
pub mod client {
    use super::*;
    pub async fn ping_peer(
        endpoint: &iroh::endpoint::Endpoint,
        node_addr: impl Into<EndpointAddr>,
    ) -> Result<()> {
        let node_addr = node_addr.into();
        let conn = endpoint.connect(node_addr.clone(), ALPN).await?;

        let (mut send, mut recv) = conn.open_bi().await?;
        negotiate_version(&mut send, &mut recv, ConnectionRole::Initiator).await?;
        send_msg(&mut send, &ProtocolRequestCommand::Ping).await?;
        info!("Sent ping to {}", &node_addr.id);
        let recv: ProtocolResponseCommand = recv_msg(&mut recv).await?;
        info!("Received response: {:?}", recv);
        Ok(())
    }

    pub async fn list_remote_files(
        endpoint: &iroh::endpoint::Endpoint,
        node_addr: impl Into<EndpointAddr>,
        filter: Option<FileFilter>,
    ) -> Result<Vec<TreeNode>> {
        let node_addr = node_addr.into();
        let conn = endpoint.connect(node_addr.clone(), ALPN).await?;
        let (mut send, mut recv) = conn.open_bi().await?;
        negotiate_version(&mut send, &mut recv, ConnectionRole::Initiator).await?;

        let request = ProtocolRequestCommand::ListFileRequest { filter };
        send_msg(&mut send, &request).await?;

        let response: ProtocolResponseCommand = recv_msg(&mut recv).await?;

        match response {
            ProtocolResponseCommand::ListFileResponse { files, .. } => Ok(files),
            _ => Err(anyhow::anyhow!("Unexpected response type")),
        }
    }
}
