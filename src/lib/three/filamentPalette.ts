function srgbToLinear(c: number): number {
  return c < 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
}

/** Parse "#rrggbb" (or longer) to a linear RGB triplet, or null if malformed. */
export function hexToLinear(hex: string): [number, number, number] | null {
  const h = hex.trim();
  if (!/^#[0-9a-f]{6}/i.test(h)) return null;
  const r = parseInt(h.substring(1, 3), 16);
  const g = parseInt(h.substring(3, 5), 16);
  const b = parseInt(h.substring(5, 7), 16);
  return [srgbToLinear(r / 255), srgbToLinear(g / 255), srgbToLinear(b / 255)];
}

/**
 * Extract the filament/extruder palette as a flat linear-RGB Float32Array
 * (index 0 == filament/extruder 1).
 */
export function parsePalette(zip: Record<string, Uint8Array>, dec: TextDecoder): Float32Array | null {
  const toTriplets = (hexes: unknown[]): Float32Array | null => {
    const out: number[] = [];
    for (const hx of hexes) {
      const lin = hexToLinear(String(hx).trim().substring(0, 7));
      if (!lin) return null; // Removing a slot shifts every following filament.
      out.push(...lin);
    }
    return out.length ? new Float32Array(out) : null;
  };

  // Bambu Studio / OrcaSlicer: JSON project settings with filament_colour.
  const bambu = zip["Metadata/project_settings.config"];
  if (bambu) {
    try {
      const json = JSON.parse(dec.decode(bambu));
      if (Array.isArray(json.filament_colour)) return toTriplets(json.filament_colour);
    } catch {
      /* fall through */
    }
  }

  // PrusaSlicer: INI-style; prefer extruder_colour, fall back to filament_colour.
  const prusa = zip["Metadata/Slic3r_PE.config"];
  if (prusa) {
    const text = dec.decode(prusa);
    const readKey = (key: string): string[] | null => {
      const m = text.match(new RegExp("^[;\\s]*" + key + "\\s*=\\s*(.+)$", "m"));
      if (!m) return null;
      const parts = m[1].split(";").map((s) => s.trim()).filter((s) => s.length);
      return parts.length ? parts : null;
    };
    const colours = readKey("extruder_colour") || readKey("filament_colour");
    if (colours) return toTriplets(colours);
  }

  return null;
}
