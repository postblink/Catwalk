<script lang="ts">
  import { onMount, tick, untrack } from "svelte";
  import { getVersion } from "@tauri-apps/api/app";
  import { invoke } from "@tauri-apps/api/core";
  import { listen, type UnlistenFn } from "@tauri-apps/api/event";
  import { Library, DatabaseBackup, CircleArrowUp, ArrowDown, ArrowUp, ChevronDown, ChevronRight, RefreshCw, Box, Loader, X, Search, Bookmark, BookmarkPlus, Trash2, Tags, Heart, AlertTriangle, Plus, Settings } from "lucide-svelte";
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { confirm, open } from "@tauri-apps/plugin-dialog";
  import type {
    Library as Lib,
    ModelRow,
    ScanProgress,
    MissingCount,
    ScanResult,
    TagCount,
    SmartCollection,
    SavedSearch,
  } from "$lib/types";
  import ModelGrid from "./ModelGrid.svelte";
  import DetailPane from "./DetailPane.svelte";
  import { tagHex } from "./TagChip.svelte";
  import LibraryBackup from "./LibraryBackup.svelte";
  import LibrarySettings from "./LibrarySettings.svelte";
  import { updater, checkForUpdate } from "$lib/updater.svelte";
  import { defaultSortOrder, parseSortOrder, sortModels, type SortField, type SortOrder } from "$lib/sort";
  import { prefetchPreview } from "$lib/three/previewLoader";
  import { warmLibrary, stopWarming } from "$lib/three/warmer";
  import { restoreLibraryAccess } from "$lib/libraries";

  const SUPPORT_URL = "https://ko-fi.com/postblink";

  // Formats the interactive viewer can parse — mirrors DetailPane's gate.
  const PREVIEWABLE = new Set(["stl", "obj", "3mf"]);

  let {
    libraries,
    scanOnOpen,
    onLibrariesChanged,
  }: {
    libraries: Lib[];
    /** A library that was just created and still needs its first scan. */
    scanOnOpen: string | null;
    /** Reload `libraries` after one is added, changed or removed. */
    onLibrariesChanged: () => Promise<void>;
  } = $props();
  let activeId = $state<string | null>(null);
  let active = $derived(libraries.find((l) => l.id === activeId) ?? libraries[0]);
  // Reloading the list makes new objects; the id only changes on a real switch.
  const openId = $derived(active?.id);

  let models = $state.raw<ModelRow[]>([]);
  const SORT_KEY = "catwalk.library.sort";
  const directionNames = {
    name: { asc: "A to Z", desc: "Z to A" },
    modified: { asc: "oldest first", desc: "newest first" },
    size: { asc: "smallest first", desc: "largest first" },
    type: { asc: "A to Z", desc: "Z to A" },
  };
  let sortOrder = $state.raw(readSortOrder());
  const sortedModels = $derived(sortModels(models, sortOrder));
  const nextDirection = $derived(sortOrder.direction === "asc" ? "desc" : "asc");
  const directionAction = $derived(`Sort ${directionNames[sortOrder.field][nextDirection]}`);

  function readSortOrder(): SortOrder {
    try {
      return parseSortOrder(localStorage.getItem(SORT_KEY));
    } catch {
      return defaultSortOrder("name");
    }
  }

  function setSortOrder(order: SortOrder) {
    sortOrder = order;
    try {
      localStorage.setItem(SORT_KEY, `${order.field}:${order.direction}`);
    } catch {
      // Sorting still works; the preference just won't stick.
    }
  }

  let loadingModels = $state(false);
  // Multi-select: plain click selects one (opens the detail pane); ctrl/cmd and
  // shift extend the selection (shows the bulk action bar instead).
  let selectedIds = $state<string[]>([]);

  let bulkTagName = $state("");

  let tags = $state<TagCount[]>([]);
  let selectedTagId = $state<string | null>(null);
  // The selected tag is one Catwalk only suggested: show the models it's
  // suggested for, and offer to add it.
  let suggestedOnly = $state(false);
  let suggestions = $state<TagCount[]>([]);
  let suggestionsOpen = $state(false);
  let answering = $state(false);
  const openSuggestion = $derived(
    suggestedOnly ? (suggestions.find((t) => t.id === selectedTagId) ?? null) : null,
  );
  // Show only models with no tags. Never on together with a selected tag.
  let untaggedOnly = $state(false);
  let untaggedCount = $state(0);

  let searchQuery = $state("");
  let searchTimer: ReturnType<typeof setTimeout> | null = null;

  let collections = $state<SmartCollection[]>([]);
  let savingCollection = $state(false);
  let newCollectionName = $state("");

  let scanning = $state(false);
  let progress = $state<ScanProgress | null>(null);
  let lastResult = $state<ScanResult | null>(null);
  let actionError = $state<string | null>(null);
  let restoringAccess = $state(false);
  let pickedDifferentFolder = $state(false);
  let disposed = false;
  // Counted over the whole library, so a search or tag filter can't hide it.
  let missingCount = $state(0);
  // Every single file gone almost always means a drive that isn't connected.
  let allMissing = $state(false);
  let showBackup = $state(false);
  let editing = $state<Lib | null>(null);

  let unlistenProgress: UnlistenFn | null = null;

  // Monotonic token so an out-of-order response (slow query that resolves after
  // a newer search or library switch) can't clobber fresher results.
  let loadSeq = 0;

  async function loadModels(libraryId: string) {
    const seq = ++loadSeq;
    loadingModels = true;
    try {
      const rows = await invoke<ModelRow[]>("list_models", {
        libraryId,
        tagId: selectedTagId,
        suggested: suggestedOnly,
        untagged: untaggedOnly,
        query: searchQuery.trim() || null,
      });
      if (seq !== loadSeq) return; // a newer load superseded this one
      models = rows;
      // A bulk tag must only reach models that are on screen.
      const shown = new Set(rows.map((m) => m.id));
      if (selectedIds.some((id) => !shown.has(id))) selectedIds = selectedIds.filter((id) => shown.has(id));
    } catch (e) {
      console.error("failed to load models", e);
      if (seq === loadSeq) models = [];
    } finally {
      if (seq === loadSeq) loadingModels = false;
    }
  }

  // Queue the *whole* library (ignoring the current search/tag filter) for
  // background decode-to-disk, so every model — not just the filtered view —
  // ends up cached. Cheap to re-run: already-cached models are skipped.
  async function warmActiveLibrary(libraryId: string) {
    try {
      const rows = await invoke<ModelRow[]>("list_models", {
        libraryId,
        tagId: null,
        query: null,
      });
      warmLibrary(rows.map((m) => ({ id: m.id, ext: m.extension, bytes: m.size_bytes })));
    } catch (e) {
      console.error("failed to queue library for warming", e);
    }
  }

  async function loadMissingCount(libraryId: string) {
    try {
      const { missing, total } = await invoke<MissingCount>("count_missing_models", { libraryId });
      if (active?.id !== libraryId) return;
      missingCount = missing;
      allMissing = missing === total;
    } catch (e) {
      console.error("failed to count missing models", e);
    }
  }

  // The only way a missing model leaves the library. Everything else keeps it.
  async function removeMissing() {
    if (!active) return;
    const id = active.id;
    const models = missingCount === 1 ? "1 missing model" : `${missingCount} missing models`;
    const ok = await confirm(
      `Remove ${models} from Catwalk, including tags? Tags are kept only where Catwalk has an identical copy of the file. This can't be undone. If a drive isn't connected, cancel and reconnect it instead.`,
      { title: "Remove missing models", kind: "warning", okLabel: "Remove", cancelLabel: "Cancel" },
    );
    if (!ok) return;
    try {
      await invoke("remove_missing_models", { libraryId: id });
      actionError = null;
    } catch (e) {
      actionError = String(e);
    }
    await Promise.all([loadModels(id), loadTags(id), loadMissingCount(id)]);
  }

  // Debounce search input so we don't query the DB on every keystroke.
  function onSearchInput() {
    if (searchTimer) clearTimeout(searchTimer);
    searchTimer = setTimeout(() => {
      if (active) loadModels(active.id);
    }, 200);
  }

  function clearSearch() {
    searchQuery = "";
    if (searchTimer) clearTimeout(searchTimer);
    if (active) loadModels(active.id);
  }

  // Back to the whole library, whatever was narrowing it.
  function showAll() {
    selectedTagId = null;
    suggestedOnly = false;
    untaggedOnly = false;
    selectedIds = [];
    clearSearch();
  }

  // True when the grid is narrowed by a search or tag, so an empty result can
  // explain itself rather than implying the library is unindexed.
  const filtersActive = $derived(searchQuery.trim().length > 0 || selectedTagId !== null || untaggedOnly);

  async function loadTags(libraryId: string) {
    try {
      [tags, suggestions, untaggedCount] = await Promise.all([
        invoke<TagCount[]>("list_tags", { libraryId }),
        invoke<TagCount[]>("list_suggested_tags", { libraryId }),
        invoke<number>("count_untagged_models", { libraryId }),
      ]);
    } catch {
      tags = [];
      suggestions = [];
      untaggedCount = 0;
    }
  }

  function toggleTag(id: string, suggested = false) {
    const off = selectedTagId === id && suggestedOnly === suggested;
    selectedTagId = off ? null : id;
    suggestedOnly = suggested && !off;
    untaggedOnly = false;
    selectedIds = [];
    if (active) loadModels(active.id);
  }

  function toggleUntagged() {
    untaggedOnly = !untaggedOnly;
    selectedTagId = null;
    suggestedOnly = false;
    selectedIds = [];
    if (active) loadModels(active.id);
  }

  // Add or dismiss the open suggestion on the models in view, and no others:
  // a search can narrow them down first.
  async function answerSuggestion(accept: boolean) {
    if (!openSuggestion || answering || loadingModels) return;
    answering = true;
    try {
      await invoke("answer_suggestion", {
        modelIds: models.map((m) => m.id),
        tagId: openSuggestion.id,
        accept,
      });
      await onTagsChanged();
    } catch (e) {
      console.error("answering a suggestion failed", e);
      actionError = String(e);
    } finally {
      answering = false;
    }
  }

  // Apply a tag (by name, created if new) to every selected model at once.
  async function bulkAddTag() {
    const name = bulkTagName.trim();
    if (!name || selectedIds.length === 0) return;
    try {
      await invoke("bulk_add_tag", { modelIds: selectedIds, name });
      bulkTagName = "";
      await onTagsChanged();
    } catch (e) {
      console.error("bulk tag failed", e);
      actionError = String(e);
    }
  }

  async function loadCollections() {
    try {
      collections = await invoke<SmartCollection[]>("list_collections");
    } catch {
      collections = [];
    }
  }

  // Persist the current search (text + tag) as a named, reusable preset.
  async function saveCollection() {
    const name = newCollectionName.trim();
    if (!name) return;
    const payload: SavedSearch = { q: searchQuery.trim(), tagId: selectedTagId, untagged: untaggedOnly, suggested: suggestedOnly };
    try {
      const created = await invoke<SmartCollection>("create_collection", {
        name,
        query: JSON.stringify(payload),
        icon: null,
      });
      collections = [created, ...collections];
      newCollectionName = "";
      savingCollection = false;
    } catch (e) {
      console.error("save collection failed", e);
    }
  }

  // Apply a saved preset: restore its text + tag, then reload the grid. A
  // malformed payload (e.g. from an older schema) falls back to no-op filters.
  function applyCollection(c: SmartCollection) {
    let parsed: SavedSearch = { q: "", tagId: null };
    try {
      parsed = { ...parsed, ...(JSON.parse(c.query) as Partial<SavedSearch>) };
    } catch {
      // leave defaults
    }
    searchQuery = parsed.q ?? "";
    selectedTagId = parsed.tagId ?? null;
    // Before 0.2.0 a suggestion could be saved as if it were a tag.
    const hasTag = (list: TagCount[]) => list.some((t) => t.id === selectedTagId);
    suggestedOnly = parsed.suggested ?? (!hasTag(tags) && hasTag(suggestions));
    untaggedOnly = parsed.untagged === true && selectedTagId === null;
    selectedIds = [];
    if (searchTimer) clearTimeout(searchTimer);
    if (active) loadModels(active.id);
  }

  async function deleteCollection(id: string) {
    try {
      await invoke("delete_collection", { id });
      collections = collections.filter((c) => c.id !== id);
    } catch (e) {
      console.error("delete collection failed", e);
    }
  }

  // Refresh both the grid and the sidebar counts after a tag edit in the pane.
  async function onTagsChanged() {
    if (!active) return;
    const id = active.id;
    await loadTags(id);
    if (openId !== id) return;
    // Taking a tag off its last model, or answering the last suggestion of it,
    // drops it from the sidebar. Filtering by it any longer would show an empty
    // library with no sign of why.
    const listed = suggestedOnly ? suggestions : tags;
    if (selectedTagId && !listed.some((t) => t.id === selectedTagId)) {
      selectedTagId = null;
      suggestedOnly = false;
    }
    if (untaggedCount === 0) untaggedOnly = false;
    await loadModels(id);
  }

  async function scan() {
    if (!active || scanning || restoringAccess) return;
    const id = active.id;
    scanning = true;
    lastResult = null;
    actionError = null;
    let result: ScanResult | null = null;
    let failure: string | null = null;
    try {
      result = await invoke<ScanResult>("scan_library", { libraryId: id });
    } catch (e) {
      console.error("scan failed", e);
      failure = String(e);
    }
    scanning = false;
    progress = null;
    await reloadLibraries(); // whether the folder is reachable may have changed
    // Another library may have been opened while this one was scanning.
    if (openId !== id) return;
    lastResult = result;
    // A missing folder already has its own banner, with a way to fix it.
    if (failure && active?.root_exists !== false) actionError = failure;
    await Promise.all([loadModels(id), loadTags(id), loadMissingCount(id)]);
    // Auto-warm the decode cache in the background now that the scan settled.
    warmActiveLibrary(id);
  }

  async function reloadLibraries() {
    try {
      await onLibrariesChanged();
    } catch (e) {
      actionError = String(e);
    }
  }

  async function restoreAccess() {
    const library = active;
    if (library?.root_exists !== false || !library.root_denied || library.root_silent || scanning || restoringAccess || editing) return;
    const { id, root_path } = library;
    const isSameRoot = () => !disposed && openId === id && active?.root_path === root_path;
    restoringAccess = true;
    pickedDifferentFolder = false;
    actionError = null;
    try {
      const outcome = await restoreLibraryAccess(
        library,
        () => isSameRoot() && active?.root_exists === false && active.root_denied && !active.root_silent,
        async (libraryId) => {
          if (disposed) return;
          await onLibrariesChanged();
          if (isSameRoot()) await Promise.all([loadModels(libraryId), loadMissingCount(libraryId)]);
        },
      );
      if (isSameRoot()) pickedDifferentFolder = outcome === "different-folder";
    } catch (e) {
      if (isSameRoot()) actionError = String(e);
    } finally {
      restoringAccess = false;
    }
  }

  // A NAS can take a while to wake up, so keep asking until it answers. Each
  // answer replaces the list, which starts the next wait.
  $effect(() => {
    if (!libraries.some((l) => l.root_silent)) return;
    const timer = setTimeout(async () => {
      const id = openId;
      const wasSilent = active?.root_silent;
      await reloadLibraries();
      // Pictures that couldn't be made while it was away can be now.
      if (id && id === openId && wasSilent && active?.root_exists) loadModels(id);
    }, 4000);
    return () => clearTimeout(timer);
  });

  // Open a library and index it straight away.
  async function openAndScan(id: string) {
    if (!libraries.some((library) => library.id === id)) return;
    activeId = id;
    await tick(); // let the switch reset the view first
    if (!disposed && openId === id) await scan();
  }

  async function addLibrary() {
    actionError = null;
    try {
      const rootPath = await open({ directory: true, multiple: false, title: "Choose a folder to add" });
      if (typeof rootPath !== "string") return;
      const name = rootPath.split(/[\\/]/).filter(Boolean).pop() ?? rootPath;
      const added = await invoke<Lib>("create_library", { name, rootPath });
      await onLibrariesChanged();
      await openAndScan(added.id);
    } catch (e) {
      actionError = String(e);
    }
  }

  // Reload models + tags whenever the active library changes. Only its id is
  // tracked: the body is untracked so the reads inside loadModels/loadTags
  // (searchQuery, selectedTagId) don't make this effect re-run on every
  // keystroke — which would wipe the search box mid-type.
  $effect(() => {
    const id = openId;
    if (!id) return;
    untrack(() => {
      selectedIds = [];
      selectedTagId = null;
      suggestedOnly = false;
      untaggedOnly = false;
      searchQuery = "";
      stopWarming(); // drop the previous library's warm queue
      actionError = null;
      pickedDifferentFolder = false;
      lastResult = null;
      missingCount = 0;
      loadModels(id);
      loadTags(id);
      loadMissingCount(id);
    });
  });

  let appVersion = $state("");

  onMount(() => {
    getVersion().then((v) => (appVersion = v), () => {});
    loadCollections();
    if (scanOnOpen && libraries.some((l) => l.id === scanOnOpen)) void openAndScan(scanOnOpen);

    listen<ScanProgress>("scan:progress", (e) => {
      progress = e.payload;
    }).then((fn) => (unlistenProgress = fn));

    return () => {
      disposed = true;
      unlistenProgress?.();
      if (searchTimer) clearTimeout(searchTimer);
      stopWarming();
    };
  });

  // The detail pane is for single focus; show it only when exactly one is selected.
  const selectedModel = $derived(
    selectedIds.length === 1 ? (models.find((m) => m.id === selectedIds[0]) ?? null) : null,
  );
  const bulkActive = $derived(selectedIds.length > 1);

  // Warm the preview cache the moment a single model is selected, so the parse
  // overlaps the detail-pane metadata fetch and the viewer paints instantly.
  $effect(() => {
    const m = selectedModel;
    if (m && PREVIEWABLE.has(m.extension.toLowerCase())) {
      prefetchPreview(m.id, m.extension);
    }
  });

  const pct = $derived(
    progress && progress.total > 0
      ? Math.round((progress.processed / progress.total) * 100)
      : 0,
  );
