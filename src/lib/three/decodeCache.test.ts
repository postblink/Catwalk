import { describe, it, expect } from "vitest";
import { serializeDecode, deserializeDecode, decodePreview } from "./decodeCache";
import type { MeshBuffers } from "./parse3mfCore";

function defaultMesh(): MeshBuffers {
  return {
    kind: "default",
    positions: new Float32Array([0, 0, 0, 1, 0, 0, 0, 1, 0]),
    normals: new Float32Array([0, 0, 1, 0, 0, 1, 0, 0, 1]),
    colors: null,
    index: new Uint32Array([0, 1, 2]),
  };
}

function paintedMesh(): MeshBuffers {
  return {
    kind: "painted",
    positions: new Float32Array([1, 2, 3, 4, 5, 6, 7, 8, 9]),
    normals: new Float32Array([0, 1, 0, 0, 1, 0, 0, 1, 0]),
    colors: new Float32Array([1, 0, 0, 0, 1, 0, 0, 0, 1]),
    index: null,
  };
}

function expectMeshEqual(a: MeshBuffers, b: MeshBuffers) {
  expect(a.kind).toBe(b.kind);
  expect(Array.from(a.positions)).toEqual(Array.from(b.positions));
  expect(Array.from(a.normals)).toEqual(Array.from(b.normals));
  expect(a.colors ? Array.from(a.colors) : null).toEqual(b.colors ? Array.from(b.colors) : null);
  expect(a.index ? Array.from(a.index) : null).toEqual(b.index ? Array.from(b.index) : null);
}

describe("decodeCache serialize/deserialize", () => {
  it("round-trips a plain indexed mesh (no colors)", () => {
    const src = [defaultMesh()];
    const out = deserializeDecode(serializeDecode(src));
    expect(out).toHaveLength(1);
    expectMeshEqual(out[0], src[0]);
    expect(out[0].colors).toBeNull();
    expect(out[0].index).not.toBeNull();
  });

  it("round-trips a painted mesh (colors, no index)", () => {
    const src = [paintedMesh()];
    const out = deserializeDecode(serializeDecode(src));
    expectMeshEqual(out[0], src[0]);
    expect(out[0].colors).not.toBeNull();
    expect(out[0].index).toBeNull();
  });

  it("round-trips multiple mixed meshes preserving order", () => {
    const src = [defaultMesh(), paintedMesh(), defaultMesh()];
    const out = deserializeDecode(serializeDecode(src));
    expect(out).toHaveLength(3);
    src.forEach((m, i) => expectMeshEqual(out[i], m));
  });

  it("rejects an oversized cache entry before copying its mesh data", () => {
    // Model a large assembly without allocating a second geometry buffer in the test.
    const mesh = defaultMesh();
    Object.defineProperty(mesh.positions, "byteLength", { value: 96 * 1024 * 1024 });
    Object.defineProperty(mesh.positions, "buffer", { get() { throw new Error("copied"); } });
    expect(() => serializeDecode([mesh], null)).toThrow(/cache limit/);
  });

  it("round-trips an empty mesh list", () => {
    const out = deserializeDecode(serializeDecode([]));
    expect(out).toEqual([]);
  });

  it("preserves sparse plate IDs across restarts and distinguishes old aggregate caches", () => {
    const meshes = [defaultMesh(), paintedMesh(), defaultMesh()];
    const plates = [{ plateId: 2, meshIndices: [0, 2] }, { plateId: 9, meshIndices: [1] }];
    const blob = serializeDecode(meshes, plates);
    expect(new TextDecoder().decode(blob.slice(0, 4))).toBe("CWD2");
    expect(decodePreview(blob)).toEqual({ meshes, plateMembership: plates });
    expect(decodePreview(serializeDecode(meshes)).plateMembership).toBeUndefined();
    expect(decodePreview(serializeDecode(meshes, null)).plateMembership).toBeNull();
    expect(() => decodePreview(blob.slice(0, -1))).toThrow(/truncated/);
    new DataView(blob).setFloat64(8 + 20, NaN, true);
    expect(() => decodePreview(blob)).toThrow(/plate/);
  });

  it("writes the CWD1 magic header", () => {
    const bytes = new Uint8Array(serializeDecode([defaultMesh()]));
    expect(Array.from(bytes.slice(0, 4))).toEqual([0x43, 0x57, 0x44, 0x31]);
  });

  it("rejects a blob with a bad magic header", () => {
    const bad = new Uint8Array([1, 2, 3, 4, 0, 0, 0, 0]).buffer;
    expect(() => deserializeDecode(bad)).toThrow(/magic/i);
  });

  // A cache file cut short (the app quit or the disk filled mid-write) keeps a
  // valid header. It has to be rejected so the model is parsed again, rather
  // than drawn from whatever part of the geometry made it to disk.
  it("rejects a blob whose data section is cut short", () => {
    const full = serializeDecode([defaultMesh(), paintedMesh()]);
    for (const cut of [4, 12, 36, 72]) {
      const truncated = full.slice(0, full.byteLength - cut);
      expect(() => deserializeDecode(truncated)).toThrow(/truncated/i);
    }
  });

  it("rejects a blob whose header claims more meshes than it holds", () => {
    const blob = serializeDecode([defaultMesh()]);
    new DataView(blob).setUint32(4, 0xffffffff, true);
    expect(() => deserializeDecode(blob)).toThrow(/truncated/i);
  });

  it("returns independent buffers not aliasing the source blob", () => {
    const blob = serializeDecode([defaultMesh()]);
    const out = deserializeDecode(blob);
    // Mutating the decoded array must not touch the original blob bytes.
    out[0].positions[0] = 999;
    const reparsed = deserializeDecode(blob);
    expect(reparsed[0].positions[0]).toBe(0);
  });
});
