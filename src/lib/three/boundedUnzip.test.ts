import { describe, it, expect } from "vitest";
// @ts-ignore - three's bundled fflate ships no type declarations
import { zipSync, strToU8 } from "three/examples/jsm/libs/fflate.module.js";
import {
  unzipBounded,
  ZipLimitError,
  ZipFormatError,
  DEFAULT_UNZIP_LIMITS,
  type UnzipLimits,
} from "./boundedUnzip";
import { parse3mf } from "./parse3mfCore";
// @ts-ignore - vendored loader, not type-checked
import { ThreeMFLoader } from "./ThreeMFLoader.js";

const MIB = 1024 * 1024;

const RELS = `<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rel0" Target="/3D/3dmodel.model" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/>
</Relationships>`;

const MODEL = `<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
  <resources>
    <object id="1" type="model">
      <mesh>
        <vertices>
          <vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/><vertex x="0" y="1" z="0"/>
        </vertices>
        <triangles><triangle v1="0" v2="1" v3="2"/></triangles>
      </mesh>
    </object>
  </resources>
  <build><item objectid="1"/></build>
</model>`;

const TINY: UnzipLimits = { modelBytes: 4096, configBytes: 1024, imageBytes: 512, totalBytes: 8192 };

function zip(files: Record<string, Uint8Array>): Uint8Array {
  return zipSync(files) as Uint8Array;
}

function toArrayBuffer(u8: Uint8Array): ArrayBuffer {
  return u8.buffer.slice(u8.byteOffset, u8.byteOffset + u8.byteLength) as ArrayBuffer;
}

/**
 * Rewrite the uncompressed size an archive declares for `name` (in its central
 * directory, which is what readers trust) without touching the data.
 */
function declareSize(archive: Uint8Array, name: string, size: number): Uint8Array {
  const out = archive.slice();
  const dv = new DataView(out.buffer);
  for (let i = 0; i + 46 <= out.length; i++) {
    if (dv.getUint32(i, true) !== 0x02014b50) continue;
    const nameLen = dv.getUint16(i + 28, true);
    const entry = new TextDecoder().decode(out.subarray(i + 46, i + 46 + nameLen));
    if (entry === name) {
      dv.setUint32(i + 24, size, true);
      return out;
    }
  }
  throw new Error(`no central directory entry for ${name}`);
}

const all = () => true;

// --- hostile directories and ZIP64 archives ----------------------------------

const LOCAL_FILE = 0x04034b50;
const END_RECORD = 0x06054b50;
const ZIP64_END_RECORD = 0x06064b50;
const ZIP64_LOCATOR = 0x07064b50;

/** A zeroed buffer with little-endian values written at the given offsets. */
function layout(length: number, fields: [at: number, width: 2 | 4, value: number][]): Uint8Array {
  const out = new Uint8Array(length);
  const dv = new DataView(out.buffer);
  for (const [at, width, value] of fields) {
    if (width === 2) dv.setUint16(at, value, true);
    else dv.setUint32(at, value, true);
  }
  return out;
}

/**
 * 46 bytes. A ZIP64 locator and end record, overlapped with the plain end
 * record, that claim 4,294,967,295 directory entries. Unguarded, fflate 0.8.2
 * and 0.8.3 loop that many times, which takes minutes (CVE-2026-142183).
 */
const COUNT_BOMB = layout(46, [
  [0, 4, LOCAL_FILE], // the scanner only indexes a .3mf that starts like a ZIP
  [4, 4, ZIP64_LOCATOR], // sits 20 bytes before the end record
  [8, 4, ZIP64_END_RECORD],
  [12, 4, 8], // locator: "the ZIP64 end record is at offset 8"
  [24, 4, END_RECORD],
  [32, 2, 0xffff], // entry count: "see ZIP64"
  [40, 4, 0xffffffff], // directory offset: "see ZIP64"; read from offset 8 it is the ZIP64 entry count
]);

/**
 * 46 bytes. One directory "entry" whose compressed size says "see my ZIP64
 * extra field" and which has none. Unguarded, fflate 0.8.2 searches for that
 * field and never returns (CVE-2026-45820).
 */
const ENDLESS_SEARCH = layout(46, [
  [0, 4, LOCAL_FILE],
  [4, 4, ZIP64_END_RECORD],
  [12, 4, 4], // "the ZIP64 end record is at offset 4"
  [20, 4, 0xffffffff], // compressed size of the entry fflate 0.8.2 reads at offset 0
  [24, 4, END_RECORD],
  [32, 2, 0xffff], // entry count: "see ZIP64"
  [36, 4, 1], // ZIP64 entry count: one
]);

