// Bambu Studio / OrcaSlicer `Metadata/model_settings.config` plate membership.

export const PLATE_CONFIG = "Metadata/model_settings.config";

interface BuildReference {
  objectId: string;
  partPath: string;
}

interface ConfigNode {
  tag: string;
  id?: string;
  key?: string;
  value?: string;
  children: ConfigNode[];
}

const MAX_CONFIG_BYTES = 4 * 1024 * 1024;
const MAX_CONFIG_DEPTH = 64;
const MAX_CONFIG_ELEMENTS = 100_000;

// These settings are attribute-only XML. The model parser's txml is lenient
// (e.g. it accepts unclosed tags and duplicate attributes). Check the complete
// config before trusting membership, retaining only the relevant branches.
function parseConfig(xml: string): ConfigNode | null {
  const declaration = /^<\?xml\s+version\s*=\s*(['"])1\.0\1(?:\s+encoding\s*=\s*(['"])UTF-8\2)?(?:\s+standalone\s*=\s*(['"])(?:yes|no)\3)?\s*\?>/i;
  const token = /[ \t\r\n]+|<!--|<\/([A-Za-z_][\w.:-]*)[ \t\r\n]*>|<([A-Za-z_][\w.:-]*)/y;
  const attribute = /[ \t\r\n]*(\/?)>|[ \t\r\n]+([A-Za-z_][\w.:-]*)[ \t\r\n]*=[ \t\r\n]*(?:"([^"<]*)"|'([^'<]*)')/y;
  if (/[\u0000-\u0008\u000B\u000C\u000E-\u001F\uFFFE\uFFFF]/.test(xml)) return null;

  const stack: { tag: string; node?: ConfigNode }[] = [];
  let root: ConfigNode | null = null;
  let pos = declaration.exec(xml)?.[0].length ?? 0;
  let elements = 0;
  while (pos < xml.length) {
    token.lastIndex = pos;
    const next = token.exec(xml);
    if (!next) return null;
    pos = token.lastIndex;
    if (next[0] === "<!--") {
      const end = xml.indexOf("--", pos);
      if (end < 0 || xml[end + 2] !== ">") return null;
      pos = end + 3;
    } else if (next[1]) {
      if (stack.pop()?.tag !== next[1]) return null;
    } else if (next[2]) {
      if (stack.length >= MAX_CONFIG_DEPTH || ++elements > MAX_CONFIG_ELEMENTS) return null;
      const tag = next[2];
      const attrs = new Map<string, string>();
      attribute.lastIndex = pos;
      let attr: RegExpExecArray | null;
      while ((attr = attribute.exec(xml)) && attr[2]) {
        const value = attr[3] ?? attr[4];
        if (attrs.has(attr[2]) || /&(?!(?:amp|lt|gt|quot|apos|#\d+|#x[\da-fA-F]+);)/.test(value)) return null;
        attrs.set(attr[2], value);
      }
      if (!attr) return null;
      pos = attribute.lastIndex;

      const parent = stack.at(-1)?.node;
      let node: ConfigNode | undefined;
      if (!stack.length) {
        if (root || tag !== "config") return null;
        root = node = { tag, children: [] };
      } else if (parent && (
        (parent.tag === "config" && (tag === "plate" || tag === "object")) ||
        (parent.tag === "plate" && (tag === "metadata" || tag === "model_instance")) ||
        (parent.tag === "object" && (tag === "part" || tag === "metadata")) ||
        ((parent.tag === "model_instance" || parent.tag === "part") && tag === "metadata")
      )) {
        node = { tag, id: attrs.get("id"), key: attrs.get("key"), value: attrs.get("value"), children: [] };
        // Identity keys use literal ASCII in slicer exports. Do not overlook
        // an alternate spelling of a key (including a potential duplicate).
        if (node.key?.includes("&")) return null;
        parent.children.push(node);
      }
      if (node && attrs.get("xmlns")) return null;
      if (!attr[1]) stack.push({ tag, node });
    }
  }
  return stack.length ? null : root;
}

function numericId(value: string | undefined, minimum = 1): number | null {
  if (value === undefined || !/^\d+$/.test(value)) return null;
  const id = Number(value);
  return Number.isSafeInteger(id) && id >= minimum ? id : null;
}

function metadataId(node: ConfigNode, keys: string[], minimum = 1): number | null {
  const matches = node.children.filter(child => child.tag === "metadata" && keys.includes(child.key ?? ""));
  return matches.length === 1 ? numericId(matches[0].value, minimum) : null;
}

export function readModelSettings(bytes: Uint8Array | undefined) {
  if (!bytes) return null;
  if (bytes.byteLength > MAX_CONFIG_BYTES) return null;

  let xml: string;
  try {
    xml = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    return null;
  }
  return parseConfig(xml);
}

// A zero part extruder inherits the object's assignment. Keep ambiguous or
// out-of-range references uncolored rather than borrowing another filament.
export function filamentLookup(root: ConfigNode | null, palette: Float32Array | null) {
  const objects = new Map<number, { base: number; parts: Map<number, number> } | null>();
  for (const obj of root?.children ?? []) {
    if (obj.tag !== "object") continue;
    const id = numericId(obj.id);
    if (id === null) continue;
    const base = metadataId(obj, ["extruder"]) ?? 0;
    const parts = new Map<number, number>();
    for (const part of obj.children) {
      if (part.tag !== "part") continue;
      const pid = numericId(part.id);
      if (pid === null) continue;
      const explicit = part.children.some(n => n.key === "extruder");
      const value = explicit ? metadataId(part, ["extruder"], 0) : 0;
      parts.set(pid, parts.has(pid) || value === null ? 0 : value || base);
    }
    objects.set(id, objects.has(id) ? null : { base, parts });
  }
  return (objectId: string, partId?: string): Float32Array | null => {
    const obj = objects.get(numericId(objectId) ?? 0);
    if (!obj || !palette) return null;
    const slot = obj.parts.get(numericId(partId) ?? 0) ?? obj.base;
    // Transfer a single swatch, not the shared backing store of the palette.
    return slot && slot * 3 <= palette.length ? palette.slice(slot * 3 - 3, slot * 3) : null;
  };
}

/** Map each plate to indices into the root build, or null when not provable. */
export function readPlateMembership(root: ConfigNode, build: BuildReference[]): Map<number, number[]> | null {

  // Slicers number occurrences of the same object in root build order. The
  // position of a metadata row (and its identify_id) carry no build identity.
  const byObject = new Map<number, { partPath: string; indices: number[] }>();
  for (const [index, item] of build.entries()) {
    const id = numericId(item.objectId);
    if (id === null) return null;
    let group = byObject.get(id);
    if (!group) byObject.set(id, (group = { partPath: item.partPath, indices: [] }));
    if (group.partPath !== item.partPath) return null; // Metadata has no part path.
    group.indices.push(index);
  }

  const plates = new Map<number, number[]>();
  const assigned = new Set<number>();
  for (const plate of root.children) {
    if (plate.tag !== "plate") continue;
    const plateId = metadataId(plate, ["plater_id", "plate_id"]);
    if (plateId === null || plates.has(plateId)) return null;
    const indices: number[] = [];
    plates.set(plateId, indices);
    for (const instance of plate.children) {
      if (instance.tag !== "model_instance") continue;
      const objectId = metadataId(instance, ["object_id"]);
      const occurrence = metadataId(instance, ["instance_id"], 0);
      if (objectId === null || occurrence === null) return null;
      const index = byObject.get(objectId)?.indices[occurrence];
      if (index === undefined || assigned.has(index)) return null;
      assigned.add(index);
      indices.push(index);
    }
    indices.sort((a, b) => a - b);
  }
  return assigned.size === build.length ? plates : null;
}
