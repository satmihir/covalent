import { useEffect, useRef, useState } from "react";
import { attemptScale, domain, formatFullNumber, formatNumber, formatTick, fraction, stepValues } from "./chart";
import type { Chart, Point } from "./chart";
import "./chart.css";

function valueText(value: number, unit: string | null, format = formatNumber): string {
  return `${format(value)}${unit ? ` ${unit}` : ""}`;
}
function short(text: string, length: number): string {
  const chars = Array.from(text);
  return chars.length > length ? `${chars.slice(0, Math.max(1, length - 1)).join("")}…` : text;
}
function outcome(point: Point): string {
  return point.outcome === "kept" ? "Kept" : point.outcome === "dropped" ? "Dropped" : point.outcome === "open" ? "Still open" : "—";
}

export function ChartView({ chart, size }: { chart: Chart; size: "small" | "full" }) {
  const ref = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(320);
  useEffect(() => {
    const element = ref.current;
    if (!element) return;
    const update = () => setWidth(Math.max(1, element.clientWidth));
    update();
    if (typeof ResizeObserver === "undefined") {
      window.addEventListener("resize", update);
      return () => window.removeEventListener("resize", update);
    }
    const observer = new ResizeObserver(update);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);
  const small = size === "small";
  const points = chart.points;
  const scale = attemptScale(points.map(p => p.value), chart.goal);
  const [min, max] = chart.kind === "attempts" ? [scale.min, scale.max] : domain(points.map(p => p.value), chart.goal, true);
  const fmt = (v: number) => valueText(v, chart.unit);
  const goalLabel = chart.goal == null ? "" : `Goal, ${fmt(chart.goal)}`;
  const tickLabels = scale.ticks.map(v => formatTick(v, scale.step));
  const left = small ? 10 : Math.max(20, Math.min(width * 0.45, Math.max(45, ...tickLabels.map(label => label.length * 7 + 12))));
  const right = 12;
  const plotWidth = Math.max(1, width - left - right);
  let graphic;
  if (chart.kind === "attempts") {
    const height = small ? 112 : 235;
    const top = 15, bottom = height - (small ? 10 : 30);
    const x = (i: number) => left + (points.length <= 1 ? plotWidth / 2 : plotWidth * i / (points.length - 1));
    const y = (v: number) => bottom - fraction(v, min, max) * (bottom - top);
    const steps = stepValues(points);
    const path = steps.map((v, i) => i === 0 ? `M ${x(i)} ${y(v)}` : `H ${x(i)} V ${y(v)}`).join(" ");
    graphic = <svg role="img" aria-label={chart.title} width="100%" height={height}>
      {scale.ticks.map((v, i) => <g key={i}><line className="chart-grid" x1={left} x2={width - right} y1={y(v)} y2={y(v)} />{!small && <text className="chart-axis" x={left - 7} y={y(v) + 4} textAnchor="end" textLength={tickLabels[i].length * 7 > left - 10 ? Math.max(1, left - 10) : undefined} lengthAdjust="spacingAndGlyphs">{tickLabels[i]}</text>}</g>)}
      {chart.goal != null && <g><line className="chart-goal" x1={left} x2={width - right} y1={y(chart.goal)} y2={y(chart.goal)} />{!small && <text className="chart-goal-label" x={left + 3} y={Math.min(bottom - 2, y(chart.goal) + 14)}>{short(goalLabel, Math.max(8, Math.floor(plotWidth / 7)))}</text>}</g>}
      <path className="chart-step" d={path} />
      {points.map((p, i) => <g key={i}>
        {p.outcome === "open" && <circle className="chart-halo" cx={x(i)} cy={y(p.value)} r="9" />}
        <circle className={p.outcome === "dropped" ? "chart-dropped" : p.outcome === "open" ? "chart-open" : "chart-kept"} cx={x(i)} cy={y(p.value)} r={p.outcome === "open" ? 5 : 4.5} />
        {!small && (points.length <= 10 || i === 0 || i === points.length - 1 || i % Math.ceil(points.length / 8) === 0) && <text className="chart-axis" x={x(i)} y={height - 5} textAnchor="middle">{i}</text>}
      </g>)}
    </svg>;
  } else {
    const shown = small ? points.slice(-6) : points;
    const omitted = points.length - shown.length;
    const rowHeight = small ? 20 : 34;
    const top = !small && chart.goal != null ? 24 : 4;
    const barsBottom = top + rowHeight * shown.length;
    const height = barsBottom + (small ? (omitted ? 20 : 8) : 24);
    const labelWidth = small ? Math.min(85, width * 0.28) : Math.min(140, width * 0.29);
    const valueWidth = small ? Math.min(55, width * 0.22) : Math.min(100, width * 0.25);
    const barLeft = labelWidth + 4, barWidth = Math.max(1, width - barLeft - valueWidth - 8);
    const x = (v: number) => barLeft + fraction(v, min, max) * barWidth;
    const zero = x(0);
    graphic = <svg role="img" aria-label={chart.title} width="100%" height={height}>
      {chart.goal != null && <g><line className="chart-goal" x1={x(chart.goal)} x2={x(chart.goal)} y1={top} y2={barsBottom + 4} />{!small && <text className="chart-goal-label" x={Math.min(x(chart.goal), Math.max(0, width - Math.min(width, goalLabel.length * 7)))} y="14">{short(goalLabel, Math.max(8, Math.floor(width / 7)))}</text>}</g>}
      {shown.map((p, i) => {
        const cy = top + rowHeight * (i + 0.5), barHeight = Math.min(12, rowHeight * 0.6);
        return <g key={i}>
          {rowHeight >= 14 && <text className="chart-label" x="0" y={cy + 4} direction="auto">{short(p.label, Math.max(2, Math.floor(labelWidth / 7)))}</text>}
          <rect className="chart-track" x={barLeft} y={cy - barHeight / 2} width={barWidth} height={barHeight} rx="2" />
          <rect className="chart-bar" x={Math.min(zero, x(p.value))} y={cy - barHeight / 2} width={Math.abs(x(p.value) - zero)} height={barHeight} rx="2" />
          {rowHeight >= 14 && <text className="chart-label" x={barLeft + barWidth + 5} y={cy + 4}>{short(fmt(p.value), Math.max(3, Math.floor(valueWidth / 7)))}</text>}
        </g>;
      })}
      {chart.goal != null && <line className="chart-goal" x1={x(chart.goal)} x2={x(chart.goal)} y1={top} y2={barsBottom + 4} />}
      {small && omitted > 0 && <text className="chart-axis" x="0" y={height - 4}>and {omitted} more</text>}
      {!small && <g><text className="chart-axis" x={barLeft} y={height - 4}>{formatNumber(min)}</text><text className="chart-axis" textAnchor="end" x={barLeft + barWidth} y={height - 4}>{formatNumber(max)}</text></g>}
    </svg>;
  }
  return <div className={`chart-view chart-${size}`}>
    {!small && <div className="chart-heading"><h3>{chart.title}{chart.unit ? `, ${chart.unit}` : ""}</h3>{chart.kind === "attempts" && <div className="chart-legend"><span><i className="chart-key chart-key-kept" aria-hidden="true" />Kept</span><span><i className="chart-key chart-key-dropped" aria-hidden="true" />Dropped</span><span><i className="chart-key chart-key-open" aria-hidden="true" />Still open</span></div>}</div>}
    {small && chart.kind === "attempts" && points.length > 0 && <div className="chart-scale">
      <span>{fmt(points[0].value)} at the start</span>
      {points.length > 1 && <span>Latest attempt: <strong>{fmt(points[points.length - 1].value)}</strong></span>}
    </div>}
    <div className="chart-graphic" ref={ref}>{graphic}</div>
    {!small && <table className={`chart-table chart-table-${chart.kind}`} aria-label={`${chart.title} values`}>
      <thead><tr>
        {chart.kind === "attempts" && <th className="chart-number-column" scope="col">#</th>}
        <th scope="col">{chart.kind === "attempts" ? "Attempt" : "Label"}</th>
        {chart.kind === "attempts" && <th className="chart-outcome-column" scope="col">Outcome</th>}
        <th className="chart-value" scope="col">Value</th>
      </tr></thead>
      <tbody>{points.map((point, i) => <tr key={i}>
        {chart.kind === "attempts" && <td>{i}</td>}
        <td>{point.label}{i === 0 && chart.kind === "attempts" && point.label.trim().toLowerCase() !== "where it started" && <span className="chart-start">Where it started</span>}
          {point.note && <span className="chart-note">{point.note}</span>}
        </td>
        {chart.kind === "attempts" && <td className="chart-outcome">{outcome(point)}</td>}
        <td className="chart-value">{valueText(point.value, chart.unit, formatFullNumber)}</td>
      </tr>)}</tbody>
    </table>}
  </div>;
}
