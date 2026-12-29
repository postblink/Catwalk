import { beforeEach, describe, expect, it, vi } from "vitest";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { invoke } from "@tauri-apps/api/core";
import { loadLibraries } from "./libraries";

const invokeMock = vi.mocked(invoke);

describe("loadLibraries", () => {
  beforeEach(() => invokeMock.mockReset());

  it("returns the libraries the backend lists", async () => {
    const lib = { id: "a", name: "Models", root_path: "/m", created_at: "now", root_exists: true, root_silent: false };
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
