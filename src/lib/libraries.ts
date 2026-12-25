import { invoke } from "@tauri-apps/api/core";
import type { Library, StartupProblem } from "$lib/types";

export type LibraryLoad = {
  libraries: Library[];
  /** Why the list couldn't be read, or null when it loaded. */
  error: string | null;
  /** Set when the database itself couldn't be opened. */
  problem: StartupProblem | null;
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
    const problem = await invoke<StartupProblem | null>("startup_problem");
    if (problem) return { libraries: [], error: null, problem };
    return { libraries: await invoke<Library[]>("list_libraries"), error: null, problem: null };
  } catch (e) {
    return { libraries: [], error: e instanceof Error ? e.message : String(e), problem: null };
  }
}
