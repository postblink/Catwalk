import { describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/app", () => ({ getVersion: vi.fn() }));
vi.mock("@tauri-apps/plugin-updater", () => ({ check: vi.fn() }));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: vi.fn() }));

import { downloadFraction } from "./updater.svelte";

describe("downloadFraction", () => {
  it("is null when the server doesn't report a size", () => {
    expect(downloadFraction(500, undefined)).toBeNull();
    expect(downloadFraction(500, 0)).toBeNull();
  });

  it("reports progress as a clamped fraction", () => {
    expect(downloadFraction(0, 200)).toBe(0);
    expect(downloadFraction(50, 200)).toBe(0.25);
    expect(downloadFraction(250, 200)).toBe(1);
  });
});
