<script lang="ts">
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { Download, RefreshCw, X, CircleCheck, AlertTriangle, Loader } from "lucide-svelte";
  import {
    updater,
    installUpdate,
    restartToFinish,
    dismiss,
    setAutoCheck,
    RELEASES_URL,
  } from "$lib/updater.svelte";

  const visible = $derived(updater.phase !== "idle");
  const percent = $derived(updater.progress === null ? null : Math.round(updater.progress * 100));

  function openReleases() {
    void openUrl(RELEASES_URL).catch((err) => console.error("[updater] could not open browser:", err));
  }
</script>

{#if visible}
  <div
    class="fixed bottom-4 right-4 z-40 w-80 rounded-xl border border-border bg-surface-raised p-4 shadow-2xl"
    role="status"
    aria-live="polite"
  >
    <div class="flex items-start justify-between gap-3">
      <div class="flex items-center gap-2 text-sm font-semibold">
        {#if updater.phase === "checking"}
          <Loader size={16} class="animate-spin text-muted" /> Checking for updates…
        {:else if updater.phase === "current"}
          <CircleCheck size={16} class="text-success" /> You're up to date
        {:else if updater.phase === "available"}
          <Download size={16} class="text-primary" /> Catwalk {updater.version} is available
        {:else if updater.phase === "downloading"}
          <Loader size={16} class="animate-spin text-muted" /> Downloading {updater.version}…
        {:else if updater.phase === "ready"}
          <CircleCheck size={16} class="text-success" /> Update installed
        {:else if updater.phase === "error"}
          <AlertTriangle size={16} class="text-warning" /> Update problem
        {/if}
      </div>
      {#if updater.phase !== "downloading" && updater.phase !== "ready" && updater.phase !== "checking"}
        <button class="rounded p-0.5 text-muted hover:text-fg" aria-label="Dismiss" onclick={dismiss}>
          <X size={16} />
        </button>
      {/if}
    </div>

    {#if updater.phase === "current"}
      <p class="mt-2 text-sm text-muted">Catwalk {updater.currentVersion} is the latest version.</p>
    {:else if updater.phase === "available"}
      <p class="mt-2 text-sm text-muted">
        You have {updater.currentVersion}.
        {#if !updater.canInstall}
          This install can't update itself, so grab the new version from the release page.
        {/if}
      </p>
      {#if updater.canInstall}
        <button class="mt-1 text-sm text-fg underline underline-offset-2" onclick={openReleases}>See what's new</button>
      {/if}
      <div class="mt-3 flex items-center gap-2">
        {#if updater.canInstall}
          <button class="rounded-md bg-primary px-3 py-1.5 text-sm font-medium text-primary-fg" onclick={installUpdate}>
            Update now
          </button>
        {:else}
          <button class="rounded-md bg-primary px-3 py-1.5 text-sm font-medium text-primary-fg" onclick={openReleases}>
            Open release page
          </button>
        {/if}
        <button class="rounded-md border border-border px-3 py-1.5 text-sm hover:bg-surface-overlay" onclick={dismiss}>
          Later
        </button>
      </div>
    {:else if updater.phase === "downloading"}
      <div class="mt-3 h-1.5 overflow-hidden rounded-full bg-surface">
        <div
          class="h-full bg-primary transition-[width]"
          class:animate-pulse={percent === null}
          style:width={percent === null ? "100%" : `${percent}%`}
        ></div>
      </div>
      <p class="mt-2 text-xs text-muted">
        {percent === null ? "Downloading…" : `${percent}%`} · Keep Catwalk open.
      </p>
    {:else if updater.phase === "ready"}
      <p class="mt-2 text-sm text-muted">Restart Catwalk to start using {updater.version}.</p>
      <div class="mt-3">
        <button class="flex items-center gap-2 rounded-md bg-primary px-3 py-1.5 text-sm font-medium text-primary-fg" onclick={restartToFinish}>
          <RefreshCw size={14} /> Restart now
        </button>
      </div>
    {:else if updater.phase === "error"}
      <p class="mt-2 break-words text-sm text-muted">{updater.error}</p>
      <div class="mt-3">
        <button class="rounded-md border border-border px-3 py-1.5 text-sm hover:bg-surface-overlay" onclick={openReleases}>
          Open release page
        </button>
      </div>
    {/if}

    {#if updater.phase === "current" || updater.phase === "available" || updater.phase === "error"}
      <label class="mt-3 flex items-center gap-2 border-t border-border pt-3 text-xs text-muted">
        <input
          type="checkbox"
          checked={updater.autoCheck}
          onchange={(e) => setAutoCheck(e.currentTarget.checked)}
        />
        Check for updates when Catwalk starts
      </label>
    {/if}
  </div>
{/if}
