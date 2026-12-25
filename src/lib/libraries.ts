import { invoke } from "@tauri-apps/api/core";
import type { Library } from "$lib/types";

export type LibraryLoad = {
  libraries: Library[];
  /** Why the list couldn't be read, or null when it loaded. */
  error: string | null;
};

/**
 * Ask the backend for the library list without ever rejecting.
 *
 * The call fails when the database couldn't be opened at startup (a damaged
 * file, a full disk, a database written by a newer Catwalk). The window has to
 * be told, or it waits on "Loading…" forever with nothing to explain why.
 */
export async function loadLibraries(): Promise<LibraryLoad> {
  try {
    return { libraries: await invoke<Library[]>("list_libraries"), error: null };
  } catch (e) {
    return { libraries: [], error: e instanceof Error ? e.message : String(e) };
  }
}
