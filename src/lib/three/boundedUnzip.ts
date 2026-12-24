// Size-capped unzip for 3MF previews.
//
// A 3MF is a ZIP, and deflate can expand a few kilobytes into gigabytes. A
// preview inflates entries straight into webview memory, so one hostile or
// corrupt file must not be able to exhaust it. This wraps fflate's unzipSync
// with three guards:
//
//  1. Only the entries the caller asks for are inflated. Everything else in the
//     archive (sliced G-code, plate renders, attachments) is never touched.
//  2. Each wanted entry's declared size is checked against a cap for its kind,
//     and the running total against an overall cap, before any allocation.
//  3. Declared sizes can lie. fflate inflates each entry into a buffer of
//     exactly its declared size and never grows it, so an entry that claims to
//     be small but expands further is cut off at the size that was just
//     checked. The result is re-checked here so a change in that behaviour
//     fails loudly instead of quietly lifting the bound.
//
// The per-kind caps match the ones the Rust indexer uses for the same entries
// (src-tauri/src/parsers/threemf.rs).

// @ts-ignore - three's bundled fflate ships no type declarations
import { unzipSync } from "three/examples/jsm/libs/fflate.module.js";

const MIB = 1024 * 1024;

export interface UnzipLimits {
  /** A `.model` document (mesh XML). */
  modelBytes: number;
  /** Slicer config, relationships and any other text part. */
  configBytes: number;
  /** An embedded image (textures, previews). */
  imageBytes: number;
  /** Everything inflated from one archive, added together. */
  totalBytes: number;
}

export const DEFAULT_UNZIP_LIMITS: UnzipLimits = {
  modelBytes: 512 * MIB,
  configBytes: 64 * MIB,
  imageBytes: 32 * MIB,
  totalBytes: 1024 * MIB,
};

/** Thrown when an archive asks for more memory than a preview is allowed. */
export class ZipLimitError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "ZipLimitError";
  }
}

const IMAGE_ENTRY = /\.(png|jpe?g|gif|bmp|webp|tga)$/i;

function limitFor(name: string, limits: UnzipLimits): number {
  if (/\.model$/i.test(name)) return limits.modelBytes;
  if (IMAGE_ENTRY.test(name) || /^3D\/Textures?\//i.test(name)) return limits.imageBytes;
  return limits.configBytes;
}

function formatSize(bytes: number): string {
  return bytes >= MIB ? `${(bytes / MIB).toFixed(0)} MiB` : `${bytes} bytes`;
}

interface ZipEntryInfo {
  name: string;
  /** Compressed size. */
  size: number;
  /** Declared uncompressed size. */
  originalSize: number;
  compression: number;
}

/**
 * Unzip the entries `wanted` selects, refusing to inflate past `limits`.
 * Throws {@link ZipLimitError} when a wanted entry (or the sum of them) is over
 * its cap; entries that are not wanted are skipped without being inflated.
 */
export function unzipBounded(
  data: Uint8Array,
  wanted: (name: string) => boolean,
  limits: UnzipLimits = DEFAULT_UNZIP_LIMITS,
): Record<string, Uint8Array> {
  const allowed = new Map<string, number>();
  let total = 0;

  const files = unzipSync(data, {
    filter: (entry: ZipEntryInfo) => {
      if (!wanted(entry.name)) return false;
      // A stored entry is copied at its compressed size, so bound that too.
      const size = Math.max(entry.originalSize, entry.compression === 0 ? entry.size : 0);
      const limit = limitFor(entry.name, limits);
      if (!(size <= limit)) {
        throw new ZipLimitError(
          `3MF part "${entry.name}" is too large to preview ` +
            `(${formatSize(size)}, limit ${formatSize(limit)})`,
        );
      }
      total += size;
      if (total > limits.totalBytes) {
        throw new ZipLimitError(
          `3MF is too large to preview (over ${formatSize(limits.totalBytes)} unpacked)`,
        );
      }
      allowed.set(entry.name, size);
      return true;
    },
  }) as Record<string, Uint8Array>;

  for (const [name, bytes] of Object.entries(files)) {
    const size = allowed.get(name);
    if (size === undefined || bytes.byteLength > size) {
      throw new ZipLimitError(`3MF part "${name}" unpacked larger than its header claims`);
    }
  }
  return files;
}
