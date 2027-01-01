import { beforeEach, describe, expect, it, vi } from "vitest";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));
vi.mock("./components/DetailPane.svelte", () => ({ default: () => {} }));

import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { render } from "svelte/server";
import LibraryShell from "./components/LibraryShell.svelte";
import { loadLibraries, restoreLibraryAccess } from "./libraries";

const invokeMock = vi.mocked(invoke);
const openMock = vi.mocked(open);

const denied = {
  id: "a", name: "Models", root_path: "/m", created_at: "now",
  root_exists: false, root_silent: false, root_denied: true,
};

describe("restoreLibraryAccess", () => {
  const onRestored = vi.fn(async (_id: string) => {});
  beforeEach(() => {
    invokeMock.mockReset();
    openMock.mockReset();
    onRestored.mockClear();
  });

  it("regrants only the same root, then refreshes the checked library", async () => {
    openMock.mockResolvedValueOnce("/m");
    invokeMock.mockResolvedValueOnce(undefined);
    await restoreLibraryAccess(denied, () => true, onRestored);
    expect(openMock).toHaveBeenCalledWith(expect.objectContaining({ directory: true, multiple: false }));
    expect(invokeMock.mock.calls).toEqual([["relocate_library", { libraryId: "a", rootPath: "/m" }]]);
    expect(onRestored).toHaveBeenCalledExactlyOnceWith("a");
    expect(invokeMock.mock.invocationCallOrder[0]).toBeLessThan(onRestored.mock.invocationCallOrder[0]);
  });

  it.each([[null, undefined], ["/other", "different-folder"]] as const)(
    "does not mutate or refresh after picking %s", async (picked, outcome) => {
      openMock.mockResolvedValueOnce(picked);
      expect(await restoreLibraryAccess(denied, () => true, onRestored)).toBe(outcome);
      expect(invokeMock).not.toHaveBeenCalled();
      expect(onRestored).not.toHaveBeenCalled();
    },
  );

  it("drops the choice if the checked library changes while the picker is open", async () => {
    let current = true;
    openMock.mockImplementationOnce(async () => {
      current = false;
      return "/m";
    });
    await restoreLibraryAccess(denied, () => current, onRestored);
    expect(invokeMock).not.toHaveBeenCalled();
    expect(onRestored).not.toHaveBeenCalled();
  });

  it("keeps the native error without reporting a refresh as successful", async () => {
    openMock.mockResolvedValueOnce("/m");
    invokeMock.mockRejectedValueOnce("Permission denied");
    await expect(restoreLibraryAccess(denied, () => true, onRestored)).rejects.toBe("Permission denied");
    expect(onRestored).not.toHaveBeenCalled();
  });
});

describe("library folder notice", () => {
  it.each([
    ["denied", denied, "doesn't have permission", true, true],
    ["missing", { ...denied, root_denied: false }, "isn't where Catwalk left it", false, true],
    ["silent", { ...denied, root_denied: false, root_silent: true }, "isn't answering", false, false],
  ] as const)("shows the appropriate recovery controls for a %s root", (_state, library, message, restore, find) => {
    const { body } = render(LibraryShell, {
      props: { libraries: [library], scanOnOpen: null, onLibrariesChanged: async () => {} },
    });
    expect(body).toContain(message);
    expect(body.includes("Restore access…")).toBe(restore);
    expect(body.includes("Find folder…")).toBe(find);
  });
});

describe("loadLibraries", () => {
  beforeEach(() => invokeMock.mockReset());

  it("returns the libraries the backend lists", async () => {
    const lib = { ...denied, root_exists: true, root_denied: false };
    invokeMock.mockResolvedValueOnce(null).mockResolvedValueOnce([lib]);
    expect(await loadLibraries()).toEqual({ libraries: [lib], error: null, problem: null });
    expect(invokeMock).toHaveBeenCalledWith("list_libraries");
  });

  // Without a database the app state isn't registered and Tauri rejects every
  // command that needs it, so the reason has to be asked for first.
  it("returns the startup problem without asking for libraries", async () => {
    const problem = { kind: "damaged", detail: "code 26", database: "/d/catwalk.db", backups: [] };
    invokeMock.mockResolvedValueOnce(problem);
    expect(await loadLibraries()).toEqual({ libraries: [], error: null, problem });
    expect(invokeMock).toHaveBeenCalledTimes(1);
  });

  // A rejection would leave the window on "Loading…".
  it("reports a failed call instead of rejecting", async () => {
    invokeMock.mockRejectedValueOnce("state not managed for field `state` on command `list_libraries`");
    const result = await loadLibraries();
    expect(result.libraries).toEqual([]);
    expect(result.error).toMatch(/state not managed/);
  });

  it("uses the message of a thrown Error", async () => {
    invokeMock.mockRejectedValueOnce(new Error("database: disk I/O error"));
    expect((await loadLibraries()).error).toBe("database: disk I/O error");
  });
});

// There is no DOM environment in this project, so the page itself is checked by
// reading its source: it must go through loadLibraries and leave the loading
// state whether or not the call worked.
describe("start page", () => {
  const page = readFileSync(
    fileURLToPath(new URL("../routes/+page.svelte", import.meta.url)),
    "utf8",
  );

  it("loads through loadLibraries and shows a load error", () => {
    expect(page).toMatch(/await loadLibraries\(\)/);
    expect(page).not.toMatch(/invoke<Library\[\]>\("list_libraries"\)/);
    expect(page).toMatch(/\{:else if loadError\}/);
    expect(page).toMatch(/\{:else if problem\}/);
  });
});