/**
 * Re-express an ordinary archive with ZIP64 records, the two ways real writers
 * do it:
 *  - "lib3mf": every directory entry carries 0xffffffff sizes and offset plus a
 *    ZIP64 extra field holding the real values, and the plain end record's
 *    directory offset is 0xffffffff. lib3mf writes every 3MF like this, however
 *    small.
 *  - "miniz": the entries stay as they are; a ZIP64 end record and locator are
 *    added and the plain end record keeps its real values.
 * `claimedEntries` overrides the entry count the ZIP64 end record declares.
 */
function toZip64(
  archive: Uint8Array,
  style: "lib3mf" | "miniz",
  claimedEntries?: number,
): Uint8Array {
  const src = new DataView(archive.buffer, archive.byteOffset, archive.byteLength);
  const end = archive.length - 22;
  const count = src.getUint16(end + 10, true);
  const dirStart = src.getUint32(end + 16, true);

  const entries: Uint8Array[] = [];
  let at = dirStart;
  for (let i = 0; i < count; i++) {
    const fixed = 46 + src.getUint16(at + 28, true) + src.getUint16(at + 30, true);
    const length = fixed + src.getUint16(at + 32, true);
    let entry = archive.slice(at, at + length);
    if (style === "lib3mf") {
      const grown = new Uint8Array(length + 28);
      grown.set(entry.subarray(0, fixed), 0);
      grown.set(entry.subarray(fixed), fixed + 28);
      const dv = new DataView(grown.buffer);
      dv.setUint16(fixed, 0x0001, true); // ZIP64 extra field: id, length, three 64-bit values
      dv.setUint16(fixed + 2, 24, true);
      dv.setUint32(fixed + 4, src.getUint32(at + 24, true), true); // uncompressed size
      dv.setUint32(fixed + 12, src.getUint32(at + 20, true), true); // compressed size
      dv.setUint32(fixed + 20, src.getUint32(at + 42, true), true); // local header offset
      dv.setUint32(20, 0xffffffff, true);
      dv.setUint32(24, 0xffffffff, true);
      dv.setUint16(30, src.getUint16(at + 30, true) + 28, true);
      dv.setUint32(42, 0xffffffff, true);
      entry = grown;
    }
    entries.push(entry);
    at += length;
  }

  const dirSize = entries.reduce((sum, entry) => sum + entry.length, 0);
  const out = new Uint8Array(dirStart + dirSize + 56 + 20 + 22);
  out.set(archive.subarray(0, dirStart), 0);
  let record = dirStart;
  for (const entry of entries) {
    out.set(entry, record);
    record += entry.length;
  }
  const dv = new DataView(out.buffer);
  const entries64 = claimedEntries ?? count;
  dv.setUint32(record, ZIP64_END_RECORD, true);
  dv.setUint32(record + 4, 44, true); // size of the rest of this record
  dv.setUint16(record + 12, 45, true);
  dv.setUint16(record + 14, 45, true);
  dv.setUint32(record + 24, entries64, true);
  dv.setUint32(record + 32, entries64, true);
  dv.setUint32(record + 40, dirSize, true);
  dv.setUint32(record + 48, dirStart, true);
  dv.setUint32(record + 56, ZIP64_LOCATOR, true);
  dv.setUint32(record + 64, record, true); // where the ZIP64 end record is
  dv.setUint32(record + 72, 1, true); // one disk
  const plainEnd = record + 76;
  const count16 = claimedEntries === undefined ? count : 0xffff;
  dv.setUint32(plainEnd, END_RECORD, true);
  dv.setUint16(plainEnd + 8, count16, true);
  dv.setUint16(plainEnd + 10, count16, true);
  dv.setUint32(plainEnd + 12, dirSize, true);
  dv.setUint32(plainEnd + 16, style === "lib3mf" ? 0xffffffff : dirStart, true);
  return out;
}

/** Overwrite one little-endian 32-bit value in a copy of `archive`. */
function patch32(archive: Uint8Array, at: number, value: number): Uint8Array {
  const out = archive.slice();
  new DataView(out.buffer).setUint32(at, value, true);
  return out;
}

/** Offset of the first central directory entry of an archive toZip64 produced. */
function firstEntryOf(zip64: Uint8Array): number {
  const dv = new DataView(zip64.buffer);
  return dv.getUint32(zip64.length - 22 - 20 - 56 + 48, true);
}

