use super::*;
use iroh::{address_lookup::MemoryLookup, endpoint::presets, protocol::Router, Endpoint};
use iroh_blobs::store::mem::MemStore;
use tempfile::tempdir;

fn test_protocol() -> (MemStore, FileProtocol) {
    let store = MemStore::new();
    let proto = FileProtocol::new(store.clone().into());
    (store, proto)
}

async fn spawn_test_peer(
    lookup: &MemoryLookup,
) -> Result<(Router, MemStore, FileProtocol, EndpointAddr)> {
    let endpoint = Endpoint::builder(presets::Minimal)
        .address_lookup(lookup.clone())
        .bind()
        .await?;
    let (store, proto) = test_protocol();
    let router = Router::builder(endpoint)
        .accept(ALPN, proto.clone())
        .spawn();
    let addr = router.endpoint().addr();
    lookup.add_endpoint_info(addr.clone());
    Ok((router, store, proto, addr))
}

#[test]
fn collect_files_preserves_root_and_nested_paths() -> Result<()> {
    let tmp = tempdir()?;
    let root_dir = tmp.path().join("myfolder");
    std::fs::create_dir_all(root_dir.join("sub"))?;
    std::fs::write(root_dir.join("a.txt"), b"a")?;
    std::fs::write(root_dir.join("sub").join("b.txt"), b"bb")?;

    let mut out = Vec::new();
    collect_files(tmp.path(), &root_dir, &mut out)?;
    let mut names: Vec<String> = out.into_iter().map(|(n, _)| n).collect();
    names.sort();

    assert_eq!(names, vec!["myfolder/a.txt", "myfolder/sub/b.txt"]);
    Ok(())
}

#[tokio::test]
async fn import_file_and_get_files_tree() -> Result<()> {
    let tmp = tempdir()?;
    let file_path = tmp.path().join("hello.txt");
    std::fs::write(&file_path, b"hello")?;

    let (_store, proto) = test_protocol();
    proto.import(&file_path).await?;

    let tree = proto.get_files_tree(None).await?;
    assert_eq!(tree.len(), 1);
    assert_eq!(tree[0].name, "hello.txt");
    assert_eq!(tree[0].size, Some(5));
    assert!(tree[0].children.is_none());
    Ok(())
}

#[tokio::test]
async fn import_directory_preserves_hierarchy() -> Result<()> {
    let tmp = tempdir()?;
    let docs = tmp.path().join("docs");
    std::fs::create_dir_all(docs.join("nested"))?;
    std::fs::write(docs.join("readme.md"), b"0123456789")?;
    std::fs::write(docs.join("nested").join("notes.txt"), b"note")?;

    let (_store, proto) = test_protocol();
    proto.import(&docs).await?;

    let tree = proto.get_files_tree(None).await?;
    assert_eq!(tree.len(), 1);
    let root = &tree[0];
    assert_eq!(root.name, "docs");

    let children = root.children.as_ref().expect("docs should have children");
    let readme = children.iter().find(|n| n.name == "readme.md").unwrap();
    assert_eq!(readme.size, Some(10));
    assert!(readme.children.is_none());

    let nested = children.iter().find(|n| n.name == "nested").unwrap();
    let nested_children = nested.children.as_ref().expect("nested should have children");
    assert_eq!(nested_children.len(), 1);
    assert_eq!(nested_children[0].name, "notes.txt");
    assert_eq!(nested_children[0].size, Some(4));
    Ok(())
}

#[tokio::test]
async fn remove_by_hashes_removes_folder_with_duplicate_and_child_hashes() -> Result<()> {
    let tmp = tempdir()?;
    let dir = tmp.path().join("bundle");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("a.txt"), b"aaa")?;
    std::fs::write(dir.join("b.txt"), b"bbb")?;
    let solo = tmp.path().join("solo.txt");
    std::fs::write(&solo, b"solo")?;

    let (_store, mut proto) = test_protocol();
    proto.import(&dir).await?;
    proto.import(&solo).await?;

    let tree = proto.get_files_tree(None).await?;
    let bundle = tree.iter().find(|n| n.name == "bundle").unwrap();
    let mut hashes = vec![bundle.hash.clone()];
    for child in bundle.children.as_ref().unwrap() {
        hashes.push(child.hash.clone());
    }

    proto.remove_by_hashes(&hashes).await?;

    let after = proto.get_files_tree(None).await?;
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].name, "solo.txt");
    Ok(())
}

#[tokio::test]
async fn remove_by_hashes_handles_empty_and_missing_hashes() -> Result<()> {
    let (_store, mut proto) = test_protocol();
    proto.remove_by_hashes(&[]).await?;

    let err = proto
        .remove_by_hashes(&["nonexistent".to_string()])
        .await
        .unwrap_err();
    assert!(err.to_string().contains("nonexistent"));
    Ok(())
}

#[tokio::test]
async fn clear_all_files_empties_tree() -> Result<()> {
    let tmp = tempdir()?;
    let f1 = tmp.path().join("one.txt");
    let f2 = tmp.path().join("two.txt");
    std::fs::write(&f1, b"1")?;
    std::fs::write(&f2, b"2")?;

    let (_store, mut proto) = test_protocol();
    proto.import(&f1).await?;
    proto.import(&f2).await?;
    assert_eq!(proto.get_files_tree(None).await?.len(), 2);

    proto.clear_all_files().await?;
    assert!(proto.get_files_tree(None).await?.is_empty());
    Ok(())
}

#[tokio::test]
async fn p2p_ping_peer_succeeds() -> Result<()> {
    let lookup = MemoryLookup::new();
    let (peer_a, _store_a, _proto_a, addr_a) = spawn_test_peer(&lookup).await?;
    let (peer_b, _store_b, _proto_b, _addr_b) = spawn_test_peer(&lookup).await?;

    client::ping_peer(peer_b.endpoint(), addr_a).await?;

    peer_a.shutdown().await?;
    peer_b.shutdown().await?;
    Ok(())
}

#[tokio::test]
async fn p2p_list_remote_files_matches_shared_tree() -> Result<()> {
    let tmp = tempdir()?;
    let file = tmp.path().join("single.txt");
    let dir = tmp.path().join("folder");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(&file, b"single")?;
    std::fs::write(dir.join("inner.txt"), b"inner")?;

    let lookup = MemoryLookup::new();
    let (peer_a, _store_a, proto_a, addr_a) = spawn_test_peer(&lookup).await?;
    let (peer_b, _store_b, _proto_b, _addr_b) = spawn_test_peer(&lookup).await?;

    proto_a.import(&file).await?;
    proto_a.import(&dir).await?;

    let local_tree = proto_a.get_files_tree(None).await?;
    let remote_tree = client::list_remote_files(peer_b.endpoint(), addr_a, None).await?;

    assert_eq!(remote_tree.len(), local_tree.len());
    let mut local_names: Vec<_> = local_tree.iter().map(|n| (&n.name, n.size)).collect();
    let mut remote_names: Vec<_> = remote_tree.iter().map(|n| (&n.name, n.size)).collect();
    local_names.sort_by_key(|x| x.0);
    remote_names.sort_by_key(|x| x.0);
    assert_eq!(remote_names, local_names);

    peer_a.shutdown().await?;
    peer_b.shutdown().await?;
    Ok(())
}
