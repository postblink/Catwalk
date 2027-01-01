import { describe, expect, it } from "vitest";
import { Box3, Mesh, Vector3 } from "three";
import { parse3mf } from "./parse3mfCore";
import { twoPlate3mf } from "./fixtures/twoPlate3mf";
import { buildFromMeshes, selectPlate } from "./previewLoader";
import { decodePreview, serializeDecode } from "./decodeCache";

describe("3MF plate view", () => {
  const settings = `<object id="2"><metadata key="extruder" value="2"/></object>
    <object id="1"><metadata key="extruder" value="2"/>
      <part id="11"><metadata key="extruder" value="1"/></part></object>`;
  const plain = (xml: string) => xml.replace(/ paint_color="[48]"/g, "");

  it("keeps object and part filament colors on indexed geometry after restart", () => {
    const data = twoPlate3mf("prod", undefined, xml => xml.replace("<config>", "<config>" + settings), plain);
    const result = parse3mf(data, undefined, { includePlateMembership: true });
    const cached = decodePreview(serializeDecode(result.meshes, result.plateMembership));
    const all = buildFromMeshes(cached, "3mf");
    const colors: string[] = [];
    for (const id of [1, 2]) {
      selectPlate(all, id).object.traverse(node => {
        if (!(node instanceof Mesh)) return;
        expect(node.geometry.index.count).toBe(12);
        colors.push(node.material.color.getHexString());
      });
    }
    expect(colors).toEqual(["804020", "4080c0"]);
  });

  it("uses the assigned filament under paint without recoloring explicit strokes", () => {
    const data = twoPlate3mf("p", undefined, xml => xml.replace("<config>", "<config>" + settings),
      xml => xml.replace(/ paint_color="8"/g, "").replace(/(<object id="12"[\s\S]*?<triangle )/, '$1paint_color="4" '));
    const result = parse3mf(data, undefined, { includePlateMembership: true });
    const { meshes } = decodePreview(serializeDecode(result.meshes, result.plateMembership));
    const base = parse3mf(twoPlate3mf()).meshes;
    expect(meshes[1].kind).toBe("painted");
    expect(meshes[1].colors!.slice(0, 9)).toEqual(base[0].colors!.slice(0, 9));
    expect(meshes[1].colors!.slice(9)).toEqual(base[1].colors!.slice(9));
  });

  it("does not shift filament assignments or override painted triangles", () => {
    const bad = (xml: string) => xml.replace("<config>", "<config>" + settings.replace('value="2"', 'value="99"'));
    const parse = (data: ArrayBuffer) => parse3mf(data, undefined, { includePlateMembership: true }).meshes;
    expect(parse(twoPlate3mf("p", undefined, bad, plain))[1].colors).toBeNull();
    expect(parse(twoPlate3mf("p", undefined, bad))).toEqual(parse(twoPlate3mf()));
  });

  it("frames each plate around its own center without changing the cached scene", () => {
    const result = parse3mf(twoPlate3mf("prod"), undefined, { includePlateMembership: true });
    const cached = decodePreview(serializeDecode(result.meshes, result.plateMembership));
    const all = buildFromMeshes(cached, "3mf");
    const original = new Box3().setFromObject(all.object);
    expect(all.plates?.map(p => p.plateId)).toEqual([1, 2]);
    for (const id of [2, 1, 2]) {
      const view = selectPlate(all, id);
      expect(view.radius).toBeCloseTo(Math.sqrt(3));
      expect(new Box3().setFromObject(view.object).getCenter(new Vector3()).length()).toBeCloseTo(0);
      const meshes: Mesh[] = [];
      view.object.traverse(node => { if (node instanceof Mesh) meshes.push(node); });
      expect(meshes).toHaveLength(1);
      expect(meshes[0].geometry.getAttribute("color").array).toEqual(result.meshes[id - 1].colors);
    }
    expect(selectPlate(all, 0)).toBe(all);
    expect(selectPlate(all, 77)).toBe(all);
    expect(all.object.children[0].children).toHaveLength(2);
    expect(new Box3().setFromObject(all.object)).toEqual(original);
  });

  it("keeps the aggregate usable when a plate has only degenerate geometry", () => {
    const result = parse3mf(twoPlate3mf(), undefined, { includePlateMembership: true });
    result.meshes[1].positions.fill(0);
    const all = buildFromMeshes(result, "3mf");
    const shared = all.object.children[0].children[1] as Mesh;
    let disposed = false;
    shared.geometry.addEventListener("dispose", () => { disposed = true; });
    expect(selectPlate(all, 2)).toBe(all);
    expect(all.plates).toBeUndefined();
    expect(disposed).toBe(false);
  });

  it("keeps the full model when only one plate contains geometry", () => {
    const { meshes } = parse3mf(twoPlate3mf());
    const all = buildFromMeshes({ meshes, plateMembership: [
      { plateId: 2, meshIndices: [] }, { plateId: 5, meshIndices: [0, 1] },
    ] }, "3mf");
    expect(all.plates).toBeUndefined();
    expect(selectPlate(all, 5)).toBe(all);
  });
});