/**
 * Generous on purpose. Refusing a hostile directory takes microseconds; without
 * the check the same inputs take minutes or never return, so if this file ever
 * hangs, unzipBounded has stopped checking the directory.
 */
const AT_ONCE_MS = 1000;

/** Run `fn`, which must throw a ZipFormatError, and return how long that took. */
function refusedIn(fn: () => unknown): number {
  const started = performance.now();
  expect(fn).toThrow(ZipFormatError);
  return performance.now() - started;
}

describe("unzipBounded", () => {
  it("returns the wanted entries of an ordinary archive", () => {
    const archive = zip({ "_rels/.rels": strToU8(RELS), "3D/3dmodel.model": strToU8(MODEL) });
    const files = unzipBounded(archive, all);
    expect(new TextDecoder().decode(files["3D/3dmodel.model"])).toBe(MODEL);
    expect(Object.keys(files).sort()).toEqual(["3D/3dmodel.model", "_rels/.rels"]);
  });

  it("rejects an entry whose declared size is over the cap for its kind", () => {
    const cases: [string, number][] = [
      ["3D/3dmodel.model", TINY.modelBytes],
      ["Metadata/project_settings.config", TINY.configBytes],
      ["3D/Textures/skin.png", TINY.imageBytes],
    ];
    for (const [name, cap] of cases) {
      const fits = zip({ [name]: new Uint8Array(cap) });
      expect(unzipBounded(fits, all, TINY)[name].byteLength).toBe(cap);

      const over = zip({ [name]: new Uint8Array(cap + 1) });
      expect(() => unzipBounded(over, all, TINY)).toThrow(ZipLimitError);
    }
  });

  it("rejects an archive whose entries add up past the total cap", () => {
    const part = new Uint8Array(TINY.modelBytes);
    const archive = zip({ "3D/a.model": part, "3D/b.model": part, "3D/c.model": part });
    expect(() => unzipBounded(archive, all, TINY)).toThrow(/too large to preview/);
  });

  it("bounds stored (uncompressed) entries by the bytes actually copied", () => {
    const stored = zipSync({ "3D/3dmodel.model": new Uint8Array(TINY.modelBytes + 1) }, { level: 0 });
    // Even when the header understates the size, the stored bytes are counted.
    const lying = declareSize(stored, "3D/3dmodel.model", 16);
    expect(() => unzipBounded(lying, all, TINY)).toThrow(ZipLimitError);
  });

  it("never inflates entries the caller did not ask for", () => {
    const archive = zip({
      "3D/3dmodel.model": strToU8(MODEL),
      "Metadata/plate_1.gcode": new Uint8Array(TINY.totalBytes * 4),
    });
    const files = unzipBounded(archive, (name) => name.endsWith(".model"), TINY);
    expect(Object.keys(files)).toEqual(["3D/3dmodel.model"]);
  });

  it("stops at the declared size when an entry inflates further than it claims", () => {
    // 4 MiB of zeros deflates to a few KB; the header is forged to claim 64 bytes.
    const honest = zip({ "3D/3dmodel.model": new Uint8Array(4 * MIB) });
    expect(honest.byteLength).toBeLessThan(64 * 1024);
    const lying = declareSize(honest, "3D/3dmodel.model", 64);

    const files = unzipBounded(lying, all, TINY);
    expect(files["3D/3dmodel.model"].byteLength).toBeLessThanOrEqual(64);
    expect(files["3D/3dmodel.model"].buffer.byteLength).toBeLessThanOrEqual(64);
  });

  it("uses the same per-entry caps as the indexer", () => {
    expect(DEFAULT_UNZIP_LIMITS.modelBytes).toBe(512 * MIB);
    expect(DEFAULT_UNZIP_LIMITS.configBytes).toBe(64 * MIB);
    expect(DEFAULT_UNZIP_LIMITS.imageBytes).toBe(32 * MIB);
  });
});

