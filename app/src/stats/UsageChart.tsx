import { useEffect, useRef, useState } from "react";
import { Pairs, ReadoutTitle } from "./Readout";
import type { ReadoutApi } from "./useReadout";
import { bucketLabel, chartTitle, costText, figurePairs, tokens, type ChartMetric, type Look } from "./format";
import { ModelName, Swatch } from "./parts";
import { sumFigures, type Bucket, type Figures, type ModelLine, type Statistics } from "./statistics";

const HEIGHT = 188;
const BASE = 164;
const TOP_PAD = 6;
const LABEL_W = 40;

/** A round step for about three grid lines. */
function niceStep(max: number): number {
  const raw = max / 3;
  const power = 10 ** Math.floor(Math.log10(raw));
  return [1, 2, 2.5, 5, 10].map((m) => m * power).find((step) => step >= raw) ?? raw;
}

interface Label {
  x: number;
  text: string;
  strong: boolean;
}

/** Every month; every Monday for daily bars; for hourly bars the date at midnight and the hour every 6 or 12. */
function axisLabels(buckets: Bucket[], unit: Statistics["unit"], slot: number, locale: string | undefined): Label[] {
  const day = new Intl.DateTimeFormat(locale, { month: "short", day: "numeric" });
  if (unit === "hour") {
    const every = buckets.length > 48 ? 12 : 6;
    const hour = new Intl.DateTimeFormat(locale, { hour: "numeric" });
    return buckets.flatMap((bucket, index) => {
      const h = new Date(bucket.start).getHours();
      if (h % every !== 0) return [];
      return [{ x: LABEL_W + index * slot, text: h === 0 ? day.format(bucket.start) : hour.format(bucket.start), strong: h === 0 }];
    });
  }
  const month = new Intl.DateTimeFormat(locale, { month: "short" });
  const marks = buckets
    .map((bucket, index) => ({ bucket, index }))
    .filter(({ bucket }) => unit === "month" || buckets.length <= 8 || new Date(bucket.start).getDay() === 1);
  const spacing = slot * (unit === "day" && buckets.length > 8 ? 7 : 1);
  const every = Math.max(1, Math.ceil(48 / spacing));
  return marks
    .filter((_, k) => k % every === 0)
    .map(({ bucket, index }) => ({
      x: LABEL_W + index * slot + slot / 2,
      text: unit === "month" ? month.format(bucket.start) : day.format(bucket.start),
      strong: false,
    }));
}

/** Stacked bars, one per hour, day or month, one segment per model. A selected model sits on the baseline in its
 * colour and the rest go neutral, so its own bars read against zero. */
