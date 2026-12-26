import { describe, expect, it } from "vitest";
import { defaultSortOrder, nameCollator, parseSortOrder, sortModels } from "./sort";
import type { ModelRow } from "./types";

function model(id: string, fields: Partial<ModelRow> = {}): ModelRow {
  return {
    id,
    library_id: "library",
    filename: `${id}.stl`,
    relative_path: `${id}.stl`,
    extension: "stl",
    size_bytes: 1024,
    byte_hash: null,
    thumbnail_path: null,
    modified_at: "2024-01-01T00:00:00Z",
    indexed_at: "2024-01-01T00:00:00Z",
    missing_since: null,
    ...fields,
  };
}

const ids = (rows: ModelRow[]) => rows.map((row) => row.id);

it.each([
  ["name", "asc"], ["modified", "desc"], ["size", "desc"], ["type", "asc"],
] as const)("starts %s in the %s direction", (field, direction) => {
  expect(defaultSortOrder(field)).toEqual({ field, direction });
});

it("restores a saved non-default sort", () => {
  expect(parseSortOrder("modified:asc")).toEqual({ field: "modified", direction: "asc" });
});

it.each([null, "", "added:desc", "size:sideways", "name:desc:extra", "toString:asc"])(
  "falls back to Name, A to Z for %j",
  (value) => expect(parseSortOrder(value)).toEqual({ field: "name", direction: "asc" }),
);

it.each(["en-US", "en-US-u-va-posix"])("keeps capitals and accents in reading order for %s", (locale) => {
  const names = ["Zebra", "Écrou", "dragon 10", "dragon 2", "apple"];
  expect(names.sort(nameCollator(locale).compare)).toEqual(["apple", "dragon 2", "dragon 10", "Écrou", "Zebra"]);
});

describe("sortModels", () => {
  it("sorts names naturally in either direction without changing the input or replacing rows", () => {
    const ten = model("10", { filename: "part 10.stl" });
    const two = model("2", { filename: "Part 2.stl" });
    const rows = Object.freeze([ten, two]);

    const sorted = sortModels(rows, { field: "name", direction: "asc" });
    expect(ids(sorted)).toEqual(["2", "10"]);
    expect(sorted[0]).toBe(two);
    expect(sortModels(rows, { field: "name", direction: "desc" })).toEqual([ten, two]);
    expect(rows).toEqual([ten, two]);
  });

  it("breaks case- and accent-insensitive name ties by path, then id, in either direction", () => {
    const rows = [
      model("3", { filename: "Ecrou.stl", relative_path: "z/Ecrou.stl" }),
      model("2", { filename: "écrou.stl", relative_path: "a/écrou.stl" }),
      model("1", { filename: "écrou.stl", relative_path: "a/écrou.stl" }),
    ];
    expect(ids(sortModels(rows, { field: "name", direction: "asc" }))).toEqual(["1", "2", "3"]);
    expect(ids(sortModels(rows, { field: "name", direction: "desc" }))).toEqual(["1", "2", "3"]);
  });

  it.each([
    { field: "size", asc: ["a", "b", "c"], desc: ["c", "a", "b"] },
    { field: "type", asc: ["c", "a", "b"], desc: ["a", "b", "c"] },
  ] as const)("sorts by $field, keeping name order for ties", ({ field, asc, desc }) => {
    const rows = [
      model("b", { filename: "part 10.stl", size_bytes: 2 }),
      model("c", { filename: "bracket.3mf", extension: "3mf", size_bytes: 10 }),
      model("a", { filename: "part 2.stl", size_bytes: 2 }),
    ];
    expect(ids(sortModels(rows, { field, direction: "asc" }))).toEqual(asc);
    expect(ids(sortModels(rows, { field, direction: "desc" }))).toEqual(desc);
  });

  it.each([
    { direction: "asc", expected: ["old", "new2", "new10", "badA", "badZ"] },
    { direction: "desc", expected: ["new2", "new10", "old", "badA", "badZ"] },
  ] as const)("sorts modification times $direction with unreadable dates last", ({ direction, expected }) => {
    const rows = [
      model("badZ", { filename: "zebra.stl", modified_at: "unknown" }),
      model("new10", { filename: "part 10.stl", modified_at: "2024-02-01T00:00:00Z" }),
      model("old", { filename: "zinc.stl", modified_at: "2024-01-01T00:00:00Z", indexed_at: "2025-01-01T00:00:00Z" }),
      model("badA", { filename: "base.stl", modified_at: "" }),
      model("new2", { filename: "part 2.stl", modified_at: "2024-01-31T19:00:00-05:00" }),
    ];
    expect(ids(sortModels(rows, { field: "modified", direction }))).toEqual(expected);
  });
});
