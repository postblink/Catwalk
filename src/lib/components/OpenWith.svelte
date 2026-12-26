<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { ChevronDown, ExternalLink, FolderOpen } from "lucide-svelte";
  import type { Slicer } from "$lib/types";
  import { lastUsedSlicer, preferredSlicer, rememberSlicer } from "$lib/slicers";

  let { modelId }: { modelId: string } = $props();

  let slicers = $state<Slicer[]>([]);
  let looked = $state(false);
  let lastUsed = $state(lastUsedSlicer());
  let menuOpen = $state(false);
  let busy = $state(false);
  let opening = $state<string | null>(null);
  let problem = $state<string | null>(null);
  let root = $state<HTMLElement | null>(null);
  let menuButton = $state<HTMLButtonElement | null>(null);
  let openingTimer: ReturnType<typeof setTimeout> | null = null;

  const preferred = $derived(preferredSlicer(slicers, lastUsed));

  async function look() {
    try {
      slicers = await invoke<Slicer[]>("list_slicers");
    } catch (e) {
      console.error("failed to look for slicers", e);
    } finally {
      looked = true;
    }
  }

  $effect(() => {
    look();
    return () => {
      if (openingTimer) clearTimeout(openingTimer);
    };
  });

  // Messages are about one model, so they go when another is selected.
  $effect(() => {
    modelId;
    menuOpen = false;
    opening = null;
    problem = null;
  });

  async function run(action: (id: string) => Promise<void>) {
    if (busy) return;
    const id = modelId;
    busy = true;
    problem = null;
    opening = null;
    menuOpen = false;
    try {
      await action(id);
    } catch (e) {
      if (id !== modelId) return;
      opening = null;
      problem = String(e);
    } finally {
      busy = false;
    }
  }

  const openIn = (slicer: Slicer) =>
    run(async (id) => {
      // Slicers take a while to appear, and nothing else shows that it worked.
      opening = slicer.name;
      if (openingTimer) clearTimeout(openingTimer);
      await invoke("open_in_slicer", { modelId: id, slicerId: slicer.id });
      lastUsed = slicer.id;
      rememberSlicer(slicer.id);
      openingTimer = setTimeout(() => (opening = null), 6000);
    });

  async function chooseApp() {
    let chosen: Slicer | null = null;
    await run(async () => {
      chosen = await invoke<Slicer | null>("choose_slicer");
      if (chosen) await look();
    });
    if (chosen) await openIn(chosen);
  }

  const showInFolder = () => run((id) => invoke("show_in_folder", { modelId: id }));

  function toggleMenu() {
    menuOpen = !menuOpen;
    // Something may have been installed since the last look.
    if (menuOpen) look();
  }

  function onKeydown(e: KeyboardEvent) {
    if (e.key !== "Escape" || !menuOpen) return;
    e.stopPropagation();
    menuOpen = false;
    menuButton?.focus();
  }

  function onFocusout(e: FocusEvent) {
    if (e.relatedTarget && !root?.contains(e.relatedTarget as Node)) menuOpen = false;
  }

  const button =
    "flex items-center gap-1.5 bg-surface-overlay px-2.5 py-1.5 text-sm text-fg hover:bg-border-strong disabled:opacity-50";
  const item = "block w-full truncate rounded px-2 py-1.5 text-left text-sm hover:bg-surface-overlay disabled:opacity-50";
</script>

<svelte:window onclick={(e) => { if (menuOpen && !root?.contains(e.target as Node)) menuOpen = false; }} />

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="mb-4" bind:this={root} onkeydown={onKeydown} onfocusout={onFocusout}>
  <div class="flex flex-wrap gap-2">
    {#if preferred}
      <div class="relative flex min-w-0">
        <button class="{button} min-w-0 rounded-l-md" onclick={() => openIn(preferred)} disabled={busy}>
          <ExternalLink size={14} class="shrink-0" />
          <span class="truncate">Open in {preferred.name}</span>
        </button>
        <button
          class="{button} shrink-0 rounded-r-md border-l border-border px-1.5"
          bind:this={menuButton}
          onclick={toggleMenu}
          disabled={busy}
          aria-expanded={menuOpen}
          aria-label="Open in another app"
          title="Open in another app"
        >
          <ChevronDown size={14} />
        </button>
        {#if menuOpen}
          <div class="absolute left-0 top-full z-10 mt-1 w-full min-w-52 rounded-md border border-border bg-surface-raised p-1 shadow-lg">
            {#each slicers as slicer (slicer.id)}
              <button class={item} onclick={() => openIn(slicer)} disabled={busy} title={slicer.name}>{slicer.name}</button>
            {/each}
            <button class="{item} text-muted" onclick={chooseApp} disabled={busy}>Choose another app…</button>
          </div>
        {/if}
      </div>
    {:else}
      <button class="{button} rounded-md" onclick={chooseApp} disabled={busy || !looked}>
        <ExternalLink size={14} /> Open in…
      </button>
    {/if}
    <button class="{button} rounded-md" onclick={showInFolder} disabled={busy}>
      <FolderOpen size={14} /> Show in folder
    </button>
  </div>

  <div class="text-sm" role="status">
    {#if opening}<p class="mt-2 text-muted">Opening in {opening}…</p>{/if}
  </div>
  {#if problem}<p class="mt-2 text-sm text-warning" role="alert">{problem}</p>{/if}
</div>