export default function UsageChart({
  stats,
  metric,
  selected,
  look,
  readout,
}: {
  stats: Statistics;
  metric: ChartMetric;
  selected: string | null;
  look: Look;
  readout: ReadoutApi;
}) {
  const host = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(600);
  useEffect(() => {
    const element = host.current;
    if (!element || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(([entry]) => setWidth(Math.max(240, entry.contentRect.width)));
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  const value = (figures: Figures | undefined) => (!figures ? 0 : metric === "cost" ? figures.costMicros : figures.input + figures.output);
  const shown = stats.models.filter((line) => stats.buckets.some((bucket) => value(bucket.byModel.get(line.key)) > 0));
  const stack = selected ? [...shown.filter((line) => line.key === selected), ...shown.filter((line) => line.key !== selected)] : shown;
  const peak = Math.max(1e-9, ...stats.buckets.map((bucket) => shown.reduce((sum, line) => sum + value(bucket.byModel.get(line.key)), 0)));
  const step = niceStep(peak);
  const top = Math.ceil(peak / step) * step;
  const y = (v: number) => BASE - (v / top) * (BASE - TOP_PAD);
  // Whole-dollar steps drop the cents, as "$2" reads faster than "$2.00" on an axis.
  const axis = (v: number) =>
    metric === "tokens" ? (v === 0 ? "0" : tokens(v)) : step >= 1e6 || v === 0 ? look.money(v).replace(/[.,]0+(?=\D*$)/, "") : look.money(v);
  const plot = width - LABEL_W;
  const slot = plot / Math.max(1, stats.buckets.length);
  const barWidth = Math.max(2, Math.min(28, slot * 0.66));
  const grid: number[] = [];
  for (let v = step; v <= top + 1e-9; v += step) grid.push(v);
  const hovering = readout.hot?.startsWith("chart:") ?? false;

  const segmentReadout = (bucket: Bucket, line: ModelLine) => {
    const figures = bucket.byModel.get(line.key)!;
    return (
      <>
        <ReadoutTitle>{bucketLabel(bucket.start, bucket.end, stats.unit, look.locale)}</ReadoutTitle>
        <div className="pb-0.5">
          <ModelName line={line} badge={14} />
        </div>
        <Pairs rows={figurePairs(line, figures, look)} />
      </>
    );
  };

  const bucketReadout = (bucket: Bucket) => {
    const lines = shown.filter((line) => value(bucket.byModel.get(line.key)) > 0);
    const title = <ReadoutTitle>{bucketLabel(bucket.start, bucket.end, stats.unit, look.locale)}</ReadoutTitle>;
    if (lines.length === 0) return <>{title}<div className="text-text-tertiary">{look.t("statsNoReplies")}</div></>;
    const total = sumFigures(lines.map((line) => bucket.byModel.get(line.key)!));
    return (
      <>
        {title}
        {lines.map((line) => {
          const figures = bucket.byModel.get(line.key)!;
          return (
            <div key={line.key} className="flex items-center gap-1.5">
              <Swatch slot={line.slot} />
              <span className="font-mono">{line.name}</span>
              <b className="ms-auto ps-3 font-medium tabular-nums">
                {metric === "cost" ? costText(line, figures, look, "free") : tokens(value(figures))}
              </b>
            </div>
          );
        })}
        <div className="mt-1 border-t border-rule pt-1">
          <Pairs rows={figurePairs({ local: lines.every((line) => line.local) }, total, look)} />
        </div>
      </>
    );
  };

  return (
    <div ref={host} className="relative">
      <div className="flex flex-wrap gap-x-4 gap-y-1 pb-2 text-[0.75rem] leading-5 text-text-secondary">
        {shown.map((line) => {
          const off = Boolean(selected && line.key !== selected);
          return (
            <span key={line.key} className={`inline-flex items-center gap-1.5 ${off ? "text-text-tertiary" : ""}`}>
              <Swatch slot={line.slot} dim={off} />
              <span className="font-mono">{line.name}</span>
            </span>
          );
        })}
      </div>
      <svg
        width={width}
        height={HEIGHT}
        viewBox={`0 0 ${width} ${HEIGHT}`}
        aria-hidden="true"
        className="block overflow-visible text-[0.6875rem] tabular-nums"
        onMouseLeave={readout.hide}
      >
        {grid.map((v) => (
          <g key={v}>
            <line x1={LABEL_W} x2={width} y1={y(v)} y2={y(v)} stroke="var(--rule)" />
            <text x={LABEL_W - 8} y={y(v) + 4} textAnchor="end" fill="var(--text-tertiary)">
              {axis(v)}
            </text>
          </g>
        ))}
        <text x={LABEL_W - 8} y={BASE + 4} textAnchor="end" fill="var(--text-tertiary)">
          {axis(0)}
        </text>
        {stats.buckets.map((bucket, index) => {
          const x = LABEL_W + index * slot + (slot - barWidth) / 2;
          const parts = stack.filter((line) => value(bucket.byModel.get(line.key)) > 0);
          const columnKey = `chart:${bucket.key}`;
          let below = 0;
          return (
            <g key={bucket.key} onMouseMove={(event) => readout.show(event, columnKey, bucketReadout(bucket))}>
              <rect x={LABEL_W + index * slot} y={0} width={slot} height={BASE} fill="transparent" />
              {parts.map((line, j) => {
                const v = value(bucket.byModel.get(line.key));
                const y0 = y(below);
                const y1 = y(below + v);
                below += v;
                const h = y0 - y1 - (j > 0 ? 2 : 0);
                if (h <= 0.2) return null;
                const r = j === parts.length - 1 ? Math.min(3, barWidth / 2, h) : 0;
                const key = `chart:${bucket.key}:${line.key}`;
                const strong = !hovering || readout.hot === key || readout.hot === columnKey;
                return (
                  <path
                    key={line.key}
                    data-segment={line.key}
                    d={`M${x},${y1 + h}V${y1 + r}q0,-${r} ${r},-${r}H${x + barWidth - r}q${r},0 ${r},${r}V${y1 + h}Z`}
                    fill={selected && line.key !== selected ? "var(--series-dim)" : `var(--series-${line.slot === null ? "other" : line.slot + 1})`}
                    opacity={strong ? 1 : 0.35}
                    onMouseMove={(event) => {
                      event.stopPropagation();
                      readout.show(event, key, segmentReadout(bucket, line));
                    }}
                  />
                );
              })}
            </g>
          );
        })}
        <line x1={LABEL_W} x2={width} y1={BASE} y2={BASE} stroke="var(--rule-strong)" />
        {axisLabels(stats.buckets, stats.unit, slot, look.locale).map((label) => (
          <text
            key={`${label.x}:${label.text}`}
            x={label.x}
            y={HEIGHT - 4}
            textAnchor={label.x - LABEL_W < 20 ? "start" : "middle"}
            fill={label.strong ? "var(--text-secondary)" : "var(--text-tertiary)"}
          >
            {label.text}
          </text>
        ))}
      </svg>
      {/* A table box ignores sr-only's 1px width, so a block holds it; otherwise it widens the page. */}
      <div className="sr-only">
        <table aria-label={chartTitle(metric, stats.unit, look.t)}>
          <thead>
            <tr>
              <td />
              {shown.map((line) => (
                <th key={line.key} scope="col">
                  {line.name}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {stats.buckets
              .filter((bucket) => shown.some((line) => value(bucket.byModel.get(line.key)) > 0))
              .map((bucket) => (
                <tr key={bucket.key}>
                  <th scope="row">{bucketLabel(bucket.start, bucket.end, stats.unit, look.locale)}</th>
                  {shown.map((line) => {
                    const figures = bucket.byModel.get(line.key);
                    return <td key={line.key}>{!figures ? "–" : metric === "cost" ? costText(line, figures, look, "free") : tokens(value(figures))}</td>;
                  })}
                </tr>
              ))}
          </tbody>
        </table>
      </div>
    </div>
  );
}
