// Mount whole rows with a small buffer for wheel and keyboard navigation.
export function gridWindow(count: number, columns: number, pitch: number, top: number, height: number) {
  if (count <= 200 || pitch <= 0) {
    return { start: 0, end: Math.min(count, 200), before: 0, after: 0 };
  }
  const rows = Math.ceil(count / columns);
  const span = Math.ceil(height / pitch) + 7;
  const first = Math.max(0, Math.min(Math.floor(top / pitch) - 3, rows - span));
  const last = Math.min(rows, first + span);
  return {
    start: first * columns,
    end: Math.min(count, last * columns),
    before: first * pitch,
    after: (rows - last) * pitch,
  };
}
