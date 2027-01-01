import { describe, expect, it } from "vitest";
import { twoPlate3mf } from "./fixtures/twoPlate3mf";
import { parse3mf } from "./parse3mfCore";

const expectedOrigins = [0, 260] as const;

function parseBuild() {
  const result = parse3mf(twoPlate3mf());
  expect(result.supported, result.reason).toBe(true);
  return result.meshes;
}

function xCoordinates(positions: Float32Array) {
  return positions.filter((_, index) => index % 3 === 0);
}

describe("3MF fidelity — two-plate project", () => {
  it("retains both build instances at their source offsets", () => {
    const meshes = parseBuild();
    expect(meshes).toHaveLength(2);
    const bounds = meshes.map(({ positions }) => {
      // A painted tetrahedron has four triangles with three XYZ corners each.
      expect(positions).toHaveLength(36);
      const x = xCoordinates(positions);
      return [Math.min(...x), Math.max(...x)];
    }).sort((a, b) => a[0] - b[0]);
    expect(bounds).toEqual(expectedOrigins.map((x) => [x, x + 2]));
  });

  it("keeps each instance's painted filament color in linear RGB", () => {
    const meshes = parseBuild();
    // Linear sRGB for #804020 and #4080C0 respectively; midtones detect a
    // missing sRGB conversion in a way pure primaries cannot.
    const expected = [[0.2158605, 0.0512695, 0.0144438], [0.0512695, 0.2158605, 0.5271151]];
    for (const [i, x] of expectedOrigins.entries()) {
      const mesh = meshes.find(({ positions }) => Math.min(...xCoordinates(positions)) === x);
      expect(mesh?.kind).toBe("painted");
      const colors = mesh?.colors ?? [];
      expect(colors).toHaveLength(36);
      colors.forEach((value, channel) => expect(value).toBeCloseTo(expected[i][channel % 3], 6));
    }
  });

  it("resolves aliased paths on build items as well as components", () => {
    const result = parse3mf(twoPlate3mf("prod", xml => xml.replace(
      '<item objectid="1"', '<item objectid="11" prod:path="/3D/Objects/tetrahedra.model"',
    )));
    expect(result.supported, result.reason).toBe(true);
    expect(result.meshes).toEqual(parseBuild());
  });

  it("ignores a path if the prefix has been rebound to an unrelated namespace", () => {
    const result = parse3mf(twoPlate3mf("p", xml => xml.replace(
      '<components>', '<components xmlns:p="urn:other">',
    )));
    expect(result.supported).toBe(false);
    expect(result.reason).toContain("missing object 11");
  });

  it(
    "resolves the Production Extension path with an equivalent XML namespace prefix",
    () => {
      const control = parseBuild();
      const aliased = parse3mf(twoPlate3mf("prod"));
      expect(aliased.supported, aliased.reason).toBe(true);
      expect(aliased.meshes).toEqual(control);
    },
  );
});
