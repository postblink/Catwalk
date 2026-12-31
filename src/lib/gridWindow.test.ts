import { expect, it } from "vitest";
import { gridWindow } from "./gridWindow";

it("keeps the last partial row reachable after resizing", () => {
  for (const columns of [1, 3, 6, 8]) {
    for (const top of [-20, 0, 800, 100000, 1e8]) {
      const { start, end, before, after } = gridWindow(10001, columns, 252.5, top, 800);
      expect(start % columns).toBe(0);
      expect(end - start).toBeLessThanOrEqual(11 * columns);
      expect(before + after + Math.ceil((end - start) / columns) * 252.5).toBe(Math.ceil(10001 / columns) * 252.5);
      if (top === 1e8) expect(end).toBe(10001);
    }
  }
});

it("does not hide small search results at stale scroll offsets", () => {
  expect(gridWindow(1, 4, 250, 30000, 800)).toEqual({ start: 0, end: 1, before: 0, after: 0 });
});