describe("3MF preview parsers", () => {
  const good = zip({ "_rels/.rels": strToU8(RELS), "3D/3dmodel.model": strToU8(MODEL) });

  it("parse3mf fails with a clear error instead of inflating an oversized model", () => {
    expect(parse3mf(toArrayBuffer(good)).supported).toBe(true);

    const limits: UnzipLimits = { ...TINY, modelBytes: MODEL.length - 1 };
    expect(() => parse3mf(toArrayBuffer(good), limits)).toThrow(ZipLimitError);
    expect(() => parse3mf(toArrayBuffer(good), limits)).toThrow(/too large to preview/);
  });

  it("parse3mf refuses a model that declares more than the default cap", () => {
    const bomb = declareSize(good, "3D/3dmodel.model", DEFAULT_UNZIP_LIMITS.modelBytes + 1);
    expect(() => parse3mf(toArrayBuffer(bomb))).toThrow(ZipLimitError);
  });

  it("parse3mf ignores oversized entries it never reads", () => {
    const archive = zip({
      "_rels/.rels": strToU8(RELS),
      "3D/3dmodel.model": strToU8(MODEL),
      "Metadata/plate_1.gcode": new Uint8Array(TINY.totalBytes * 4),
      "Auxiliaries/photo.png": new Uint8Array(TINY.imageBytes * 4),
    });
    const result = parse3mf(toArrayBuffer(archive), TINY);
    expect(result.supported).toBe(true);
    expect(result.meshes).toHaveLength(1);
  });

  it("the full loader refuses an oversized model the same way", () => {
    const bomb = declareSize(good, "3D/3dmodel.model", DEFAULT_UNZIP_LIMITS.modelBytes + 1);
    expect(() => new ThreeMFLoader().parse(toArrayBuffer(bomb))).toThrow(ZipLimitError);

    const texture = zip({
      "_rels/.rels": strToU8(RELS),
      "3D/3dmodel.model": strToU8(MODEL),
      "3D/Textures/skin.png": new Uint8Array(16),
    });
    const bigTexture = declareSize(texture, "3D/Textures/skin.png", DEFAULT_UNZIP_LIMITS.imageBytes + 1);
    expect(() => new ThreeMFLoader().parse(toArrayBuffer(bigTexture))).toThrow(/too large to preview/);
  });

  it("both parsers refuse a hostile directory instead of hanging", () => {
    for (const hostile of [COUNT_BOMB, ENDLESS_SEARCH]) {
      expect(refusedIn(() => parse3mf(toArrayBuffer(hostile)))).toBeLessThan(AT_ONCE_MS);
      expect(refusedIn(() => new ThreeMFLoader().parse(toArrayBuffer(hostile)))).toBeLessThan(
        AT_ONCE_MS,
      );
    }
  });

  it("parse3mf still reads a ZIP64 3MF", () => {
    for (const style of ["lib3mf", "miniz"] as const) {
      const result = parse3mf(toArrayBuffer(toZip64(good, style)));
      expect(result.supported).toBe(true);
      expect(result.meshes).toHaveLength(1);
    }
  });
});

