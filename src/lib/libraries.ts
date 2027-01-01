import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import type { Library, StartupProblem } from "$lib/types";

/** Re-select the existing folder, not a relocation to a different folder. */
export async function restoreLibraryAccess(
  { id: libraryId, name, root_path: currentRoot }: Library,
  isCurrent: () => boolean,
  onRestored: (libraryId: string) => Promise<void>,
) {
  const rootPath = await open({ directory: true, multiple: false, title: `Select the existing folder for ${name}` });
  if (typeof rootPath !== "string" || !isCurrent()) return;
  if (rootPath !== currentRoot) return "different-folder";
  await invoke("relocate_library", { libraryId, rootPath });
  await onRestored(libraryId);
}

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
