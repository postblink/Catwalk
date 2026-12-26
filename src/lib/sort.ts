import type { ModelRow } from "./types";

const sortFields = ["name", "modified", "size", "type"] as const;
export type SortField = (typeof sortFields)[number];
export type SortDirection = "asc" | "desc";
export type SortOrder = { field: SortField; direction: SortDirection };

export function defaultSortOrder(field: SortField): SortOrder {
  return { field, direction: field === "modified" || field === "size" ? "desc" : "asc" };
}

export function parseSortOrder(value: string | null): SortOrder {
  const [storedField, direction, extra] = value?.split(":") ?? [];
  const field = sortFields.find((field) => field === storedField);
  if (field && (direction === "asc" || direction === "desc") && extra === undefined) {
    return { field, direction };
  }
  return defaultSortOrder("name");
}

/** Linux systems set to "C" sort by character code, capitals first. Read those as English. */
export function nameCollator(locale?: string): Intl.Collator {
  const options = { numeric: true, sensitivity: "base" } as const;
  const collator = new Intl.Collator(locale, options);
  return collator.resolvedOptions().locale.includes("posix") ? new Intl.Collator("en", options) : collator;
}

const collator = nameCollator();

function compareText(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

function compareName(a: ModelRow, b: ModelRow): number {
  return collator.compare(a.filename, b.filename);
}

function compareTies(a: ModelRow, b: ModelRow): number {
  return compareName(a, b) || compareText(a.relative_path, b.relative_path) || compareText(a.id, b.id);
}

export function sortModels(rows: readonly ModelRow[], { field, direction }: SortOrder): ModelRow[] {
  const sign = direction === "asc" ? 1 : -1;
  if (field === "modified") {
    // Parse once per row. Unreadable dates go after all real dates either way.
    const unreadable = sign * Infinity;
    return rows.map((row) => {
      const time = Date.parse(row.modified_at);
      return { row, time: Number.isNaN(time) ? unreadable : time };
    }).sort((a, b) =>
      a.time === b.time ? compareTies(a.row, b.row) : sign * (a.time - b.time),
    ).map(({ row }) => row);
  }

  const comparePrimary = field === "size"
    ? (a: ModelRow, b: ModelRow) => a.size_bytes - b.size_bytes
    : field === "type"
      ? (a: ModelRow, b: ModelRow) => collator.compare(a.extension, b.extension)
      : compareName;
  return [...rows].sort((a, b) => sign * comparePrimary(a, b) || compareTies(a, b));
}
