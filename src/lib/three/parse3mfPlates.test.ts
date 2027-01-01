import { describe, expect, it } from "vitest";
import { DEFAULT_UNZIP_LIMITS, ZipLimitError } from "./boundedUnzip";
import { twoPlate3mf } from "./fixtures/twoPlate3mf";
import { parse3mf } from "./parse3mfCore";

const withPlates = { includePlateMembership: true };
const unchanged = (xml: string) => xml;
const setting = (key: string, value: number) => `<metadata key="${key}" value="${value}"/>`;
const instance = (object: number, occurrence: number) => `<model_instance>
  ${setting("object_id", object)}${setting("instance_id", occurrence)}</model_instance>`;
const plate = (id: number, instances: string) => `<plate>${setting("plater_id", id)}${instances}</plate>`;

describe("parse3mf — plate membership", () => {
  it("leaves default results aggregate and labels the same meshes only on opt-in", () => {
    const buffer = twoPlate3mf("prod");
    const aggregate = parse3mf(buffer);
    const grouped = parse3mf(buffer, undefined, withPlates);

    expect(aggregate.supported).toBe(true);
    expect(aggregate).not.toHaveProperty("plateMembership");
    expect(grouped.meshes).toEqual(aggregate.meshes);
    expect(grouped.plateMembership).toEqual([
      { plateId: 1, meshIndices: [0] },
      { plateId: 2, meshIndices: [1] },
    ]);
  });

  it("maps sparse object IDs and repeated occurrences to all their meshes, not by location", () => {
    const buffer = twoPlate3mf("prod", xml => xml
      .replace('<object id="1"', '<object id="42"')
      .replace('<object id="2"', '<object id="73"')
      .replace("</components>", '<component objectid="12" prod:path="/3D/Objects/tetrahedra.model"/></components>')
      .replace('<item objectid="1"', '<item objectid="42"')
      .replace('<item objectid="2"', '<item objectid="73"')
      .replace("</build>", '<item objectid="42"/></build>'),
    () => `<config>${plate(9, instance(42, 1))}${plate(3, instance(73, 0) + instance(42, 0))}</config>`);

    const grouped = parse3mf(buffer, undefined, withPlates);
    expect(grouped.meshes).toEqual(parse3mf(buffer).meshes);
    expect(grouped.meshes.map(mesh => mesh.positions[0])).toEqual([0, 0, 260, 0, 0]);
    expect(grouped.plateMembership).toEqual([
      { plateId: 3, meshIndices: [0, 1, 2] },
      { plateId: 9, meshIndices: [3, 4] },
    ]);
  });

  it("accepts the plate_id alias with reordered attributes, single quotes, and a comment", () => {
    const buffer = twoPlate3mf("p", unchanged, xml => '<?xml version="1.0" encoding="utf-8"?>' + xml.replaceAll(
      /<metadata key="plater_id" value="(\d+)"\/>/g,
      `<!-- <metadata key="plater_id" value="19"/> --><metadata value='$1' key='plate_id'/>`,
    ));
    expect(parse3mf(buffer, undefined, withPlates).plateMembership).toEqual([
      { plateId: 1, meshIndices: [0] },
      { plateId: 2, meshIndices: [1] },
    ]);
  });

  it("uses the actual object ID on an explicitly aliased cross-part build reference", () => {
    const buffer = twoPlate3mf("prod", xml => xml.replace(
      '<item objectid="1"', '<item objectid="11" prod:path="/3D/Objects/tetrahedra.model"',
    ), xml => xml.replace(setting("object_id", 1), setting("object_id", 11)));
    expect(parse3mf(buffer, undefined, withPlates).plateMembership).toEqual([
      { plateId: 1, meshIndices: [0] },
      { plateId: 2, meshIndices: [1] },
    ]);
  });

  it("does not infer occurrence membership for the same object ID in different parts", () => {
    const buffer = twoPlate3mf("prod", xml => xml
      .replace('<object id="1"', '<object id="11"')
      .replace('<item objectid="1"', '<item objectid="11"')
      .replace('<item objectid="2"', '<item objectid="11" prod:path="/3D/Objects/tetrahedra.model"'),
    () => `<config>${plate(2, instance(11, 1))}${plate(1, instance(11, 0))}</config>`);
    const grouped = parse3mf(buffer, undefined, withPlates);
    expect(grouped.meshes).toHaveLength(2);
    expect(grouped.plateMembership).toBeNull();
  });

  it.each<[string, (xml: string) => string | null]>([
    ["absent", () => null],
    ["truncated XML", xml => xml.replace("</config>", "")],
    ["mismatched XML close tag", xml => xml.replace("</plate>", "</plate_typo>")],
    ["duplicate XML attribute", xml => xml.replace('value="2"', 'value="7" value="2"')],
    ["excessive nesting", xml => xml.replace("</config>", "<object>".repeat(64) + "</object>".repeat(64) + "</config>")],
    ["over the XML read budget", xml => xml + " ".repeat(4 * 1024 * 1024)],
    ["duplicate plate ID", xml => xml.replace('key="plater_id" value="2"', 'key="plater_id" value="1"')],
    ["conflicting plate aliases", xml => xml.replace("<plate>", `<plate>${setting("plate_id", 8)}`)],
    ["unknown root object", () => `<config>${plate(2, instance(12, 0))}${plate(1, instance(1, 0))}</config>`],
    ["out-of-range occurrence", () => `<config>${plate(2, instance(2, 1))}${plate(1, instance(1, 0))}</config>`],
    ["duplicate occurrence", () => `<config>${plate(2, instance(2, 0))}${plate(1, instance(1, 0) + instance(2, 0))}</config>`],
    ["incomplete membership", () => `<config>${plate(2, instance(2, 0))}</config>`],
    ["missing occurrence", xml => xml.replace(setting("instance_id", 0), "")],
  ])("preserves aggregate geometry when metadata is %s", (_name, editSettings) => {
    const buffer = twoPlate3mf("p", unchanged, editSettings);
    const aggregate = parse3mf(buffer);
    expect(aggregate.supported).toBe(true);
    const grouped = parse3mf(buffer, undefined, withPlates);
    expect(grouped.plateMembership).toBeNull();
    expect(grouped.meshes).toEqual(aggregate.meshes);
  });

  it("inflates plate config only on opt-in and applies the existing archive cap", () => {
    const buffer = twoPlate3mf("p", unchanged, xml => xml + " ".repeat(2048));
    const limits = { ...DEFAULT_UNZIP_LIMITS, configBytes: 1024 };
    expect(parse3mf(buffer, limits).supported).toBe(true);
    expect(() => parse3mf(buffer, limits, withPlates)).toThrow(ZipLimitError);
  });

  it("counts the opt-in config toward the total unpacked limit", () => {
    const buffer = twoPlate3mf("p", unchanged, xml => xml + " ".repeat(128 * 1024));
    const limits = { ...DEFAULT_UNZIP_LIMITS, totalBytes: 64 * 1024 };
    expect(parse3mf(buffer, limits).supported).toBe(true);
    expect(() => parse3mf(buffer, limits, withPlates)).toThrow(/too large to preview.*unpacked/);
  });
});
