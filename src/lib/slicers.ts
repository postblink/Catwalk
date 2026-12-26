import type { Slicer } from "$lib/types";

const LAST_USED_KEY = "catwalk.slicer.last";

/** The slicer to put on the button: the last one used, or the first one found. */
export function preferredSlicer(slicers: Slicer[], lastUsed: string | null): Slicer | null {
  return slicers.find((s) => s.id === lastUsed) ?? slicers[0] ?? null;
}

export function lastUsedSlicer(): string | null {
  try {
    return localStorage.getItem(LAST_USED_KEY);
  } catch {
    return null;
  }
}

export function rememberSlicer(id: string) {
  try {
    localStorage.setItem(LAST_USED_KEY, id);
  } catch {
    // Storage is unavailable: the first slicer is offered again next time.
  }
}
