use std::sync::Arc;

use futures_lite::{Stream, StreamExt};
use iroh_mdns_address_lookup::DiscoveryEvent;
use tauri::{AppHandle, Emitter};
use tokio::sync::Mutex;

use crate::state::{Peer, PeerSerializable};
use tracing::{info, instrument};

#[instrument(skip_all)]
pub async fn run_discovery(
    app: AppHandle,
    peers: Arc<Mutex<Vec<Peer>>>,
    mut stream: impl Stream<Item = DiscoveryEvent> + Unpin,
) {
    while let Some(event) = stream.next().await {
        match event {
            DiscoveryEvent::Discovered { endpoint_info, .. } => {
                let user_data = endpoint_info
                    .data
                    .user_data()
                    .map(|ud| ud.as_ref().to_owned())
                    .unwrap_or_default();
                let node_addr = endpoint_info.into_endpoint_addr();

                // TODO verify username is with the host
                //if !host.contains(&user_data) {
                //    continue;
                //}
                let peer = Peer {
                    node_addr,
                    username: user_data,
                };

                let mut peer_lock = peers.lock().await;
                if let Some(old_peer) = peer_lock
                    .iter_mut()
                    .find(|p| p.node_addr.id == peer.node_addr.id && p.username != peer.username)
                {
                    let payload: (PeerSerializable, PeerSerializable) =
                        (old_peer.clone().into(), peer.clone().into());
                    let _ = app.emit("peer::username_changed", payload);
                    info!(
                        "Peer username changed: {} -> {}",
                        old_peer.username, peer.username
                    );
                    *old_peer = peer;
                } else if let Some(existing_peer) = peer_lock
                    .iter_mut()
                    .find(|p| p.node_addr.id == peer.node_addr.id)
                {
                    existing_peer.node_addr = peer.node_addr;
                } else {
                    let username = peer.username.clone();
                    peer_lock.push(peer.clone());
                    let payload: PeerSerializable = peer.into();
                    let _ = app.emit("peer::added", payload);
                    info!("New peer added: {}", username);
                }
            }
            DiscoveryEvent::Expired { endpoint_id } => {
                let mut peer_lock = peers.lock().await;
                if let Some(idx) = peer_lock.iter().position(|p| p.node_addr.id == endpoint_id) {
                    let left_peer = peer_lock.remove(idx);
                    let payload: PeerSerializable = left_peer.clone().into();
                    let _ = app.emit("peer::left", payload);
                    info!("Peer left: {}", left_peer.username);
                }
            }
            _ => {}
        }
    }
}
