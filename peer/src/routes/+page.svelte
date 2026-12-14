<script lang="ts">
  import { Input } from "$lib/components/ui/input/index.js";
  import { Button } from "$lib/components/ui/button/index.js";
  import * as Card from "$lib/components/ui/card/index.js";
  import { Separator } from "$lib/components/ui/separator/index.js";
  import { invoke } from "@tauri-apps/api/core";
  import { open } from "@tauri-apps/plugin-dialog";
  import { revealItemInDir } from "@tauri-apps/plugin-opener";
  import { onMount } from "svelte";
  import { toast } from "svelte-sonner";

  let username = $state("");
  let isUsernameValid = $state(false);
  let downloadsFolder = $state("");
  let configPath = $state("");

  onMount(() => {
    invoke("get_username")
      .then((data) => {
        username = data as string;
      })
      .catch((error) => {
        if (error !== "Username not set") {
          toast.error("Error fetching username: " + error);
        }
      });

    invoke<string>("get_downloads_folder")
      .then((dir) => {
        downloadsFolder = dir;
      })
      .catch((error) => {
        toast.error("Error fetching downloads folder: " + error);
      });

    invoke<string>("get_config_path")
      .then((path) => {
        configPath = path;
      })
      .catch((error) => {
        toast.error("Error fetching config path: " + error);
      });
  });

  $effect(() => {
    isUsernameValid = username.length >= 3 && username.length <= 20;
  });

  function submitUsername() {
    if (isUsernameValid) {
      invoke("set_username", { username })
        .then(() => {
          toast.success("Username set successfully!");
        })
        .catch((error) => {
          toast.error("Error setting username: " + error);
        });
    } else {
      toast.error("Username must be between 3 and 20 characters.");
    }
  }

  async function pickDownloadsFolder() {
    const selected = await open({
      directory: true,
      multiple: false,
      defaultPath: downloadsFolder || undefined,
      title: "Select downloads folder",
    });
    if (!selected || Array.isArray(selected)) return;

    try {
      downloadsFolder = await invoke<string>("set_downloads_folder", {
        path: selected,
      });
      toast.success("Downloads folder updated!");
    } catch (error) {
      toast.error("Error updating downloads folder: " + error);
    }
  }

  async function revealConfig() {
    if (!configPath) return;
    try {
      await revealItemInDir(configPath);
    } catch (error) {
      toast.error("Error opening config location: " + error);
    }
  }
</script>

<div class="flex h-full justify-center items-center p-4">
  <Card.Root class="w-full max-w-md">
    <Card.Header>
      <Card.Title>Settings</Card.Title>
      <Card.Description>
        Enter your username (3–20 characters) and where downloads are saved.
      </Card.Description>
    </Card.Header>
    <Card.Content class="flex flex-col gap-4 mt-2">
      <div class="flex flex-col gap-2">
        <Input
          type="text"
          placeholder="Username"
          bind:value={username}
          aria-invalid={!isUsernameValid}
        />
        <Button class="w-full" disabled={!isUsernameValid} onclick={submitUsername}>
          Submit
        </Button>
      </div>

      <Separator />

      <div class="flex flex-col gap-2">
        <span class="text-sm font-medium">Downloads folder</span>
        <div class="flex items-center gap-2">
          <Input type="text" value={downloadsFolder} readonly class="flex-1 text-xs" />
          <Button variant="outline" onclick={pickDownloadsFolder}>Change</Button>
        </div>
      </div>

      {#if configPath}
        <div class="flex items-center justify-between gap-2 pt-1 text-xs text-muted-foreground">
          <span class="truncate" title={configPath}>Config: {configPath}</span>
          <Button variant="ghost" size="sm" class="h-6 px-2 text-xs" onclick={revealConfig}>
            Reveal
          </Button>
        </div>
      {/if}
    </Card.Content>
  </Card.Root>
</div>
