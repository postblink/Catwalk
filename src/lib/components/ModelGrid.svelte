<script lang="ts">
  import type { ModelRow } from "$lib/types";
  import { formatBytes, extColor } from "$lib/format";
  import { gridWindow } from "$lib/gridWindow";
  import ModelThumb from "./ModelThumb.svelte";

  let {
    models,
    selectedIds = $bindable([]),
  }: {
    models: ModelRow[];
    selectedIds?: string[];
  } = $props();

  // Anchor for shift-range selection, stored by id so it survives reordering of
  // the models list (search/filter/library switch) — a numeric index would go
  // stale and select the wrong range.
  let anchorId: string | null = null;

  function selectOne(index: number) {
    const id = models[index].id;
    selectedIds = [id];
    anchorId = id;
  }

  function onCardClick(e: MouseEvent, index: number) {
    const id = models[index].id;
    const anchorIndex = anchorId === null ? -1 : models.findIndex((m) => m.id === anchorId);
    if (e.shiftKey && anchorIndex !== -1) {
      // Range from the anchor to here, merged into the current selection.
      const [a, b] = anchorIndex <= index ? [anchorIndex, index] : [index, anchorIndex];
      const set = new Set(selectedIds);
      for (const m of models.slice(a, b + 1)) set.add(m.id);
      selectedIds = [...set];
    } else if (e.ctrlKey || e.metaKey) {
      // Toggle this card's membership without disturbing the rest.
      const set = new Set(selectedIds);
      if (set.has(id)) set.delete(id);
      else set.add(id);
      selectedIds = [...set];
      anchorId = id;
    } else {
      selectOne(index);
    }
  }

  let columns = $state(1);
  let pitch = $state(0);
  let height = $state(0);
  let top = $state(0);
  const range = $derived(gridWindow(models.length, columns, pitch, top, height));
  const visible = $derived(models.slice(range.start, range.end));

  // Measure the real CSS grid so font scaling and the detail pane both work.
  function trackGrid(grid: HTMLElement) {
    const scroller = grid.parentElement!;
    function scroll() {
      top = scroller.scrollTop;
    }
    function measure() {
      const first = grid.firstElementChild;
      if (!first) return;
      const style = getComputedStyle(grid);
      columns = style.gridTemplateColumns.split(" ").length;
      pitch = first.getBoundingClientRect().height + parseFloat(style.rowGap);
      height = scroller.clientHeight;
      scroll();
    }
    const observer = new ResizeObserver(measure);
    observer.observe(scroller);
    observer.observe(grid);
    scroller.addEventListener("scroll", scroll, { passive: true });
    return () => {
      observer.disconnect();
      scroller.removeEventListener("scroll", scroll);
    };
  }
</script>

<div
  class="grid grid-cols-[repeat(auto-fill,minmax(min(100%,180px),1fr))] gap-3"
  style:padding-top="{range.before}px"
  style:padding-bottom="{range.after}px"
  style:overflow-anchor="none"
  {@attach trackGrid}
>
  {#each visible as model, index (model.id)}
    <button
      class="group flex flex-col overflow-hidden rounded-lg border bg-surface-raised text-left transition-colors hover:border-primary {selectedIds.includes(model.id) ? 'border-primary' : 'border-border'}"
      onclick={(e) => onCardClick(e, range.start + index)}
    >
      <div class="relative flex aspect-square items-center justify-center bg-surface">
        <div class="flex h-full w-full items-center justify-center {model.missing_since ? 'opacity-30' : ''}">
          <ModelThumb {model} />
        </div>
        {#if model.missing_since}
          <span class="absolute bottom-2 left-2 rounded bg-surface-overlay px-1.5 py-0.5 text-xs text-warning">File missing</span>
        {/if}
      </div>
      <div class="flex flex-col gap-1 p-2.5">
        <div class="truncate text-sm font-medium" title={model.filename}>{model.filename}</div>
        <div class="flex items-center justify-between text-xs">
          <span class="font-mono uppercase {extColor(model.extension)}">{model.extension}</span>
          <span class="text-muted">{formatBytes(model.size_bytes)}</span>
        </div>
      </div>
    </button>
  {/each}
</div>
