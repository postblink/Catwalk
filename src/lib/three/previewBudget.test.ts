import { expect, it } from "vitest";
import { BoxGeometry, Group, Mesh } from "three";
import { geometryBytes, evictionCount } from "./previewLoader";
import { canWarm } from "./warmer";

it("counts shared geometry buffers once, including the index", () => {
  const g = new BoxGeometry();
  const root = new Group();
  root.add(new Mesh(g), new Mesh(g));
  expect(geometryBytes(root)).toBe(24 * (3 + 3 + 2) * 4 + 36 * 2);
});

it("drops old previews by bytes or count, but keeps the newest even when large", () => {
  const mb = 1024 * 1024;
  expect(evictionCount([100 * mb, 90 * mb, 10 * mb])).toBe(1);
  expect(evictionCount([1, 2, 300 * mb])).toBe(2);
  expect(evictionCount([300 * mb])).toBe(0);
  expect(evictionCount([1, 2, 3, 4, 5, 6, 7])).toBe(1);
});

it("leaves large compressed projects for on-demand loading", () => {
  expect(canWarm({ id: "a", ext: "3MF", bytes: 13 * 1024 * 1024 })).toBe(false);
  expect(canWarm({ id: "a", ext: "3mf", bytes: 1024 })).toBe(true);
  expect(canWarm({ id: "a", ext: "stl", bytes: 15 * 1024 * 1024 })).toBe(true);
});
