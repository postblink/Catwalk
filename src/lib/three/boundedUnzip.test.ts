import { describe, it, expect } from "vitest";
// @ts-ignore - three's bundled fflate ships no type declarations
import { zipSync, strToU8 } from "three/examples/jsm/libs/fflate.module.js";
import {
  unzipBounded,
  ZipLimitError,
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
});
