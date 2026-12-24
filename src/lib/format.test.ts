import { describe, expect, it } from "vitest";
import { formatDuration } from "./format";

describe("formatDuration", () => {
  it("formats hours and minutes", () => {
    expect(formatDuration(3725)).toBe("1h 2m");
    expect(formatDuration(7200)).toBe("2h");
    expect(formatDuration(600)).toBe("10m");
    expect(formatDuration(20)).toBe("20s");
    expect(formatDuration(0)).toBe("0m");
  });

  // Minutes used to be rounded after the hours were split off, so anything in
  // the last half minute of an hour came out as "60m".
  it("carries a rounded-up minute into the hour", () => {
    expect(formatDuration(3599)).toBe("1h");
    expect(formatDuration(3570)).toBe("1h");
    expect(formatDuration(7199)).toBe("2h");
    expect(formatDuration(5370)).toBe("1h 30m");
    expect(formatDuration(3569)).toBe("59m");
  });
});
