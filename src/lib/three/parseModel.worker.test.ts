import { expect, it, vi } from "vitest";
import { twoPlate3mf } from "./fixtures/twoPlate3mf";
import type { Parse3mfResult } from "./parse3mfCore";

it("transfers the index buffer of a repeated unpainted part only once", async () => {
  const buffer = twoPlate3mf("p",
    xml => xml.replace('</build>', '<item objectid="1"/></build>'),
    xml => xml.replace('</model_instance>', `</model_instance><model_instance>
      <metadata key="object_id" value="1"/><metadata key="instance_id" value="1"/></model_instance>`),
    xml => xml.replace(/ paint_color="[48]"/g, ""),
  );
  const replies: { ok: boolean; result: Parse3mfResult; error?: string }[] = [];
  vi.stubGlobal("self", {
    postMessage(message: typeof replies[number], transfer: Transferable[] = []) {
      replies.push(structuredClone(message, { transfer }));
    },
  });
  try {
    await import("./parseModel.worker");
    self.onmessage!(new MessageEvent("message", { data: { id: 1, ext: "3mf", buffer } }));
    expect(replies).toHaveLength(1);
    expect(replies[0].ok, replies[0].error).toBe(true);
    expect(replies[0].result.plateMembership?.[1].meshIndices).toEqual([1, 2]);
    expect(replies[0].result.meshes[2].index).toHaveLength(12);
  } finally {
    vi.unstubAllGlobals();
  }
});
