<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { confirm } from "@tauri-apps/plugin-dialog";
  import { openUrl, revealItemInDir } from "@tauri-apps/plugin-opener";
  import { RELEASES_URL } from "$lib/updater.svelte";
  import type { DatabaseCopy, StartupProblem } from "$lib/types";

  let { problem, onChange }: { problem: StartupProblem; onChange: () => Promise<void> } = $props();

  let busy = $state(false);
  let error = $state<string | null>(null);

  const TITLES = {
    newer: "This library was last opened by a newer Catwalk",
    damaged: "Catwalk can't read its library database",
    other: "Catwalk couldn't open its library database",
  };
  const ADVICE = {
    newer: "Update Catwalk to open it again. Nothing in it has been changed.",
    damaged: "The database file is damaged. Your model files are not affected.",
    other:
      "Your model files are not affected. Check that the disk isn't full and that Catwalk may write to its folder, then try again.",
  };

  async function run(action: () => Promise<unknown>) {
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

  const retry = () =>
    run(async () => {
      await invoke("retry_startup");
      await onChange();
    });

  const when = (copy: DatabaseCopy) =>
    new Date(copy.saved_at).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });

  const goBack = (copy: DatabaseCopy) =>
    run(async () => {
      const ok = await confirm(
        `Go back to the copy from ${when(copy)}? Tags and libraries added after that aren't in it. The current database is kept in a folder beside it.`,
        { title: "Use an earlier copy", kind: "warning", okLabel: "Go back", cancelLabel: "Cancel" },
      );
      if (!ok) return;
      await invoke("restore_database_copy", { file: copy.file });
      await onChange();
    });

  const startEmpty = () =>
    run(async () => {
      const ok = await confirm(
        "Start with an empty Catwalk? The current database is kept in a folder beside the new one, not deleted. You can then restore a backup file or add your folders again.",
        { title: "Start empty", kind: "warning", okLabel: "Start empty", cancelLabel: "Cancel" },
      );
      if (!ok) return;
      await invoke("start_with_empty_database");
      await onChange();
    });

  const BUTTON =
    "rounded-md border border-border px-3 py-1.5 text-sm hover:bg-surface-overlay disabled:opacity-50";
</script>

<div class="flex h-full w-full items-center justify-center overflow-y-auto p-8">
  <div class="w-full max-w-lg rounded-xl border border-border bg-surface-raised p-6 shadow-2xl">
    <div role="alert">
      <h1 class="text-lg font-semibold">{TITLES[problem.kind]}</h1>
      <p class="mt-2 text-sm text-fg">{ADVICE[problem.kind]}</p>
    </div>

    <div class="mt-4 flex flex-wrap gap-2">
      {#if problem.kind === "newer"}
        <button class={BUTTON} disabled={busy} onclick={() => run(() => openUrl(RELEASES_URL))}>Get the latest version</button>
      {/if}
      <button class={BUTTON} disabled={busy} onclick={retry}>Try again</button>
      <button class={BUTTON} disabled={busy} onclick={() => run(() => revealItemInDir(problem.database))}>Show the file</button>
    </div>

    <h2 class="mt-6 text-sm font-semibold">Other ways to carry on</h2>
    <div class="mt-2 flex flex-col items-start gap-2">
      {#each problem.backups as copy (copy.file)}
        <button class={BUTTON} disabled={busy} onclick={() => goBack(copy)}>Go back to the copy from {when(copy)}…</button>
      {/each}
      <button class={BUTTON} disabled={busy} onclick={startEmpty}>Start empty or restore a backup file…</button>
    </div>

    {#if error}<p class="mt-4 break-words text-sm text-danger" role="alert">{error}</p>{/if}
    <details class="mt-5 text-xs">
      <summary class="cursor-pointer">Details for a bug report</summary>
      <p class="mt-2 break-words rounded-md bg-surface px-3 py-2 font-mono">{problem.detail}</p>
    </details>
  </div>
</div>
