import { describe, expect, it } from "vitest";
import { preferredSlicer } from "./slicers";

const bambu = { id: "bambu", name: "Bambu Studio" };
const orca = { id: "orca", name: "OrcaSlicer" };

describe("preferredSlicer", () => {
  it("offers the last one used", () => {
    expect(preferredSlicer([bambu, orca], "orca")).toBe(orca);
  });

  it("falls back to the first one when that is gone, or nothing was used yet", () => {
    expect(preferredSlicer([bambu, orca], "uninstalled")).toBe(bambu);
    expect(preferredSlicer([bambu, orca], null)).toBe(bambu);
  });

  it("offers nothing when no slicer was found", () => {
    expect(preferredSlicer([], "orca")).toBeNull();
  });
});
