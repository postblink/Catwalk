<script lang="ts">
  import { onMount } from "svelte";
  import { invoke } from "@tauri-apps/api/core";
  import { confirm, open } from "@tauri-apps/plugin-dialog";
  import { FolderOpen, Trash2, X } from "lucide-svelte";
  import type { FolderMatch, Library } from "$lib/types";

  let {
    library,
    scanning,
    onClose,
    onRenamed,
    onRelocated,
    onRemoved,
  }: {
    library: Library;
    scanning: boolean;
    onClose: () => void;
    onRenamed: () => Promise<void>;
    onRelocated: (libraryId: string) => Promise<void>;
    onRemoved: () => Promise<void>;
  } = $props();

  // The dialog edits the library it was opened for. Closing it clears the
  // `library` prop while an action may still be finishing.
  // svelte-ignore state_referenced_locally
  const { id: libraryId, name: currentName, root_path: currentRoot } = library;

  let dialog: HTMLDialogElement;
  let name = $state(currentName);
  let busy = $state(false);
  let error = $state<string | null>(null);

  // showModal keeps focus inside the dialog and closes it on Escape.
  onMount(() => dialog.showModal());

  async function run(action: () => Promise<void>) {
    error = null;
    busy = true;
    try {
      await action();
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  const rename = () =>
    run(async () => {
      await invoke("rename_library", { libraryId, name });
      await onRenamed();
      dialog.close();
    });

  const relocate = () =>
    run(async () => {
      const rootPath = await open({
        directory: true,
        multiple: false,
        title: `Choose the folder for ${currentName}`,
      });
      if (typeof rootPath !== "string") return;
      const { indexed, found } = await invoke<FolderMatch>("check_library_folder", {
        libraryId,
        rootPath,
      });
      if (found < indexed) {
        const ok = await confirm(
          `${found} of ${indexed} indexed files are in the same place in that folder. Catwalk will look for the rest by their contents and mark any it can't find as missing. Tags are kept either way.`,
          { title: "Use this folder?", kind: "warning", okLabel: "Use folder", cancelLabel: "Cancel" },
        );
        if (!ok) return;
      }
      await invoke("relocate_library", { libraryId, rootPath });
      const done = onRelocated;
      dialog.close();
      await done(libraryId);
    });

  const remove = () =>
    run(async () => {
      const ok = await confirm(
        `Remove "${currentName}" from Catwalk? Your files stay where they are, but this library's tags are deleted. This can't be undone.`,
        { title: "Remove library", kind: "warning", okLabel: "Remove", cancelLabel: "Cancel" },
      );
      if (!ok) return;
      await invoke("remove_library", { libraryId });
      const done = onRemoved;
      dialog.close();
      await done();
    });
</script>

<dialog
  bind:this={dialog}
  class="m-auto w-full max-w-lg rounded-xl border border-border bg-surface-raised p-6 text-fg shadow-2xl backdrop:bg-black/70"
  aria-labelledby="library-settings-title"
  oncancel={(e) => {
    if (busy) e.preventDefault();
  }}
  onclose={onClose}
>
  <div class="mb-4 flex items-start justify-between gap-4">
    <h2 id="library-settings-title" class="text-lg font-semibold">Library settings</h2>
    <button class="rounded p-1 text-muted hover:text-fg" aria-label="Close library settings" onclick={() => dialog.close()} disabled={busy}><X size={18} /></button>
  </div>

  <form
    class="mb-4"
    onsubmit={(e) => {
      e.preventDefault();
      void rename();
    }}
  >
    <label class="text-sm" for="library-name">Name</label>
    <div class="mt-1 flex gap-2">
      <input id="library-name" type="text" bind:value={name} class="min-w-0 flex-1 rounded-md border border-border bg-surface px-3 py-2 text-sm focus:border-primary focus:outline-none" />
      <button type="submit" class="rounded-md bg-primary px-3 py-2 text-sm font-medium text-primary-fg disabled:opacity-50" disabled={busy || !name.trim() || name.trim() === currentName}>Rename</button>
    </div>
  </form>

  <div class="mb-6">
    <div class="text-sm">Folder</div>
    <div class="mt-1 flex items-center gap-2">
      <div class="min-w-0 flex-1 break-all rounded-md border border-border bg-surface px-3 py-2 text-sm">{currentRoot}</div>
      <button class="flex shrink-0 items-center gap-2 rounded-md border border-border px-3 py-2 text-sm hover:bg-surface-overlay disabled:opacity-50" onclick={relocate} disabled={busy || scanning}>
        <FolderOpen size={14} /> Change…
      </button>
    </div>
    <p class="mt-2 text-sm">If you moved this folder, choose its new location. Tags stay with your models.</p>
  </div>

  <button class="flex items-center gap-2 rounded-md border border-danger/40 px-3 py-2 text-sm text-danger hover:bg-danger/10 disabled:opacity-50" onclick={remove} disabled={busy || scanning}>
    <Trash2 size={14} /> Remove library…
  </button>
  {#if scanning}<p class="mt-3 text-sm">You can change the folder or remove the library once the scan finishes.</p>{/if}
  {#if error}<p class="mt-3 break-words text-sm text-danger" role="alert">{error}</p>{/if}
</dialog>
