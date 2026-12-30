<script lang="ts">
  import { onMount } from "svelte";
  import FirstLaunch from "$lib/components/FirstLaunch.svelte";
  import LibraryShell from "$lib/components/LibraryShell.svelte";
  import StartupProblem from "$lib/components/StartupProblem.svelte";
  import UpdateNotice from "$lib/components/UpdateNotice.svelte";
  import { checkOnLaunch } from "$lib/updater.svelte";
  import { loadLibraries } from "$lib/libraries";
  import type { Library, StartupProblem as Problem } from "$lib/types";

  let libraries = $state<Library[]>([]);
  let loading = $state(true);
  // A library made on the welcome screen, to be scanned as soon as it opens.
  let created = $state<string | null>(null);
  let loadError = $state<string | null>(null);
  let problem = $state<Problem | null>(null);

  async function refresh() {
    const result = await loadLibraries();
    libraries = result.libraries;
    loadError = result.error;
    problem = result.problem;
    loading = false;
  }

  onMount(() => {
    void refresh();
    void checkOnLaunch();
  });
</script>

{#if loading}
  <div class="flex h-full w-full items-center justify-center text-muted">
    Loading…
  </div>
{:else if problem}
  <StartupProblem {problem} onChange={refresh} />
{:else if loadError}
  <div class="flex h-full w-full items-center justify-center p-8">
    <div class="w-full max-w-lg rounded-xl border border-danger/40 bg-danger/10 p-6" role="alert">
      <h1 class="text-lg font-semibold">Catwalk couldn't load your libraries</h1>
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
  <FirstLaunch
    onComplete={(library) => {
      created = library?.id ?? null;
      void refresh();
    }}
  />
{:else}
  <LibraryShell {libraries} scanOnOpen={created} onLibrariesChanged={refresh} />
{/if}

<UpdateNotice />
