// App updates. Catwalk asks GitHub Releases whether a newer version exists and,
// if the user agrees, downloads it, checks its signature against the public key
// baked into the app, and installs it. Nothing is ever installed without a click.

import { invoke } from "@tauri-apps/api/core";
import { getVersion } from "@tauri-apps/api/app";
import { check, type Update } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";

export const RELEASES_URL = "https://github.com/postblink/Catwalk/releases/latest";

type Phase =
  | "idle"
  | "checking"
  | "current" // checked by hand, nothing newer
  | "available"
  | "downloading"
  | "ready" // installed, waiting for a restart
  | "error";

const AUTO_CHECK_KEY = "catwalk.updates.autoCheck";

export const updater = $state({
  phase: "idle" as Phase,
  currentVersion: "",
  version: "",
  /** 0..1 while downloading, or null when the size isn't known. */
  progress: null as number | null,
  error: "",
  /** False for installs that can't replace themselves (.deb/.rpm, dev builds). */
  canInstall: false,
  /** Keep direct updates disabled until Windows package status is known. */
  fromStore: null as boolean | null,
  autoCheck: readAutoCheck(),
});

let pending: Update | null = null;

function readAutoCheck(): boolean {
  try {
    return localStorage.getItem(AUTO_CHECK_KEY) !== "off";
  } catch {
    return true;
  }
}

export function setAutoCheck(on: boolean) {
  updater.autoCheck = on;
  try {
    localStorage.setItem(AUTO_CHECK_KEY, on ? "on" : "off");
  } catch {
    // The preference just won't stick; checking still works.
  }
}

/** Fraction downloaded, or null when the total size is unknown. */
export function downloadFraction(downloaded: number, total: number | undefined): number | null {
  if (!total || total <= 0) return null;
  return Math.min(1, Math.max(0, downloaded / total));
}

/**
 * Look for a newer release. A background check (`manual: false`) stays silent
 * unless it finds something; a check the user asked for reports every outcome.
 */
export async function checkForUpdate({ manual = false } = {}) {
  if (updater.fromStore !== false) return;
  if (updater.phase === "checking" || updater.phase === "downloading" || updater.phase === "ready") return;
  const before = updater.phase;
  if (manual) updater.phase = "checking";
  updater.error = "";
  try {
    if (!updater.currentVersion) updater.currentVersion = await getVersion();
    updater.canInstall = await invoke<boolean>("can_self_update");
    const found = await check();
    if (found) {
      pending = found;
      updater.version = found.version;
      updater.phase = "available";
    } else if (manual) {
      updater.phase = "current";
    }
  } catch (e) {
    if (manual) {
      updater.error = String(e);
      updater.phase = "error";
    } else {
      // Offline, rate limited, no release published yet: not worth a popup.
      console.warn("[updater] background check failed:", e);
      updater.phase = before;
    }
  }
}

/** Run the background check once at startup, if the user hasn't turned it off. */
export async function checkOnLaunch() {
  updater.fromStore = await invoke<boolean>("is_store_app").catch(() => null);
  if (import.meta.env.DEV || !updater.autoCheck) return;
  await checkForUpdate();
}

export async function installUpdate() {
  if (updater.fromStore !== false || !pending || updater.phase !== "available") return;
  updater.phase = "downloading";
  updater.progress = null;
  updater.error = "";
  let downloaded = 0;
  let total: number | undefined;
  try {
    await pending.downloadAndInstall((event) => {
      if (event.event === "Started") {
        total = event.data.contentLength;
        updater.progress = downloadFraction(0, total);
      } else if (event.event === "Progress") {
        downloaded += event.data.chunkLength;
        updater.progress = downloadFraction(downloaded, total);
      } else if (event.event === "Finished") {
        updater.progress = 1;
      }
    });
    updater.phase = "ready";
  } catch (e) {
    updater.error = String(e);
    updater.phase = "error";
  }
}

export async function restartToFinish() {
  try {
    await relaunch();
  } catch (e) {
    updater.error = `Couldn't restart automatically. Quit and reopen Catwalk to finish updating. (${e})`;
    updater.phase = "error";
  }
}

/** Hide the notice. A found update stays available from "Check for updates". */
export function dismiss() {
  if (updater.phase === "downloading" || updater.phase === "ready") return;
  updater.phase = "idle";
}