</script>

<div class="flex h-full w-full">
  <aside class="app-chrome flex w-60 flex-col border-r border-border bg-surface-raised">
    <div class="border-b border-border px-4 py-3">
      <div class="text-sm font-semibold tracking-wide text-primary">CATWALK</div>
    </div>
    <nav class="flex-1 overflow-y-auto p-2">
      <div class="flex items-center justify-between px-2 py-1">
        <span class="text-xs uppercase tracking-wider text-muted">Libraries</span>
        <button class="flex items-center gap-0.5 text-xs text-muted hover:text-fg disabled:opacity-50" onclick={addLibrary} disabled={scanning || restoringAccess} title="Add a folder as a library">
          <Plus size={12} /> Add
        </button>
      </div>
      {#each libraries as lib (lib.id)}
        <div class="group flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-sm hover:bg-surface-overlay {openId === lib.id ? 'bg-surface-overlay text-fg' : 'text-muted'}">
          <button class="flex min-w-0 flex-1 items-center gap-2 text-left" onclick={() => (activeId = lib.id)}>
            <Library size={14} class="shrink-0" />
            <span class="truncate">{lib.name}</span>
          </button>
          <button
            class="shrink-0 rounded p-0.5 text-muted hover:text-fg focus-visible:opacity-100 group-hover:opacity-100 {openId === lib.id ? '' : 'opacity-0'}"
            onclick={() => (editing = lib)}
            disabled={restoringAccess}
            title="Library settings"
            aria-label="Settings for {lib.name}"
          >
            <Settings size={13} />
          </button>
        </div>
      {/each}
      <div class="mt-4 flex items-center justify-between px-2 py-1">
        <span class="text-xs uppercase tracking-wider text-muted">Tags</span>
        {#if selectedTagId || untaggedOnly}
          <button
            class="flex items-center gap-0.5 text-xs text-muted hover:text-fg"
            onclick={() => (selectedTagId ? toggleTag(selectedTagId, suggestedOnly) : toggleUntagged())}
            title="Clear filter"
          >
            <X size={11} /> Clear
          </button>
        {/if}
      </div>
      <button
        class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm hover:bg-surface-overlay {filtersActive ? 'text-muted' : 'bg-surface-overlay text-fg'}"
        onclick={showAll}
      >
        <Box size={14} class="-mx-[3px] shrink-0" /> All models
      </button>
      {#if untaggedCount > 0}
        <button
          class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm hover:bg-surface-overlay {untaggedOnly ? 'bg-surface-overlay text-fg' : 'text-muted'}"
          onclick={toggleUntagged}
        >
          <span class="size-2 shrink-0 rounded-full border border-current"></span>
          <span class="truncate">Untagged</span>
          <span class="ml-auto shrink-0 text-xs text-muted">{untaggedCount}</span>
        </button>
      {/if}
      {#if tags.length === 0}
        <div class="px-2 py-1 text-sm text-muted">No tags yet</div>
      {:else}
        {#each tags as tag (tag.id)}
          <button
            class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm hover:bg-surface-overlay {selectedTagId === tag.id && !suggestedOnly ? 'bg-surface-overlay text-fg' : 'text-muted'}"
            onclick={() => toggleTag(tag.id)}
          >
            <span class="size-2 shrink-0 rounded-full" style="background-color: {tagHex(tag.color)}"></span>
            <span class="truncate">{tag.name}</span>
            <span class="ml-auto shrink-0 text-xs text-muted">{tag.count}</span>
          </button>
        {/each}
      {/if}
      {#if suggestions.length > 0}
        <button
          class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm text-muted hover:bg-surface-overlay"
          onclick={() => (suggestionsOpen = !suggestionsOpen)}
          aria-expanded={suggestionsOpen}
          title="Tags guessed from file names and slicer settings"
        >
          <ChevronRight size={14} class="-mx-[3px] shrink-0 transition-transform {suggestionsOpen ? 'rotate-90' : ''}" />
          <span class="truncate">Suggested tags</span>
          <span class="ml-auto shrink-0 text-xs">{suggestions.length}</span>
        </button>
        {#if suggestionsOpen}
          {#each suggestions as tag (tag.id)}
            <button
              class="flex w-full items-center gap-2 rounded-md py-1.5 pl-6 pr-2 text-left text-sm hover:bg-surface-overlay {openSuggestion?.id === tag.id ? 'bg-surface-overlay text-fg' : 'text-muted'}"
              onclick={() => toggleTag(tag.id, true)}
            >
              <span class="size-2 shrink-0 rounded-full border" style="border-color: {tagHex(tag.color)}"></span>
              <span class="truncate">{tag.name}</span>
              <span class="ml-auto shrink-0 text-xs text-muted">{tag.count}</span>
            </button>
          {/each}
        {/if}
      {/if}

      <div class="mt-4 flex items-center justify-between px-2 py-1">
        <span class="text-xs uppercase tracking-wider text-muted">Collections</span>
        {#if filtersActive && !savingCollection}
          <button
            class="flex items-center gap-0.5 text-xs text-muted hover:text-fg"
            onclick={() => (savingCollection = true)}
            title="Save current search"
          >
            <BookmarkPlus size={12} /> Save
          </button>
        {/if}
      </div>
      {#if savingCollection}
        <form class="px-2 py-1" onsubmit={(e) => { e.preventDefault(); saveCollection(); }}>
          <input
            type="text"
            placeholder="Collection name…"
            class="w-full rounded-md border border-border bg-surface px-2 py-1 text-sm outline-none focus:border-border-strong"
            bind:value={newCollectionName}
            onkeydown={(e) => { if (e.key === "Escape") { savingCollection = false; newCollectionName = ""; } }}
          />
          <div class="mt-1 flex gap-1">
            <button
              type="submit"
              class="flex-1 rounded-md bg-primary px-2 py-1 text-xs font-medium text-primary-fg disabled:opacity-50"
              disabled={!newCollectionName.trim()}
            >
              Save
            </button>
            <button
              type="button"
              class="rounded-md px-2 py-1 text-xs text-muted hover:text-fg"
              onclick={() => { savingCollection = false; newCollectionName = ""; }}
            >
              Cancel
            </button>
          </div>
        </form>
      {/if}
      {#if collections.length === 0}
        {#if !savingCollection}
          <div class="px-2 py-1 text-sm text-muted">No saved searches</div>
        {/if}
      {:else}
        {#each collections as col (col.id)}
          <div class="group flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-sm text-muted hover:bg-surface-overlay">
            <button class="flex min-w-0 flex-1 items-center gap-2 text-left" onclick={() => applyCollection(col)}>
              <Bookmark size={14} class="shrink-0" />
              <span class="truncate">{col.name}</span>
            </button>
            <button
              class="shrink-0 rounded p-0.5 text-muted opacity-0 hover:text-fg group-hover:opacity-100"
              onclick={() => deleteCollection(col.id)}
              title="Delete collection"
            >
              <Trash2 size={12} />
            </button>
          </div>
        {/each}
      {/if}
    </nav>
    <div class="border-t border-border p-2">
      <button class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-sm text-muted hover:bg-surface-overlay hover:text-fg" onclick={() => (showBackup = true)}>
        <DatabaseBackup size={14} /> Backup & Restore
      </button>
      {#if updater.fromStore === false}
        <button
          class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-sm text-muted hover:bg-surface-overlay hover:text-fg disabled:opacity-50"
          onclick={() => void checkForUpdate({ manual: true })}
          disabled={updater.phase === "checking" || updater.phase === "downloading"}
          title="Asks GitHub whether a newer Catwalk release exists"
        >
          <CircleArrowUp size={14} /> Check for updates
        </button>
        <!-- Catwalk is free and AGPL; this is a tip jar, never a gate. Uses the
             opener plugin rather than an <a target="_blank"> — in a Tauri webview a
             plain anchor can navigate the app window away from itself. -->
        <button
          class="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-sm text-muted hover:bg-surface-overlay hover:text-fg"
          onclick={() => void openUrl(SUPPORT_URL).catch((err) => console.error("[support] could not open browser:", err))}
          title="Opens ko-fi.com in your browser"
        >
          <Heart size={14} /> Support Catwalk
        </button>
      {/if}
      {#if appVersion}
        <p class="select-text px-2 pb-1 pt-2 text-xs text-muted">Version {appVersion}</p>
      {/if}
    </div>
  </aside>

  <main class="flex min-w-0 flex-1 flex-col">
    <header class="app-chrome flex flex-wrap items-center justify-between gap-x-4 gap-y-2 border-b border-border px-6 py-3">
      <div class="min-w-0 max-w-full">
        <div class="text-sm text-muted">Library</div>
        <h1 class="truncate text-lg font-semibold">{active?.name ?? "—"}</h1>
      </div>

      <div class="relative min-w-0 max-w-md flex-[1_1_10rem]">
        <Search size={14} class="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-muted" />
        <input
          type="text"
          placeholder="Search models…"
          class="w-full rounded-md border border-border bg-surface py-1.5 pl-8 pr-8 text-sm outline-none focus:border-border-strong"
          bind:value={searchQuery}
          oninput={onSearchInput}
        />
        {#if searchQuery}
          <button
            class="absolute right-2 top-1/2 -translate-y-1/2 rounded p-0.5 text-muted hover:text-fg"
            onclick={clearSearch}
            title="Clear search"
          >
            <X size={14} />
          </button>
        {/if}
      </div>

      <div class="flex shrink-0 items-center gap-1">
        <label class="relative">
          <span class="sr-only">Sort by</span>
          <select
            class="appearance-none rounded-md border border-border bg-surface py-1.5 pl-2.5 pr-7 text-sm scheme-dark focus-visible:outline-2 focus-visible:outline-primary"
            value={sortOrder.field}
            onchange={(e) => setSortOrder(defaultSortOrder(e.currentTarget.value as SortField))}
          >
            <option value="name">Name</option>
            <option value="modified">Date modified</option>
            <option value="size">Size</option>
            <option value="type">Type</option>
          </select>
          <ChevronDown size={14} class="pointer-events-none absolute right-2 top-1/2 -translate-y-1/2 text-muted" />
        </label>
        <button
          type="button"
          class="rounded-md border border-border bg-surface p-2 text-fg hover:bg-surface-overlay focus-visible:outline-2 focus-visible:outline-primary"
          aria-label={directionAction}
          title={directionAction}
          onclick={() => setSortOrder({ field: sortOrder.field, direction: nextDirection })}
        >
          {#if sortOrder.direction === "asc"}<ArrowUp size={14} aria-hidden="true" />
          {:else}<ArrowDown size={14} aria-hidden="true" />{/if}
        </button>
      </div>

      <div class="ml-auto flex min-w-0 max-w-full items-center gap-4">
        <div class="min-w-0 text-right">
          <div class="truncate text-xs text-muted" title={active?.root_path}>{active?.root_path}</div>
          <div class="text-xs text-muted">
            {models.length} model{models.length === 1 ? "" : "s"}
            {#if lastResult}
              · {lastResult.added} new, {lastResult.updated} changed{#if lastResult.moved > 0}, {lastResult.moved} moved{/if}
              {#if lastResult.unreadable > 0}
                <span class="text-warning" title="Some files or folders could not be read, so they were skipped.">
                  · {lastResult.unreadable} unreadable
                </span>
              {/if}
            {/if}
          </div>
        </div>
        <button
          class="flex shrink-0 items-center gap-2 rounded-md bg-primary px-3 py-1.5 text-sm font-medium text-primary-fg disabled:opacity-50"
          onclick={scan}
          disabled={scanning || restoringAccess}
        >
          {#if scanning}
            <Loader size={14} class="animate-spin" /> Scanning…
          {:else}
            <RefreshCw size={14} /> Scan now
          {/if}
        </button>
      </div>
    </header>

    {#if scanning && progress}
      <div class="border-b border-border bg-surface-raised px-6 py-2">
        <div class="mb-1 flex justify-between text-xs text-muted">
          <span class="capitalize">{progress.phase}{progress.current ? `: ${progress.current}` : ""}</span>
          <span>{progress.processed}/{progress.total || "?"}</span>
        </div>
        <div class="h-1 w-full overflow-hidden rounded-full bg-surface-overlay">
          <div class="h-full bg-primary transition-all" style="width: {pct}%"></div>
        </div>
      </div>
    {/if}

    {#if openSuggestion && models.length > 0 && !loadingModels}
      <div class="flex flex-wrap items-center gap-x-3 gap-y-2 border-b border-border bg-surface-raised px-6 py-2 text-sm">
        <span>
          Suggested for {models.length === 1 ? "this model" : `these ${models.length} models`}:
          <span class="font-medium">{openSuggestion.name}</span>
        </span>
        <button
          class="rounded-md bg-primary px-3 py-1 font-medium text-primary-fg disabled:opacity-50"
          onclick={() => answerSuggestion(true)}
          disabled={answering}
        >
          {models.length === 1 ? "Add tag" : `Add tag to all ${models.length}`}
        </button>
        <button
          class="rounded-md border border-border px-3 py-1 hover:bg-surface-overlay disabled:opacity-50"
          onclick={() => answerSuggestion(false)}
          disabled={answering}
        >
          {models.length === 1 ? "Dismiss" : `Dismiss all ${models.length}`}
        </button>
      </div>
    {/if}

    {#if bulkActive}
      <div class="flex items-center gap-3 border-b border-border bg-surface-raised px-6 py-2">
        <span class="text-sm font-medium">{selectedIds.length} selected</span>
        <form class="flex items-center gap-2" onsubmit={(e) => { e.preventDefault(); bulkAddTag(); }}>
          <input
            type="text"
            placeholder="Tag selected…"
            class="w-48 rounded-md border border-border bg-surface px-2 py-1 text-sm outline-none focus:border-border-strong"
            bind:value={bulkTagName}
          />
          <button
            type="submit"
            class="flex items-center gap-1.5 rounded-md bg-primary px-2.5 py-1 text-sm font-medium text-primary-fg disabled:opacity-50"
            disabled={!bulkTagName.trim()}
          >
            <Tags size={14} /> Apply
          </button>
        </form>
        <button
          class="ml-auto flex items-center gap-1 text-sm text-muted hover:text-fg"
          onclick={() => (selectedIds = [])}
        >
          <X size={14} /> Clear
        </button>
      </div>
    {/if}

    <!-- Explain why the root is unavailable once, rather than on every file read. -->
    {#if active?.root_silent}
      <div class="flex items-start gap-3 border-b border-warning/30 bg-warning/10 px-6 py-3 text-sm" role="status">
        <AlertTriangle size={16} class="mt-0.5 shrink-0 text-warning" />
        <div>
          <p class="font-medium text-fg">This library's folder isn't answering.</p>
          <p class="mt-1 text-muted">
            <code class="rounded bg-surface-overlay px-1 py-0.5 text-xs">{active.root_path}</code>
            may be on a NAS or network drive that's asleep, switched off or disconnected. You can still
            browse, search and tag. Catwalk keeps checking, and carries on when it's back.
          </p>
        </div>
      </div>
    {:else if active && active.root_exists === false}
      <div
        class="flex items-start gap-3 border-b border-amber-500/30 bg-amber-500/10 px-6 py-3"
        role="status"
      >
        <AlertTriangle size={16} class="mt-0.5 shrink-0 text-amber-400" />
        <div class="min-w-0 break-words text-sm">
          {#if active.root_denied}
            <p class="font-medium text-fg">Catwalk doesn't have permission to open this library's folder.</p>
          {:else}
            <p class="font-medium text-fg">This library's folder isn't where Catwalk left it.</p>
          {/if}
          <p class="mt-1 text-muted">
            Expected it at
            <code class="rounded bg-surface-overlay px-1 py-0.5 text-xs">{active.root_path}</code>.
            {#if active.root_denied}
              Select that same folder to restore access. Your tags are kept.
            {:else}
              If it's on a drive that isn't connected, reconnect it and scan. If you moved the folder,
              show Catwalk where it is now. Your tags are kept either way.
            {/if}
          </p>
          {#if active.root_denied && pickedDifferentFolder}
            <p class="mt-1 text-fg">
              That was a different folder. The library location hasn't changed.
              If you moved it, use Find folder… and then Change… in Library settings.
            </p>
          {/if}
        </div>
        <div class="ml-auto flex shrink-0 flex-wrap justify-end gap-2">
          {#if active.root_denied}
            <button class="rounded-md border border-border px-2 py-1 text-xs hover:bg-surface-overlay disabled:opacity-50" onclick={restoreAccess} disabled={scanning || restoringAccess}>
              Restore access…
            </button>
          {/if}
          <button class="rounded-md border border-border px-2 py-1 text-xs hover:bg-surface-overlay disabled:opacity-50" onclick={() => (editing = active)} disabled={restoringAccess}>
            Find folder…
          </button>
        </div>
      </div>
    {/if}

    {#if actionError}
      <div class="flex items-start gap-3 border-b border-danger/40 bg-danger/10 px-6 py-3 text-sm" role="alert">
        <AlertTriangle size={16} class="mt-0.5 shrink-0 text-danger" />
        <p class="flex-1 text-fg">That didn't work: {actionError}</p>
        <button class="text-muted hover:text-fg" aria-label="Dismiss" onclick={() => (actionError = null)}><X size={14} /></button>
      </div>
    {/if}

    {#if missingCount > 0 && active?.root_exists !== false}
      <div class="flex items-start gap-3 border-b border-warning/30 bg-warning/10 px-6 py-3 text-sm" role="status">
        <AlertTriangle size={16} class="mt-0.5 shrink-0 text-warning" />
        <p class="flex-1 text-fg">
          {#if allMissing}
            None of this library's files can be found. If they're on a drive, reconnect it and scan again. Tags are
            kept.
          {:else}
            {missingCount === 1 ? "1 model's file is" : `${missingCount} models' files are`} missing. Tags are kept. If a
            drive isn't connected, reconnect it and scan again.
          {/if}
        </p>
        {#if !allMissing}
        <button class="shrink-0 rounded-md border border-border px-2 py-1 text-xs hover:bg-surface-overlay" onclick={removeMissing}>
          Remove missing…
        </button>
        {/if}
      </div>
    {/if}

    <div class="flex flex-1 overflow-hidden">
      <section class="flex-1 overflow-y-auto p-6">
        {#if loadingModels}
          <div class="flex h-full items-center justify-center text-muted">Loading models…</div>
        {:else if models.length === 0}
          <div class="flex h-full flex-col items-center justify-center text-muted">
            <Box size={32} class="mb-3 opacity-50" />
            {#if filtersActive}
              <p>No models match your search or filter.</p>
              <button class="text-sm text-fg underline underline-offset-2" onclick={showAll}>Show all models</button>
            {:else}
              <p>No models indexed yet.</p>
              <p class="text-sm">Hit <span class="text-fg">Scan now</span> to index this library.</p>
            {/if}
          </div>
        {:else}
          <ModelGrid models={sortedModels} bind:selectedIds />
        {/if}
      </section>

      {#if selectedModel}
        <div class="w-96 shrink-0">
          <DetailPane model={selectedModel} onClose={() => (selectedIds = [])} {onTagsChanged} />
        </div>
      {/if}
    </div>
  </main>
</div>

{#if showBackup}
  <LibraryBackup onClose={() => (showBackup = false)} onRestored={() => window.location.reload()} />
{/if}

{#if editing}
  <LibrarySettings
    library={editing}
    {scanning}
    onClose={() => (editing = null)}
    onRenamed={reloadLibraries}
    onRelocated={async (id) => {
      await reloadLibraries();
      await openAndScan(id);
    }}
    onRemoved={reloadLibraries}
  />
{/if}
