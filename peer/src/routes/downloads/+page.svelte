<script lang="ts">
  import * as Table from "$lib/components/ui/table/index.js";
  import { Button } from "$lib/components/ui/button/index.js";
  import X from "@lucide/svelte/icons/x";
  import { invoke } from "@tauri-apps/api/core";
  import { listen, type UnlistenFn } from "@tauri-apps/api/event";
  import { onDestroy, onMount } from "svelte";
  import { toast } from "svelte-sonner";

  type DownloadStatus =
    | { state: "Downloading" }
    | { state: "Completed" }
    | { state: "Cancelled" }
    | { state: "Failed"; error: string };

  interface DownloadItem {
    id: number;
    node_id: string;
    path: string;
    downloaded_bytes: number;
    total_bytes: number | null;
    status: DownloadStatus;
  }

  let downloads: DownloadItem[] = $state([]);
  let unlisten: UnlistenFn | null = null;

  function upsertDownload(item: DownloadItem) {
    const idx = downloads.findIndex((d) => d.id === item.id);
    if (idx === -1) {
      downloads = [item, ...downloads];
    } else {
      downloads[idx] = item;
    }
  }

  onMount(async () => {
    try {
      const existing = await invoke<DownloadItem[]>("get_downloads");
      downloads = [...existing].sort((a, b) => b.id - a.id);
    } catch (e) {
      toast.error(`Error loading downloads: ${e}`);
    }

    unlisten = await listen<DownloadItem>("download::updated", (event) => {
      upsertDownload(event.payload);
    });
  });

  onDestroy(() => {
    unlisten?.();
  });

  async function cancelDownload(id: number) {
    try {
      await invoke("cancel_download", { id });
    } catch (e) {
      toast.error(`Error cancelling download: ${e}`);
    }
  }

  function progressPercent(item: DownloadItem): number {
    if (item.status.state === "Completed") return 100;
    if (!item.total_bytes || item.total_bytes === 0) return 0;
    return Math.min(100, Math.round((item.downloaded_bytes / item.total_bytes) * 100));
  }

  function formatBytes(bytes: number): string {
    if (bytes === 0) return "0 B";
    const units = ["B", "KB", "MB", "GB"];
    const i = Math.min(units.length - 1, Math.floor(Math.log(bytes) / Math.log(1024)));
    return `${(bytes / Math.pow(1024, i)).toFixed(i === 0 ? 0 : 1)} ${units[i]}`;
  }

  function statusLabel(status: DownloadStatus): string {
    if (status.state === "Failed") return `Failed: ${status.error}`;
    return status.state;
  }
</script>

<div class="space-y-4 m-8 max-w-full">
  <h1 class="text-2xl font-bold">Downloads</h1>

  <Table.Root>
    <Table.Caption>
      {downloads.length === 0 ? "No downloads yet." : "Active and recent downloads"}
    </Table.Caption>
    <Table.Header>
      <Table.Row>
        <Table.Head>File</Table.Head>
        <Table.Head>Progress</Table.Head>
        <Table.Head>Status</Table.Head>
        <Table.Head class="text-right">Action</Table.Head>
      </Table.Row>
    </Table.Header>
    <Table.Body>
      {#each downloads as item (item.id)}
        <Table.Row>
          <Table.Cell class="font-medium break-all">{item.path}</Table.Cell>
          <Table.Cell>
            <div class="flex items-center gap-2">
              <div class="w-28 h-2 bg-muted rounded overflow-hidden">
                <div
                  class="h-full bg-primary transition-all"
                  style="width: {progressPercent(item)}%"
                ></div>
              </div>
              <span class="text-xs text-muted-foreground whitespace-nowrap">
                {formatBytes(item.downloaded_bytes)}
                {#if item.total_bytes !== null}
                  / {formatBytes(item.total_bytes)}
                {/if}
              </span>
            </div>
          </Table.Cell>
          <Table.Cell class="text-sm">{statusLabel(item.status)}</Table.Cell>
          <Table.Cell class="text-right">
            {#if item.status.state === "Downloading"}
              <Button
                variant="outline"
                size="sm"
                onclick={() => cancelDownload(item.id)}
              >
                <X class="h-4 w-4 mr-1" />
                Cancel
              </Button>
            {/if}
          </Table.Cell>
        </Table.Row>
      {/each}
    </Table.Body>
  </Table.Root>
</div>
