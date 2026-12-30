import { describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/app", () => ({ getVersion: vi.fn() }));
vi.mock("@tauri-apps/plugin-updater", () => ({ check: vi.fn() }));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: vi.fn() }));

import { invoke } from "@tauri-apps/api/core";
import { check } from "@tauri-apps/plugin-updater";
import { checkForUpdate, checkOnLaunch, downloadFraction, updater } from "./updater.svelte";

it("only checks GitHub after confirming a direct install", async () => {
  await checkForUpdate({ manual: true });
  expect(check).not.toHaveBeenCalled();
  vi.mocked(invoke).mockRejectedValueOnce(new Error("package status unavailable"));
  await checkOnLaunch();
  await checkForUpdate({ manual: true });
  expect(check).not.toHaveBeenCalled();
  vi.mocked(invoke).mockResolvedValueOnce(true);
  await checkOnLaunch();
  await checkForUpdate({ manual: true });
  expect(check).not.toHaveBeenCalled();
  vi.mocked(invoke).mockResolvedValueOnce(false);
  await checkOnLaunch();
  await checkForUpdate({ manual: true });
  expect(check).toHaveBeenCalledTimes(1);
  expect(updater.fromStore).toBe(false);
});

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