describe("unzipBounded directory check", () => {
  const good = zip({ "_rels/.rels": strToU8(RELS), "3D/3dmodel.model": strToU8(MODEL) });
  const single = zip({ "3D/3dmodel.model": strToU8(MODEL) });

  it("refuses a 46-byte archive that claims four billion entries, at once", () => {
    expect(COUNT_BOMB.byteLength).toBe(46);
    expect(refusedIn(() => unzipBounded(COUNT_BOMB, all))).toBeLessThan(AT_ONCE_MS);
    expect(() => unzipBounded(COUNT_BOMB, all)).toThrow(/ZIP64 locator does not point/);
  });

  it("refuses a 46-byte archive that would make fflate search for ever, at once", () => {
    expect(ENDLESS_SEARCH.byteLength).toBe(46);
    expect(refusedIn(() => unzipBounded(ENDLESS_SEARCH, all))).toBeLessThan(AT_ONCE_MS);
    expect(() => unzipBounded(ENDLESS_SEARCH, all)).toThrow(/no ZIP64 locator/);
  });

  it("reports a refused directory as a ZipLimitError, so callers treat it alike", () => {
    expect(() => unzipBounded(COUNT_BOMB, all)).toThrow(ZipLimitError);
    expect(() => unzipBounded(COUNT_BOMB, all)).toThrow(/^3MF archive is damaged: /);
  });

  it("refuses a well-formed ZIP64 archive whose end record overstates the entry count", () => {
    for (const style of ["lib3mf", "miniz"] as const) {
      const lying = toZip64(good, style, 0xffffffff);
      expect(refusedIn(() => unzipBounded(lying, all))).toBeLessThan(AT_ONCE_MS);
      expect(() => unzipBounded(lying, all)).toThrow(/claims 4294967295 entries but holds 2/);
    }
  });

  it("refuses a size marked 'see ZIP64' that has no ZIP64 field to look in", () => {
    // The layout the endless search was first reproduced with: honest count,
    // ZIP64 end records, and one entry whose compressed size is the marker.
    const zip64 = toZip64(single, "miniz");
    const marked = patch32(
      patch32(zip64, zip64.length - 22 + 16, 0xffffffff), // plain end record: offset "see ZIP64"
      firstEntryOf(zip64) + 20, // the entry's compressed size
      0xffffffff,
    );
    expect(refusedIn(() => unzipBounded(marked, all))).toBeLessThan(AT_ONCE_MS);
    expect(() => unzipBounded(marked, all)).toThrow(/entry 1 has no ZIP64 size field/);
  });

  it("refuses a plain end record that claims more entries than the directory holds", () => {
    const end = single.length - 22;
    const claim = (entries: number) => {
      const out = single.slice();
      const dv = new DataView(out.buffer);
      dv.setUint16(end + 8, entries, true);
      dv.setUint16(end + 10, entries, true);
      return out;
    };
    expect(() => unzipBounded(claim(1000), all)).toThrow(/claims 1000 entries but holds 1/);
    // 65535 is the "see ZIP64" marker, and there are no ZIP64 records here.
    expect(() => unzipBounded(claim(0xffff), all)).toThrow(/no ZIP64 locator/);
  });

  it("refuses end records that disagree with each other", () => {
    const zip64 = toZip64(good, "miniz");
    const record = zip64.length - 22 - 20 - 56;
    expect(() => unzipBounded(patch32(zip64, record + 32, 1), all)).toThrow(/end records disagree/);
    expect(() => unzipBounded(patch32(zip64, record + 48, 0), all)).toThrow(/end records disagree/);
    // A locator that points past the end of the file.
    expect(() => unzipBounded(patch32(zip64, zip64.length - 22 - 12, 0x7fffffff), all)).toThrow(
      /ZIP64 locator does not point/,
    );
  });

  it("refuses data that is not a ZIP archive at all", () => {
    for (const junk of [new Uint8Array(0), new Uint8Array(21), strToU8("not a zip"), new Uint8Array(70000)]) {
      expect(() => unzipBounded(junk, all)).toThrow(/no end-of-directory record/);
    }
  });

  it("refuses a directory entry that runs past the end of the directory", () => {
    // The only entry now claims a 65535-byte name.
    const end = single.length - 22;
    const dirStart = new DataView(single.buffer).getUint32(end + 16, true);
    const out = single.slice();
    new DataView(out.buffer).setUint16(dirStart + 28, 0xffff, true);
    expect(() => unzipBounded(out, all)).toThrow(/entry 1 runs past the end of the directory/);
  });

  it("still opens ZIP64 archives, as lib3mf and miniz write them", () => {
    const plain = unzipBounded(good, all);
    for (const style of ["lib3mf", "miniz"] as const) {
      const files = unzipBounded(toZip64(good, style), all);
      expect(Object.keys(files).sort()).toEqual(["3D/3dmodel.model", "_rels/.rels"]);
      expect(files["3D/3dmodel.model"]).toEqual(plain["3D/3dmodel.model"]);
      expect(files["_rels/.rels"]).toEqual(plain["_rels/.rels"]);
    }
  });

  it("still opens archives with comments and extra fields, and an empty one", () => {
    // A comment and an extra field on the entry itself.
    const decorated = zipSync(
      { "3D/3dmodel.model": strToU8(MODEL) },
      { comment: "plate 1", extra: { 0xcafe: strToU8("made by a test") } },
    ) as Uint8Array;
    expect(new TextDecoder().decode(unzipBounded(decorated, all)["3D/3dmodel.model"])).toBe(MODEL);

    // An archive comment after the end record, which is searched for backwards.
    const note = strToU8("sliced on a Tuesday");
    const commented = new Uint8Array(single.length + note.length);
    commented.set(single);
    commented.set(note, single.length);
    new DataView(commented.buffer).setUint16(single.length - 22 + 20, note.length, true);
    expect(new TextDecoder().decode(unzipBounded(commented, all)["3D/3dmodel.model"])).toBe(MODEL);

    expect(unzipBounded(zip({}), all)).toEqual({});
  });

  it("still applies the size caps to a ZIP64 archive", () => {
    const big = zip({ "3D/3dmodel.model": new Uint8Array(TINY.modelBytes + 1) });
    for (const style of ["lib3mf", "miniz"] as const) {
      expect(() => unzipBounded(toZip64(big, style), all, TINY)).toThrow(/too large to preview/);
    }
  });
});
