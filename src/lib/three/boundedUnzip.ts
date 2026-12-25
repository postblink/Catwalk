// Size-capped unzip for 3MF previews.
//
// A 3MF is a ZIP, and deflate can expand a few kilobytes into gigabytes. A
// preview inflates entries straight into webview memory, so one hostile or
// corrupt file must not be able to exhaust it, or to keep the parser busy for
// ever. This wraps fflate's unzipSync with four guards:
//
//  0. The archive's directory is walked first, with every read bounded, and the
//     archive is refused if its end records, entry count and entries disagree
//     (checkDirectory below). fflate believes two things a file can lie about:
//     the entry count in a ZIP64 end record, which it loops over without
//     checking that it is still reading directory entries (CVE-2026-142183,
//     fixed in fflate 0.8.4), and, in the 0.8.2 copy three bundles, the
//     presence of a ZIP64 extra field, which it searches for without stopping
//     at the end of the data (CVE-2026-45820, fixed in 0.8.3). A 46-byte file
//     can use either to stall the shared parse worker for minutes or for good.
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

/**
 * Thrown when an archive's directory is inconsistent in a way that could stall
 * the unzipper. It is a {@link ZipLimitError} so that every caller that already
 * refuses an over-limit archive refuses these the same way.
 */
export class ZipFormatError extends ZipLimitError {
  constructor(message: string) {
    super(`3MF archive is damaged: ${message}`);
    this.name = "ZipFormatError";
  }
}

const END_RECORD = 0x06054b50;
const ZIP64_END_RECORD = 0x06064b50;
const ZIP64_LOCATOR = 0x07064b50;
const DIRECTORY_ENTRY = 0x02014b50;
const ZIP64_EXTRA_FIELD = 0x0001;

/**
 * Walk the central directory the way fflate will, but with every read bounded,
 * and return the number of entries it holds. Throws {@link ZipFormatError}
 * unless the end records, the entry count and the entries themselves agree.
 *
 * The walk costs a few reads per entry and can never take more steps than the
 * file has room for 46-byte directory entries, whatever count the file claims.
 * ZIP64 archives are accepted (lib3mf writes every 3MF that way, however
 * small); only inconsistent ones are refused.
 */
function checkDirectory(data: Uint8Array): number {
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  const u16 = (at: number) => view.getUint16(at, true);
  const u32 = (at: number) => view.getUint32(at, true);

  // The end record is the last thing in the file, bar a comment of at most
  // 65535 bytes. Search backwards for it, as fflate does.
  let end = data.length - 22;
  const lowest = Math.max(0, end - 0xffff);
  while (end >= lowest && u32(end) !== END_RECORD) end--;
  if (end < lowest) throw new ZipFormatError("it has no end-of-directory record");

  let count = u16(end + 8);
  if (count === 0) return 0; // fflate returns an empty archive without reading on
  let offset = u32(end + 16);
  let limit = end; // no directory entry may reach past this

  if (end >= 20 && u32(end - 20) === ZIP64_LOCATOR) {
    // ZIP64: the real count and offset are in the ZIP64 end record the locator
    // points at. That record must lie inside the file, ahead of the locator,
    // and must agree with every value the plain end record did not replace by
    // its "see ZIP64" marker (0xffff / 0xffffffff): fflate 0.8.2 and 0.8.3
    // choose between the two records by different rules, and this way both
    // read the same directory that is checked here.
    const record = u32(end - 12);
    if (u32(end - 8) !== 0 || record + 56 > end - 20 || u32(record) !== ZIP64_END_RECORD) {
      throw new ZipFormatError("its ZIP64 locator does not point at a ZIP64 end record");
    }
    const count64 = u32(record + 32);
    const offset64 = u32(record + 48);
    if (
      u32(record + 36) !== 0 ||
      u32(record + 52) !== 0 ||
      (count !== 0xffff && count !== count64) ||
      (offset !== 0xffffffff && offset !== offset64)
    ) {
      throw new ZipFormatError("its two end records disagree");
    }
    count = count64;
    offset = offset64;
    limit = record;
  } else if (count === 0xffff || offset === 0xffffffff) {
    throw new ZipFormatError("it is marked as ZIP64 but has no ZIP64 locator");
  }

  let at = offset;
  for (let i = 0; i < count; i++) {
    if (at + 46 > limit || u32(at) !== DIRECTORY_ENTRY) {
      throw new ZipFormatError(`its directory claims ${count} entries but holds ${i}`);
    }
    const extra = at + 46 + u16(at + 28);
    const extraEnd = extra + u16(at + 30);
    const next = extraEnd + u16(at + 32);
    if (next > limit) {
      throw new ZipFormatError(`directory entry ${i + 1} runs past the end of the directory`);
    }
    if (u32(at + 20) === 0xffffffff) {
      // "The size is in my ZIP64 extra field." fflate 0.8.2 then looks for that
      // field and never gives up, so make sure the same search succeeds, and
      // does so inside this entry.
      let field = extra;
      while (field + 4 <= extraEnd && u16(field) !== ZIP64_EXTRA_FIELD) {
        field += 4 + u16(field + 2);
      }
      if (field + 4 > extraEnd) {
        throw new ZipFormatError(`directory entry ${i + 1} has no ZIP64 size field`);
      }
    }
    at = next;
  }
  return count;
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
 * Throws {@link ZipFormatError} (also a `ZipLimitError`) before unzipping
 * anything when the archive's directory is inconsistent.
 */
export function unzipBounded(
  data: Uint8Array,
  wanted: (name: string) => boolean,
  limits: UnzipLimits = DEFAULT_UNZIP_LIMITS,
): Record<string, Uint8Array> {
  const entries = checkDirectory(data);
  const allowed = new Map<string, number>();
  let total = 0;
  let visited = 0;

  const files = unzipSync(data, {
    filter: (entry: ZipEntryInfo) => {
      // fflate calls this once per directory entry. It has to visit exactly the
      // entries checkDirectory walked; if a later fflate ever reads the
      // directory differently, stop here instead of following it.
      if (++visited > entries) {
        throw new ZipFormatError("its directory holds more entries than it declares");
      }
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
