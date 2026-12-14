<script lang="ts">
  import DirectoryTree, {
    type TreeNode,
  } from "$lib/components/custom/directorytree.svelte";
  import { onMount } from "svelte";
  import { page } from "$app/state";
  import { invoke } from "@tauri-apps/api/core";
  import { Button } from "$lib/components/ui/button/index.js";
  import { Download } from "@lucide/svelte";
  import { toast } from "svelte-sonner";

  let treeData: TreeNode[] = $state([]);
  let nodeid: string = $state("");
  onMount(() => {
    nodeid = page.url.searchParams.get("nodeid") || "";
    if (!nodeid) {
      toast.error("No peer node ID provided.");
      return;
    }
    invoke<TreeNode[]>("get_remote_files", { nodeId: nodeid })
      .then((res) => {
        treeData = res as TreeNode[];
      })
      .catch((e) => toast.error(`Error loading files: ${e}`));
  });

  async function handleDownload(selectedNodesList: TreeNode[]) {
    if (!nodeid) return;
    const seen = new Set<string>();
    const items = selectedNodesList
      .filter((node) => !node.children && !seen.has(node.path) && seen.add(node.path))
      .map((node) => ({
        hash: node.hash,
        path: node.path,
        size: node.size ?? null,
      }));

    if (items.length === 0) {
      toast.info("No files selected to download.");
      return;
    }

    try {
      await invoke("download_files", { nodeId: nodeid, items });
      toast.success(`Started ${items.length} download(s).`);
    } catch (e) {
      toast.error(`Error starting download: ${e}`);
    }
  }
</script>

<div class="container mx-auto py-8">
  <h1 class="text-2xl font-bold mb-6">Directory Tree</h1>

  <DirectoryTree data={treeData} selectable={true} searchable={true}>
    {#snippet selectedItemsActions(selectedNodesList: TreeNode[])}
      <Button
        variant="outline"
        size="sm"
        onclick={() => handleDownload(selectedNodesList)}
        disabled={selectedNodesList.length === 0}
      >
        <Download class="h-4 w-4 mr-1" />
        Download
      </Button>
    {/snippet}
  </DirectoryTree>
</div>
