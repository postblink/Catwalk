<script lang="ts">
  import { onMount } from "svelte";
  import FirstLaunch from "$lib/components/FirstLaunch.svelte";
  import LibraryShell from "$lib/components/LibraryShell.svelte";
  import UpdateNotice from "$lib/components/UpdateNotice.svelte";
  import { checkOnLaunch } from "$lib/updater.svelte";
  import { loadLibraries } from "$lib/libraries";
  import type { Library } from "$lib/types";

  let libraries = $state<Library[]>([]);
  let loading = $state(true);
  let loadError = $state<string | null>(null);

  async function refresh() {
    const result = await loadLibraries();
    libraries = result.libraries;
    loadError = result.error;
    loading = false;
  }

  onMount(() => {
    void refresh();
    checkOnLaunch();
  });
</script>

{#if loading}
  <div class="flex h-full w-full items-center justify-center text-muted">
    Loading…
  </div>
{:else if loadError}
  <!-- Without this the window sat on "Loading…" for good whenever the library
       database couldn't be opened, with nothing to say what was wrong. -->
  <div class="flex h-full w-full items-center justify-center p-8">
    <div class="w-full max-w-lg rounded-xl border border-danger/40 bg-danger/10 p-6" role="alert">
      <h1 class="text-lg font-semibold">Catwalk couldn't open its library database</h1>
      <p class="mt-2 text-sm text-muted">
        Your model files are untouched. Quit and reopen Catwalk; if this keeps happening, the
        details below will help with a bug report.
      </p>
      <p class="mt-3 break-words rounded-md bg-surface px-3 py-2 font-mono text-xs text-muted">{loadError}</p>
      <button
        class="mt-4 rounded-md border border-border px-3 py-1.5 text-sm hover:bg-surface-overlay"
        onclick={() => { loading = true; void refresh(); }}
      >
        Try again
      </button>
    </div>
  </div>
{:else if libraries.length === 0}
  <FirstLaunch onComplete={refresh} />
{:else}
  <LibraryShell {libraries} />
{/if}

<UpdateNotice />
