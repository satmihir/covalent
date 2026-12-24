// These shapes also accept the corresponding API types.
export type Point = { label: string; value: number; outcome: "kept" | "dropped" | "open" | null; note: string | null };
export type Chart = { title: string; kind: "attempts" | "compare"; unit: string | null; goal: number | null; points: Point[] };

/** A kept attempt changes the working result; the others leave it alone. */
export function stepValues(points: Point[]): number[] {
  let current = points[0]?.value;
  return points.map((point, index) => {
    if (index === 0 || point.outcome === "kept") current = point.value;
    return current;
  });
}

/** Include the goal and, for bars, zero. Constant domains get breathing room. */
export function domain(values: number[], goal: number | null, includeZero = false): [number, number] {
  const all = values.filter(Number.isFinite);
  if (goal != null && Number.isFinite(goal)) all.push(goal);
  if (includeZero) all.push(0);
  if (!all.length) return [0, 1];
  const min = Math.min(...all), max = Math.max(...all);
  if (min !== max) return [min, max];
  if (min === 0) return [-1, 1];
  const pad = Math.abs(min) * 0.1 || Number.MIN_VALUE;
  const low = min - pad, high = max + pad;
  return [Number.isFinite(low) ? low : min, Number.isFinite(high) ? high : max];
}

/** Fraction without overflowing when the domain spans very large signed values. */
export function fraction(value: number, min: number, max: number): number {
  const scale = Math.max(Math.abs(min), Math.abs(max), Math.abs(value)) || 1;
  const a = min / scale, b = max / scale;
  return b === a ? 0.5 : Math.max(0, Math.min(1, (value / scale - a) / (b - a)));
}

export function formatNumber(value: number): string {
  if (Object.is(value, -0) || value === 0) return "0";
  const abs = Math.abs(value);
  if (abs >= 1e15 || abs < 0.000001) return value.toExponential(5).replace(/\.?0+(e)/, "$1").replace("e+", "e");
  const digits = abs < 0.01 ? 8 : abs < 1 ? 6 : abs < 100 ? 4 : 3;
  return value.toLocaleString("en-US", { maximumFractionDigits: digits });
}

/** A 1/2/5 step near the desired interval, stable even for very small magnitudes. */
function roundStep(raw: number): number {
  if (!Number.isFinite(raw) || raw <= 0) return raw;
  const magnitude = 10 ** Math.floor(Math.log10(raw));
  if (!magnitude || !Number.isFinite(magnitude)) return raw;
  const ratio = raw / magnitude;
  const factor = ratio < Math.sqrt(2) ? 1 : ratio < Math.sqrt(10) ? 2 : ratio < Math.sqrt(50) ? 5 : 10;
  const result = factor * magnitude;
  return Number.isFinite(result) && result > 0 ? result : raw;
}

/** Rounded attempts axes include the goal, with a zero baseline unless it hides a small change. */
export function attemptScale(values: number[], goal: number | null): { min: number; max: number; ticks: number[]; step: number } {
  const all = values.filter(Number.isFinite);
  if (goal != null && Number.isFinite(goal)) all.push(goal);
  if (!all.length) return { min: 0, max: 1, ticks: [0, 0.5, 1], step: 0.5 };
  const low = Math.min(...all), high = Math.max(...all);
  const spread = high / 2 - low / 2;
  const zeroBase = low > 0 && spread >= high * 0.025;
  const [from, to] = domain(all, null);
  const lower = zeroBase ? 0 : from;
  const raw = to / 2 - lower / 2;
  const step = roundStep(raw) || Number.MIN_VALUE;
  const first = Math.floor(lower / step);
  const last = Math.floor(to / step);
  // At extreme magnitudes arithmetic may lose integer precision. Fall back to the
  // finite data domain instead of producing invalid coordinates or a runaway loop.
  if (!Number.isFinite(first) || !Number.isFinite(last) || last - first > 12 || last - first < 0) {
    return { min: from, max: to, ticks: [from, from / 2 + to / 2, to], step };
  }
  const ticks = Array.from({ length: last - first + 1 }, (_, i) => (first + i) * step);
  const floor = first * step;
  const pad = step * 0.12;
  const paddedMin = zeroBase && low >= pad ? 0 : floor - pad;
  const paddedMax = to + pad;
  const min = Number.isFinite(paddedMin) ? paddedMin : from;
  const max = Number.isFinite(paddedMax) ? paddedMax : to;
  return { min, max, ticks, step };
}

/** Bars start at zero and end at a round number past the longest, so that none looks like a full score. */
export function compareScale(values: number[], goal: number | null): [number, number] {
  const [min, max] = domain(values, goal, true);
  const step = roundStep(Math.max(Math.abs(min), Math.abs(max)) / 2);
  const low = Math.floor(min / step) * step, high = Math.ceil(max / step) * step;
  return [Number.isFinite(low) ? low : min, Number.isFinite(high) ? high : max];
}

/** Preserve the full precision of a value in the table, without axis abbreviations. */
export function formatFullNumber(value: number): string {
  const abs = Math.abs(value);
  if (abs !== 0 && (abs < 1e-6 || abs >= 1e21)) return value.toString();
  return value.toLocaleString("en-US", { maximumFractionDigits: 20 });
}

/** Compact tick labels are independent of the unabridged values in the table. */
export function formatTick(value: number, step: number): string {
  const abs = Math.abs(value);
  const units: [number, string][] = [[1e12, "T"], [1e9, "B"], [1e6, "M"], [1e3, "K"]];
  for (const [size, suffix] of units) {
    if (abs < size) continue;
    const digits = Math.max(0, Math.ceil(Math.log10(size / step)));
    if (!Number.isFinite(digits) || digits > 10 || abs >= 1e15) return value.toExponential(15).replace(/\.?0+(e)/, "$1").replace("e+", "e");
    return `${(value / size).toLocaleString("en-US", { maximumFractionDigits: digits })}${suffix}`;
  }
  if (step > 0 && step < 0.001) return value.toString().replace("e+", "e");
  return formatNumber(value);
}
