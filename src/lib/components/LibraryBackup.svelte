<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { confirm } from "@tauri-apps/plugin-dialog";
  import { Download, Upload, X } from "lucide-svelte";

  let { onClose, onRestored }: { onClose: () => void; onRestored: () => void } = $props();
  let busy = $state(false);
  let message = $state<string | null>(null);
  let error = $state<string | null>(null);

  async function exportBackup() {
    error = null;
    message = null;
    busy = true;
    try {
      const count = await invoke<number | null>("export_library_backup");
      if (count === null) return;
      message = `Backup saved (${count} librar${count === 1 ? "y" : "ies"}).`;
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }

  async function restoreBackup() {
    error = null;
    message = null;
    const ok = await confirm(
      "Restore a Catwalk backup into an empty database? This does not copy model files. Existing libraries or saved collections will prevent restore; no existing data will be overwritten.",
      { title: "Restore backup", kind: "warning" },
    );
    if (!ok) return;
    busy = true;
    try {
      const count = await invoke<number | null>("restore_library_backup");
      if (count === null) return;
      message = `Restored ${count} librar${count === 1 ? "y" : "ies"}. Refreshing Catwalk…`;
      onRestored();
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }
</script>

<div class="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-6" role="presentation" onclick={(e) => { if (e.target === e.currentTarget && !busy) onClose(); }}>
  <dialog open aria-modal="true" class="relative m-0 max-h-full w-full max-w-lg overflow-y-auto rounded-xl border border-border bg-surface-raised p-6 shadow-2xl" aria-labelledby="backup-title">
    <div class="mb-4 flex items-start justify-between gap-4">
      <div>
        <h2 id="backup-title" class="text-lg font-semibold">Library backup</h2>
        <p class="mt-1 text-sm text-muted">Save or restore Catwalk’s index and organization.</p>
      </div>
      <button class="rounded p-1 text-muted hover:text-fg" aria-label="Close backup dialog" onclick={onClose} disabled={busy}><X size={18} /></button>
    </div>

    <div class="mb-4 rounded-md border border-border bg-surface p-3 text-sm text-muted">
      Backups include library paths, indexed model details, metadata, tags, and saved collections. They do not contain model files or regenerable preview caches. Treat the JSON file as private: it can reveal folder paths and model notes. After a restore, rescan each library to bring 3MF previews back.
    </div>

    <div class="flex flex-col gap-2">
      <button class="flex items-center gap-2 rounded-md bg-primary px-3 py-2 text-sm font-medium text-primary-fg disabled:opacity-50" onclick={exportBackup} disabled={busy}>
        <Download size={16} /> Save backup…
      </button>
      <button class="flex items-center gap-2 rounded-md border border-border px-3 py-2 text-sm hover:bg-surface-overlay disabled:opacity-50" onclick={restoreBackup} disabled={busy}>
        <Upload size={16} /> Restore into empty database…
      </button>
    </div>

    {#if busy}<p class="mt-3 text-sm text-muted" role="status">Working…</p>{/if}
    {#if message}<p class="mt-3 text-sm text-success" role="status">{message}</p>{/if}
    {#if error}<p class="mt-3 break-words text-sm text-danger" role="alert">{error}</p>{/if}
  </dialog>
</div>
