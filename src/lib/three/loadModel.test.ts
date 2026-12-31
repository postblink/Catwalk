import { expect, it } from "vitest";
import { disposeObject, parseModel } from "./loadModel";

it("rejects empty OBJ files rather than displaying a negative diameter", () => {
  expect(() => parseModel(new ArrayBuffer(0), "obj")).toThrow(/geometry/);
});

it("explains a truncated STL instead of showing a buffer error", () => {
  expect(() => parseModel(new ArrayBuffer(50), "stl")).toThrow(/incomplete or damaged/);
});

it("frames a valid triangle", () => {
  const data = new TextEncoder().encode("v 0 0 0\nv 3 0 0\nv 0 4 0\nf 1 2 3\n");
  const model = parseModel(data.buffer, "obj");
  expect(model.radius).toBeCloseTo(2.5);
  disposeObject(model.object);
});
