import { describe, it, expect, vi } from "vitest";

// unzipBounded first walks the ZIP directory itself (covered in
// boundedUnzip.test.ts). That walk mirrors how fflate reads a directory, so it
// could fall out of step with a later fflate. This file covers the second line
// of defence, which mirrors nothing: unzipBounded counts fflate's visits and
// stops it once it has visited more entries than the checked directory holds.
// fflate's unzipper is replaced here by one that visits a million entries of a
// two-entry archive.
const visits = vi.hoisted(() => ({ made: 0 }));

vi.mock("three/examples/jsm/libs/fflate.module.js", async (importOriginal) => {
  const real = await importOriginal<Record<string, unknown>>();
  return {
    ...real,
    unzipSync: (_data: Uint8Array, opts: { filter: (entry: object) => boolean }) => {
      for (let i = 0; i < 1_000_000; i++) {
        visits.made++;
        opts.filter({ name: `phantom-${i}`, size: 0, originalSize: 0, compression: 0 });
      }
      return {};
    },
  };
});

// @ts-ignore - three's bundled fflate ships no type declarations
import { zipSync } from "three/examples/jsm/libs/fflate.module.js";
import { unzipBounded, ZipFormatError } from "./boundedUnzip";

describe("unzipBounded with an unzipper that over-reads the directory", () => {
  it("stops it after the entries the directory really holds", () => {
    const archive = zipSync({ a: new Uint8Array(1), b: new Uint8Array(1) }) as Uint8Array;
    expect(() => unzipBounded(archive, () => false)).toThrow(ZipFormatError);
    expect(visits.made).toBe(3); // two real entries, then the visit that was refused
  });
});
