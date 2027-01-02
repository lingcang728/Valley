import { createContext, useContext, useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { Figure, HAIRS, looks, roomOf } from "./people";
import { cornerInset, iconInner, iconSvg, reduced, run, smoothPath } from "./kit";
import { markdownToHtml, renderInline, unescape } from "./markdown";

export interface VNode {
  t: string;
  p: Record<string, any>;
  c: Array<string | VNode>;
  v: string;
  /** Names of the event handlers attached to this node (onClick, onChange). */
  e?: string[];
}

export type Fire = (vid: string, event: string, args: unknown[]) => void;

function str(v: unknown, fallback = ""): string {
  return v === undefined || v === null ? fallback : String(v);
}

function num(v: unknown, fallback: number): number {
  const n = Number(v);
  return Number.isFinite(n) ? n : fallback;
}

function hasEvent(v: VNode, name: string): boolean {
  return Array.isArray(v.e) && v.e.includes(name);
}

function childrenText(v: VNode): string {
  let out = "";
  for (const c of v.c || []) {
    if (typeof c === "string") out += c;
    else if (typeof c === "number") out += String(c);
  }
  // Raw inline HTML (e.g. <strong>...</strong>) is forbidden; never show the literal tags.
  return unescape(out.replace(/<\/?[a-zA-Z][^>]*>/g, ""));
}

function cite(p: Record<string, any>): { "data-s"?: string; "data-k"?: string } {
  const out: { "data-s"?: string; "data-k"?: string } = {};
  if (p.s !== undefined && p.s !== null && p.s !== "") out["data-s"] = String(p.s);
  if (p.k) out["data-k"] = String(p.k);
  return out;
}

const COLOR_TOKEN: Record<string, string> = {
  ink: "var(--ink)",
  ink2: "var(--ink2)",
  muted: "var(--ink2)",
  paper: "var(--paper)",
  soft: "var(--soft)",
  soft2: "var(--soft2)",
  line: "var(--line)",
  main: "var(--main)",
  mainSoft: "var(--main-soft)",
  theme: "var(--theme)",
  themeSoft: "var(--theme-soft)",
  c1: "var(--c1)",
  c1Soft: "var(--c1-soft)",
  c2: "var(--c2)",
  c2Soft: "var(--c2-soft)",
  c3: "var(--c3)",
  c3Soft: "var(--c3-soft)",
  caveat: "var(--caveat)",
  caveatSoft: "var(--caveat-soft)",
  caveatMid: "var(--caveat-mid)",
  again: "var(--again)",
  againSoft: "var(--again-soft)",
  "skin-1": "var(--skin-1)", "skin-2": "var(--skin-2)", "skin-3": "var(--skin-3)", "skin-4": "var(--skin-4)", "skin-5": "var(--skin-5)",
  "hair-1": "var(--hair-1)", "hair-2": "var(--hair-2)", "hair-3": "var(--hair-3)", "hair-4": "var(--hair-4)",
  example: "var(--example)",
  exampleSoft: "var(--example-soft)",
  q: "var(--main)",
  qSoft: "var(--main-soft)",
};

function paint(v: unknown, fallback?: string): string | undefined {
  const token = str(v, "");
  if (!token) return fallback;
  if (token === "none" || token === "currentColor" || token === "transparent") return token;
  return COLOR_TOKEN[token] ?? fallback ?? token;
}

function gap(v: unknown): "sm" | "md" | "lg" {
  return v === "sm" || v === "lg" ? v : "md";
}

function align(v: unknown): "start" | "center" | "stretch" {
  return v === "start" || v === "center" ? v : "stretch";
}

function tone(v: unknown, fallback: string): string {
  return v ? String(v) : fallback;
}

const SVG_PRIMS = new Set(["Rect", "Circle", "Ellipse", "Line", "Path", "Arrow", "SvgText", "Group", "Person", "Frame"]);

function renderChildren(v: VNode, fire: Fire): ReactNode {
  const out: ReactNode[] = [];
  const kids = v.c || [];
  let svgRun: VNode[] = [];
  const flushSvg = () => {
    if (!svgRun.length) return;
    const run = svgRun;
    svgRun = [];
    // People next to words, without a drawing around them: each stands on its own, whatever place it was given.
    if (run.every((c) => c.t === "Person")) {
      for (const c of run) {
        const size = Math.min(160, num(c.p.size, 120));
        out.push(
          <svg className="iu-person" key={c.v || "p" + out.length} viewBox="-37 -50 74 100" style={{ width: size * 0.74, height: size }} {...cite(c.p)}>
            <PersonShape p={{ ...c.p, x: 0, y: 0, size: 100 }} own={parts(c)} />
          </svg>
        );
      }
      return;
    }
    // An arrow between two cards has no drawing to stand in: it becomes an arrow of a readable size.
    if (run.every((c) => c.t === "Arrow" || c.t === "Line")) {
      const inRow = v.t === "Row";
      if (run.some((c) => c.t === "Arrow")) {
        const c = run.find((c) => c.t === "Arrow")!;
        out.push(<Tree key={c.v || "a" + out.length} v={{ ...c, t: "Icon", p: { name: inRow ? "arrow-right" : "arrow-down", size: "big", tone: "muted", s: c.p.s, k: c.p.k }, c: [] }} fire={fire} />);
      }
      return;
    }
    // Other parts of a drawing without one around them get it here, and are laid out like any drawing.
    out.push(<Drawing key={"svg" + out.length} v={{ t: "Svg", v: run[0].v, p: { bare: true }, c: run }} />);
  };
  for (let i = 0; i < kids.length; i++) {
    const c = kids[i];
    if (typeof c === "string") {
      if (c.trim()) {
        flushSvg();
        out.push(c);
      }
      continue;
    }
    if (SVG_PRIMS.has(c.t)) {
      svgRun.push(c);
      continue;
    }
    flushSvg();
    out.push(<Tree key={c.v || "n" + i} v={c} fire={fire} />);
  }
  flushSvg();
  return out;
}

function SliderView({ v, p, fire }: { v: VNode; p: Record<string, any>; fire: Fire }) {
  const min = num(p.min, 0);
  const max = num(p.max, 100);
  const step = num(p.step, 1);
  const propVal = Math.min(max, Math.max(min, num(p.value, min)));
  const [val, setVal] = useState(propVal);
  const active = useRef(false);
  const latest = useRef(propVal);
  latest.current = propVal;

  useEffect(() => {
    if (!active.current) setVal(propVal);
  }, [propVal]);

  const enabled = !p.disabled && hasEvent(v, "onChange");
  const shown =
    p.display !== undefined && p.display !== null ? String(p.display) : String(val);

  return (
    <div className={`iu-slider${enabled ? "" : " is-disabled"}`} {...cite(p)}>
      <div className="iu-slider-head">
        <span className="iu-slider-label">{str(p.label)}</span>
        <output className="iu-slider-value">{shown}</output>
      </div>
      <input
        type="range"
        min={min}
        max={max}
        step={step}
        value={val}
        disabled={!enabled}
        aria-label={str(p.label)}
        onPointerDown={() => {
          active.current = true;
        }}
        onPointerUp={() => {
          active.current = false;
        }}
        onPointerCancel={() => {
          active.current = false;
        }}
        onKeyDown={() => {
          active.current = true;
        }}
        onKeyUp={() => {
          active.current = false;
        }}
        onBlur={() => {
          active.current = false;
        }}
        onChange={(e) => {
          const next = Number(e.target.value);
          setVal(next);
          fire(v.v, "onChange", [next]);
        }}
      />
    </div>
  );
}

function CheckboxView({ v, p, fire }: { v: VNode; p: Record<string, any>; fire: Fire }) {
  const propChecked = !!p.checked;
  const [checked, setChecked] = useState(propChecked);

  useEffect(() => {
    setChecked(propChecked);
  }, [propChecked]);

  const enabled = !p.disabled && hasEvent(v, "onChange");
  return (
    <label className={`iu-check${enabled ? "" : " is-disabled"}`} {...cite(p)}>
      <input
        type="checkbox"
        checked={checked}
        disabled={!enabled}
        onChange={(e) => {
          const next = e.target.checked;
          setChecked(next);
          fire(v.v, "onChange", [next]);
        }}
      />
      <span className="iu-check-label">{childrenText(v)}</span>
    </label>
  );
}

function svgStyle(p: Record<string, any>): CSSProperties {
  const style: CSSProperties = {};
  const fill = paint(p.fill);
  const stroke = paint(p.stroke);
  if (fill !== undefined) style.fill = fill;
  if (stroke !== undefined) style.stroke = stroke;
  if (p.opacity !== undefined && p.opacity !== null) style.opacity = num(p.opacity, 1);
  return style;
}

function svgStroke(p: Record<string, any>): {
  strokeWidth?: number;
  strokeDasharray?: string;
} {
  const out: { strokeWidth?: number; strokeDasharray?: string } = {};
  if (p.strokeWidth !== undefined && p.strokeWidth !== null) out.strokeWidth = num(p.strokeWidth, 2);
  if (p.dash) out.strokeDasharray = str(p.dash);
  return out;
}

function ArrowShape({ p }: { p: Record<string, any> }) {
  const x1 = num(p.x1, 0);
  const y1 = num(p.y1, 0);
  const x2 = num(p.x2, 0);
  const y2 = num(p.y2, 0);
  const color = paint(p.stroke, "var(--ink)")!;
  const sw = num(p.strokeWidth, 2.5);
  const len = Math.hypot(x2 - x1, y2 - y1) || 1;
  // `bend` pushes the middle of the line sideways; the head follows the end of the curve.
  // More than this would be a hairpin beside its two ends, not a curve between them.
  const bend = Math.max(-0.7 * len, Math.min(0.7 * len, num(p.bend, 0))) * 2;
  const cx = (x1 + x2) / 2 - ((y2 - y1) / len) * bend;
  const cy = (y1 + y2) / 2 + ((x2 - x1) / len) * bend;
  const [fx, fy] = bend ? [cx, cy] : [x1, y1];
  const run = Math.hypot(x2 - fx, y2 - fy) || 1;
  const ux = (x2 - fx) / run;
  const uy = (y2 - fy) / run;
  const head = Math.min(14, Math.max(8, len * 0.24));
  const half = head * 0.46;
  const bx = x2 - ux * head;
  const by = y2 - uy * head;
  const at = (a: number, b: number) => `${a.toFixed(2)},${b.toFixed(2)}`;
  return (
    <g>
      <path
        d={`M${at(x1, y1)} Q${at(bend ? cx : (x1 + x2) / 2, bend ? cy : (y1 + y2) / 2)} ${at(x2 - ux * head * 0.7, y2 - uy * head * 0.7)}`}
        style={{ stroke: color, fill: "none" }}
        strokeWidth={sw}
        strokeDasharray={p.dash ? str(p.dash) : undefined}
      />
      <path d={`M${at(x2, y2)} L${at(bx - uy * half, by + ux * half)} L${at(bx + uy * half, by - ux * half)} Z`} style={{ fill: color }} />
    </g>
  );
}

const parts = (v: VNode) => v.c?.filter((c): c is VNode => typeof c !== "string");

/** A person; how they look and stand is in people.tsx. */
function PersonShape({ p, own }: { p: Record<string, any>; own?: VNode[] }) {
  const tone = str(p.tone, "theme");
  return (
    <g transform={`translate(${num(p.x, 0)} ${num(p.y, 0)}) scale(${num(p.size, 120) / 100})`}>
      <Figure p={p} color={paint(tone, "var(--theme)")!} soft={paint(COLOR_TOKEN[`${tone}Soft`] ? `${tone}Soft` : "soft2")!}>
        {/* What the note adds to this person, in the person's own coordinates. */}
        {own?.map((c, i) => <SvgShape key={c.v || i} v={c} />)}
      </Figure>
    </g>
  );
}

const LOW_WINDOW = 84;

/** An empty screen, phone or sheet of paper. What is on it is drawn on top. */
function FrameShape({ p }: { p: Record<string, any> }) {
  const [x, y, w, h] = [num(p.x, 0), num(p.y, 0), num(p.width, 200), num(p.height, 140)];
  const box = (a: number, b: number, c: number, d: number, r: number) => smoothPath(a, b, Math.max(1, c), Math.max(1, d), r * cornerInset());
  const edge = { fill: "var(--paper)", stroke: "var(--line)" };
  if (p.kind === "phone")
    return (
      <g>
        <path d={box(x, y, w, h, 20)} style={{ fill: "var(--ink)" }} />
        <path d={box(x + 6, y + 6, w - 12, h - 12, 15)} style={{ fill: "var(--paper)" }} />
        <path d={`M${x + w / 2 - 14},${y + 15} h28`} style={{ stroke: "var(--ink)" }} strokeWidth={5} strokeLinecap="round" />
      </g>
    );
  if (p.kind === "paper") {
    const fold = Math.min(24, w / 4, h / 4);
    return (
      <g strokeWidth={2} strokeLinejoin="round">
        <path d={`M${x},${y} H${x + w - fold} L${x + w},${y + fold} V${y + h} H${x} Z`} style={edge} />
        <path d={`M${x + w - fold},${y} V${y + fold} H${x + w} Z`} style={{ fill: "var(--soft2)", stroke: "var(--line)" }} />
      </g>
    );
  }
  // Too low for a title bar and something under it: a plain box, its title above.
  if (h < LOW_WINDOW)
    return (
      <g strokeWidth={2}>
        <path d={box(x, y, w, h, 14)} style={edge} />
        {p.title ? (
          <text x={x + w / 2} y={y - 9} fontSize={16} textAnchor="middle" className="iu-rim" style={{ fill: "var(--ink2)", strokeWidth: 6 }}>
            {str(p.title)}
          </text>
        ) : null}
      </g>
    );
  return (
    <g strokeWidth={2}>
      <path d={box(x, y, w, h, 14)} style={edge} />
      {[0, 1, 2].map((i) => (
        <circle key={i} cx={x + 18 + i * 14} cy={y + 17} r={4} style={{ fill: "var(--line)" }} />
      ))}
      {p.title ? (
        <text x={x + 64} y={y + 23} fontSize={16} style={{ fill: "var(--ink2)" }}>
          {str(p.title)}
        </text>
      ) : null}
      <path d={`M${x},${y + 34} H${x + w}`} style={{ stroke: "var(--line)" }} />
    </g>
  );
}

function SvgShape({ v }: { v: VNode }) {
  const p = v.p || {};
  switch (v.t) {
    case "Rect": {
      const x = num(p.x, 0);
      const y = num(p.y, 0);
      const w = num(p.width, 0);
      const h = num(p.height, 0);
      const r = num(p.rx, 0);
      const style = svgStyle(p);
      const stroke = svgStroke(p);
      if (r > 0 && w > 0 && h > 0) {
        return (
          <path
            d={smoothPath(x, y, w, h, r * cornerInset())}
            style={style}
            strokeWidth={stroke.strokeWidth}
            strokeDasharray={stroke.strokeDasharray}
            {...cite(p)}
          />
        );
      }
      return (
        <rect
          x={x}
          y={y}
          width={w}
          height={h}
          style={style}
          strokeWidth={stroke.strokeWidth}
          strokeDasharray={stroke.strokeDasharray}
          {...cite(p)}
        />
      );
    }
    case "Circle":
      return (
        <circle
          cx={num(p.cx, 0)}
          cy={num(p.cy, 0)}
          r={num(p.r, 0)}
          style={svgStyle(p)}
          strokeWidth={svgStroke(p).strokeWidth}
          strokeDasharray={svgStroke(p).strokeDasharray}
          {...cite(p)}
        />
      );
    case "Ellipse":
      return <ellipse cx={num(p.cx, 0)} cy={num(p.cy, 0)} rx={num(p.rx, 0)} ry={num(p.ry, 0)} style={svgStyle(p)} {...svgStroke(p)} {...cite(p)} />;
    case "Group":
      return (
        <g
          transform={`translate(${num(p.x, 0)} ${num(p.y, 0)}) rotate(${num(p.rotate, 0)}) scale(${num(p.scale, 1)})`}
          style={svgStyle(p)}
          {...cite(p)}
        >
          {renderSvgChildren(v)}
        </g>
      );
    case "Person":
      return <g {...cite(p)}><PersonShape p={p} own={parts(v)} /></g>;
    case "Frame":
      return <g {...cite(p)}><FrameShape p={p} /></g>;
    case "Icon": {
      // Placed by its middle, like everything a person would point at.
      const size = p.size === "big" ? 56 : num(p.size, 40);
      return (
        <g
          transform={`translate(${num(p.x, 0) - size / 2} ${num(p.y, 0) - size / 2}) scale(${size / 24})`}
          style={{ stroke: paint(p.tone ?? p.stroke, "var(--theme)"), fill: "none" }}
          strokeWidth={1.75}
          strokeLinecap="round"
          strokeLinejoin="round"
          {...cite(p)}
          dangerouslySetInnerHTML={{ __html: iconInner(str(p.name)) }}
        />
      );
    }
    case "Line":
      return (
        <line
          x1={num(p.x1, 0)}
          y1={num(p.y1, 0)}
          x2={num(p.x2, 0)}
          y2={num(p.y2, 0)}
          style={{ stroke: paint(p.stroke, "var(--ink)"), opacity: p.opacity !== undefined ? num(p.opacity, 1) : undefined }}
          strokeWidth={svgStroke(p).strokeWidth ?? 2}
          strokeDasharray={svgStroke(p).strokeDasharray}
          {...cite(p)}
        />
      );
    case "Path":
      return (
        <path
          d={str(p.d)}
          style={svgStyle(p)}
          strokeWidth={svgStroke(p).strokeWidth}
          strokeDasharray={svgStroke(p).strokeDasharray}
          {...cite(p)}
        />
      );
    case "Arrow":
      return <g {...cite(p)}><ArrowShape p={p} /></g>;
    case "SvgText": {
      const anchor: "start" | "middle" | "end" =
        p.anchor === "middle" || p.anchor === "end" ? p.anchor : "start";
      return (
        <text
          x={num(p.x, 0)}
          y={num(p.y, 0)}
          textAnchor={anchor}
          fontSize={Math.max(p.tight ? 13 : 16, num(p.size, 16))}
          fontWeight={num(p.weight, 400)}
          className={p.rim ? "iu-rim" : undefined}
          style={{ fill: paint(p.fill, "var(--ink2)") }}
          {...cite(p)}
        >
          {/* A label that tidy() broke into lines. */}
          {Array.isArray(p.rows) ? p.rows.map((t: string, i: number) => <tspan key={i} x={num(p.x, 0)} dy={i ? "1.25em" : 0}>{t}</tspan>) : childrenText(v)}
        </text>
      );
    }
    default:
      return null;
  }
}

/** What a `When` shows inside a drawing are shapes like the others around it. */
function shown(kids: Array<string | VNode>): Array<string | VNode> {
  return kids.flatMap((k) => (typeof k === "string" || k.t !== "When" ? [k] : k.p.show ? shown(k.c || []) : []));
}

interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
}

const textWidth = (text: string, size: number, bold = false) => [...text].reduce((n, c) => n + (c > "\u2e80" ? size : size * (bold ? 0.6 : 0.55)), 0);
const overlap = (a: Box, b: Box, room = 2) => a.x + room < b.x + b.w && a.x + a.w - room > b.x && a.y + room < b.y + b.h && a.y + a.h - room > b.y;

/** The room a shape takes, for labels to keep clear of. `solid` things never carry a label; others may, if it fits. */
function boxOf(k: VNode): (Box & { solid: boolean }) | null {
  const n = (key: string, d = 0) => num(k.p[key], d);
  const filled = k.p.fill !== undefined && !["none", "transparent"].includes(String(k.p.fill));
  const bordered = k.p.stroke !== undefined && k.p.stroke !== "none";
  switch (k.t) {
    case "Rect":
      return filled || bordered ? { x: n("x"), y: n("y"), w: n("width"), h: n("height"), solid: false } : null;
    case "Frame":
      return { x: n("x"), y: n("y"), w: n("width", 200), h: n("height", 140), solid: false };
    case "Circle":
      return filled ? { x: n("cx") - n("r"), y: n("cy") - n("r"), w: n("r") * 2, h: n("r") * 2, solid: false } : null;
    case "Ellipse":
      return filled ? { x: n("cx") - n("rx"), y: n("cy") - n("ry"), w: n("rx") * 2, h: n("ry") * 2, solid: false } : null;
    case "Icon": {
      const r = (k.p.size === "big" ? 56 : n("size", 40)) / 2;
      return { x: n("x") - r, y: n("y") - r, w: r * 2, h: r * 2, solid: true };
    }
    case "Person": {
      const size = n("size", 120);
      const { body } = roomOf(k.p);
      return { x: n("x") - size * body.r, y: n("y") + size * body.top, w: size * body.r * 2, h: size * (0.5 - body.top), solid: true };
    }
    case "Line":
      // Only level lines, such as the ground: a label crossing one looks struck through.
      return Math.abs(n("y1") - n("y2")) < 3 ? { x: Math.min(n("x1"), n("x2")), y: n("y1") - 2, w: Math.abs(n("x2") - n("x1")), h: 4, solid: true } : null;
    default:
      return null;
  }
}

/**
 * Small slips in a drawing are put right here. Nothing covers a face: a label goes above the head
 * instead, an object beside it. A label that would lie half over a shape, an icon, a line or an earlier
 * label moves to the nearest free place; one that belongs into a box but is too wide for it is broken into
 * two lines or set a little smaller. Labels are drawn last, so nothing drawn later hides them.
 */
export function tidy(given: Array<string | VNode>): Array<string | VNode> {
  const kids = shown(given);
  const nodes = kids.filter((k): k is VNode => typeof k !== "string");
  const heads = nodes.flatMap((k) => {
    if (k.t !== "Person") return [];
    const size = num(k.p.size, 120);
    const { head } = roomOf(k.p);
    return [{ x: num(k.p.x, 0), top: num(k.p.y, 0) + size * head.top, h: size * head.h, r: size * head.r }];
  });
  const met = new Map<string, Record<string, any>>();
  const things = kids.map((k) => {
    if (typeof k !== "string" && k.t === "Person") return { ...k, p: apart(k.p, met) };
    if (typeof k === "string" || k.t !== "Icon") return k;
    const [x, y, r] = [num(k.p.x, 0), num(k.p.y, 0), num(k.p.size, 40) / 2];
    const h = heads.find((h) => Math.abs(x - h.x) < h.r + r * 0.7 && y + r > h.top + 4 && y - r < h.top + h.h * 0.9);
    return h ? { ...k, p: { ...k.p, x: h.x + (x < h.x ? -1 : 1) * (h.r + r + 8) } } : k;
  });
  // The title bar of a window belongs to its title: what is drawn on it by mistake goes just below.
  const bars = nodes.flatMap((k) => (k.t === "Frame" && (k.p.kind ?? "window") === "window" && num(k.p.height, 140) >= LOW_WINDOW ? [{ x: num(k.p.x, 0), y: num(k.p.y, 0), w: num(k.p.width, 200), h: 36, solid: true, room: num(k.p.height, 140) - 36 }] : []));
  things.forEach((k, i) => {
    if (typeof k === "string" || k.t !== "Icon") return;
    const me = boxOf(k)!;
    const bar = bars.find((b) => overlap(me, b) && me.x > b.x && me.x + me.w < b.x + b.w && me.y > b.y && b.room > me.h + 6);
    if (bar) things[i] = { ...k, p: { ...k.p, y: bar.y + bar.h + 5 + me.h / 2 } };
  });
  const boxes = things
    .flatMap((k) => {
      const b = typeof k === "string" ? null : boxOf(k);
      return b && b.w > 0 && b.h > 0 ? [b] : [];
    })
    .concat(bars);
  const placed: Box[] = [];
  const labels: VNode[] = [];
  for (const k of things) {
    if (typeof k === "string" || k.t !== "SvgText") continue;
    const text = childrenText(k);
    let size = Math.max(16, num(k.p.size, 16));
    const bold = num(k.p.weight, 400) >= 600;
    let w = textWidth(text, size, bold);
    const p: Record<string, any> = { ...k.p };
    const left = (width: number) => num(p.x, 0) - (p.anchor === "middle" ? width / 2 : p.anchor === "end" ? width : 0);
    const at = num(k.p.y, 0);
    const box = (y: number, rows = 1): Box => ({ x: left(w), y: y - size * 0.86, w, h: size * (1.08 + (rows - 1) * 1.25) });
    // The smallest box the label starts in carries it, unless that is only a bar or a chart column. Not its
    // middle: that of a label too long for its box can lie outside.
    const reach = Math.min(w / 2, size * 1.2);
    const mid = { x: num(p.x, 0) + (p.anchor === "middle" ? 0 : p.anchor === "end" ? -reach : reach), y: at - size * 0.32 };
    const home = boxes
      .filter((b) => !b.solid && mid.x > b.x && mid.x < b.x + b.w && mid.y > b.y && mid.y < b.y + b.h && b.w > w * 0.6 && b.h > size * 1.1)
      .sort((a, b) => a.w * a.h - b.w * b.h)[0];
    let rows: string[] | null = null;
    // The room in the box, beside an icon that stands in the same row.
    let [lo, hi] = home ? [home.x + 7, home.x + home.w - 7] : [0, 0];
    if (home)
      for (const b of boxes) {
        if (!b.solid || b.w > home.w * 0.7 || b.y > mid.y || b.y + b.h < mid.y || b.x < home.x || b.x + b.w > home.x + home.w) continue;
        if (b.x + b.w / 2 < mid.x) lo = Math.max(lo, b.x + b.w + 5);
        else hi = Math.min(hi, b.x - 5);
      }
    const fit = hi - lo;
    if (home && fit > size * 2 && w > fit) {
      // As large as it can be: first in more lines, then a little smaller.
      const from = size;
      for (; size >= 13; size -= 1) {
        rows = wrap(text, fit, size, bold);
        if (rows && home.h >= size * (1.25 * rows.length + 0.4)) break;
        rows = null;
      }
      size = Math.max(13, size);
      if (size < from) (p.size = size), (p.tight = true);
      rows ??= [text];
      w = Math.max(...rows.map((t) => textWidth(t, size, bold)));
      p.y = Math.max(home.y + size * 1.1, Math.min(home.y + home.h - size * (1.25 * (rows.length - 1) + 0.4), at - size * 0.62 * (rows.length - 1)));
      if (w > fit) (p.x = (lo + hi) / 2), (p.anchor = "middle");
    }
    // Centred in its room it can lean out on neither side.
    if (home && w <= fit + 1 && (left(w) < lo - 1 || left(w) + w > hi + 1)) (p.x = (lo + hi) / 2), (p.anchor = "middle");
    const inHome = (b: Box) => !home || (b.x >= home.x - 1 && b.x + b.w <= home.x + home.w + 1 && b.y >= home.y - 1 && b.y + b.h <= home.y + home.h + 1);
    const face = heads.find((h) => left(w) < h.x + h.r && left(w) + w > h.x - h.r && at > h.top - 4 && at - size * 0.8 < h.top + h.h);
    const start = face ? face.top - 12 : num(p.y, 0);
    // Boxes around the label's own box are its background, not in its way.
    const around = (b: Box & { solid?: boolean }) => home && !b.solid && b.x <= home.x + 1 && b.y <= home.y + 1 && b.x + b.w >= home.x + home.w - 1 && b.y + b.h >= home.y + home.h - 1;
    const wide = (b: Box) => !home && b.w > 300 && b.h > 120 && mid.x > b.x && mid.x < b.x + b.w && mid.y > b.y && mid.y < b.y + b.h;
    const hits = (y: number) => {
      const me = box(y, rows?.length);
      return [...boxes.filter((b) => b !== home && !around(b) && !wide(b)), ...placed].filter((b) => overlap(me, b)).concat(heads.map((h) => ({ x: h.x - h.r, y: h.top, w: h.r * 2, h: h.h })).filter((b) => overlap(me, b)));
    };
    let y = start;
    if (hits(y).length) {
      // Just above or just below whatever is in the way, the nearest free one first.
      const near = [...boxes, ...placed]
        .flatMap((b) => [b.y - size * 0.3 - 4, b.y + b.h + size * 0.86 + 5])
        .filter((c) => Math.abs(c - start) < 96 && (!face || c <= start + 1) && inHome({ ...box(c, rows?.length), x: home?.x ?? 0, w: 1 }))
        .sort((a, b) => Math.abs(a - start) - Math.abs(b - start));
      const free = near.find((c) => !hits(c).length);
      // No free place: it stays, but never on top of another label.
      if (free !== undefined) y = free;
      else for (let n = 0; n < 6 && placed.some((b) => overlap(box(y), b)); n++) y += (face ? -1 : 1) * size * 1.3;
    }
    placed.push(box(y, rows?.length));
    p.y = y;
    // On the open ground a label gets a rim in the ground's colour, so a line behind it does not cross the words.
    if (!home && !boxes.some((b) => !b.solid && overlap(box(y), b))) p.rim = true;
    if (rows && rows.length > 1) p.rows = rows;
    labels.push({ ...k, p });
  }
  return [...things.filter((k) => typeof k === "string" || k.t !== "SvgText"), ...labels];
}

/** A label in at most three lines that fit, broken at spaces and marks, in Chinese also between characters. */
function wrap(text: string, room: number, size: number, bold: boolean): string[] | null {
  const parts = text.match(/[\u2e80-\u9fff][，。、）」！？]?|[^\s\u2e80-\u9fff]+|\s+/g) ?? [text];
  const rows = [""];
  for (const part of parts) {
    if (textWidth((rows.at(-1) + part).trim(), size, bold) <= room) rows[rows.length - 1] += part;
    else rows.push(part);
  }
  const out = rows.map((r) => r.replace(/^[\s·/]+|[\s·/]+$/g, "")).filter(Boolean);
  return out.length <= 3 && out.every((r) => textWidth(r, size, bold) <= room) ? out : null;
}

const CLOTHES = ["theme", "c1", "c2", "c3"];

/** Two people in one drawing never share hair or the colour of their clothes, or they melt into one shape. */
function apart(p: Record<string, any>, met: Map<string, Record<string, any>>): Record<string, any> {
  const who = String(p.who || `${met.size}`);
  const known = met.get(who);
  if (known) return { ...p, ...known };
  const others = [...met.values()];
  const mine = { hair: looks(p).hair as string, tone: str(p.tone, "theme") };
  if (others.some((o) => o.hair === mine.hair)) mine.hair = HAIRS.find((h) => !others.some((o) => o.hair === h)) ?? mine.hair;
  if (others.some((o) => o.tone === mine.tone)) mine.tone = CLOTHES.find((t) => !others.some((o) => o.tone === t)) ?? mine.tone;
  met.set(who, mine);
  return { ...p, ...mine };
}

/** True while the block is still being written. */
export const Drafting = createContext(false);

// Batch SVG `getBBox()` reads across all mounted `<Drawing>` elements so opening a note triggers
// 1 layout instead of N interleaved read-write layout thrashes, and cache the computed `viewBox` per VNode.
const viewBoxCache = new WeakMap<VNode, string>();
interface DrawingJob {
  el: SVGSVGElement;
  v: VNode;
  given: string;
  first: React.MutableRefObject<boolean>;
  stopRef: React.MutableRefObject<(() => void) | null>;
}
let pendingDrawings: DrawingJob[] = [];
let drawingFlushScheduled = false;

function flushDrawings() {
  drawingFlushScheduled = false;
  const jobs = pendingDrawings;
  pendingDrawings = [];
  // Phase 1 (READ ONLY): measure all SVGs in one single browser layout pass.
  const measured = jobs.map((job) => {
    if (!job.el.isConnected) return null;
    const b = job.el.getBBox();
    const cw = job.el.clientWidth;
    const cur = job.el.getAttribute("viewBox");
    return { job, b, cw, cur };
  });
  // Phase 2 (WRITE ONLY): apply all viewBox updates with zero interleaved forced layouts.
  for (const item of measured) {
    if (!item) continue;
    const { job, b, cw, cur } = item;
    if (!b.width || !b.height) {
      job.el.setAttribute("viewBox", job.given);
      continue;
    }
    const w = Math.max(cw * 0.56, b.width + 40);
    const to = [b.x + b.width / 2 - w / 2, b.y - 20, w, Math.max(96, b.height + 40)];
    const toStr = to.map((n) => n.toFixed(2)).join(" ");
    viewBoxCache.set(job.v, toStr);
    const from = (cur ?? job.given).split(/[\s,]+/).map(Number);
    if (from.every((n, i) => Math.abs(n - to[i]) < 1)) continue;
    const jump = job.first.current || reduced() || from.length !== 4 || from.some((n) => !Number.isFinite(n));
    job.first.current = false;
    if (jump) {
      job.el.setAttribute("viewBox", toStr);
      continue;
    }
    const set = (k: number) => job.el.setAttribute("viewBox", to.map((n, i) => (from[i] + (n - from[i]) * k).toFixed(2)).join(" "));
    job.stopRef.current = run(set);
  }
}

/**
 * A drawing, framed to what is in it. The model guesses the height before it has drawn anything, which
 * leaves empty paper or cuts something off. While it is drawn the given frame stays, so nothing jumps.
 */
function Drawing({ v }: { v: VNode }) {
  const p = v.p || {};
  const drafting = useContext(Drafting);
  const svg = useRef<SVGSVGElement>(null);
  const given = str(p.viewBox, "0 0 640 360");
  const cachedVb = !drafting ? viewBoxCache.get(v) : undefined;
  const first = useRef(!cachedVb);
  const stopRef = useRef<(() => void) | null>(null);
  useLayoutEffect(() => {
    const el = svg.current;
    if (!el) return;
    stopRef.current?.();
    stopRef.current = null;
    if (drafting) {
      first.current = false;
      el.setAttribute("viewBox", given);
      return;
    }
    if (cachedVb) {
      first.current = false;
      el.setAttribute("viewBox", cachedVb);
      return;
    }
    const job: DrawingJob = { el, v, given, first, stopRef };
    pendingDrawings.push(job);
    if (!drawingFlushScheduled) {
      drawingFlushScheduled = true;
      queueMicrotask(flushDrawings);
    }
    return () => {
      stopRef.current?.();
      stopRef.current = null;
      const idx = pendingDrawings.indexOf(job);
      if (idx >= 0) pendingDrawings.splice(idx, 1);
    };
  }, [v, drafting, given, cachedVb]);
  return (
    <figure className={`iu-figure${p.bare ? " is-bare" : ""}`} {...cite(p)}>
      <svg ref={svg} className="iu-svg" viewBox={cachedVb ?? (drafting ? given : undefined)} role="img" aria-label={p.label ? str(p.label) : undefined}>
        {renderSvgChildren(v)}
      </svg>
    </figure>
  );
}

function renderSvgChildren(v: VNode): ReactNode {
  const out: ReactNode[] = [];
  const kids = tidy(v.c || []);
  for (let i = 0; i < kids.length; i++) {
    const c = kids[i];
    if (typeof c === "string") continue;
    out.push(<SvgShape key={c.v || "s" + i} v={c} />);
  }
  return out;
}

export function Tree({ v, fire }: { v: VNode; fire: Fire }) {
  const p = v.p || {};

  switch (v.t) {
    case "Stack":
      return (
        <div className={`iu-stack iu-gap-${gap(p.gap)}`} {...cite(p)}>
          {renderChildren(v, fire)}
        </div>
      );

    case "Row":
      return (
        <div className={`iu-row iu-gap-${gap(p.gap)} iu-align-${align(p.align)}`} {...cite(p)}>
          {renderChildren(v, fire)}
        </div>
      );

    case "Card":
      return (
        <div className={`iu-card iu-tone-${tone(p.tone, "soft")}`} {...cite(p)}>
          {renderChildren(v, fire)}
        </div>
      );

    case "Heading": {
      const level = Math.min(4, Math.max(2, Math.round(num(p.level, 3))));
      const Tag: "h4" | "h5" | "h6" = level === 2 ? "h4" : level === 3 ? "h5" : "h6";
      return (
        <Tag
          className={`iu-heading iu-h${level}`}
          {...cite(p)}
          dangerouslySetInnerHTML={{ __html: renderInline(childrenText(v)) }}
        />
      );
    }

    case "Text":
      return (
        <p
          className={`iu-text iu-size-${str(p.size, "md")} iu-tone-${tone(p.tone, "ink")}`}
          {...cite(p)}
          dangerouslySetInnerHTML={{ __html: renderInline(childrenText(v)) }}
        />
      );

    case "Badge":
      return (
        <span className={`iu-badge iu-tone-${tone(p.tone, "theme")}`} {...cite(p)}>
          {childrenText(v)}
        </span>
      );

    case "Stat":
      return (
        <div className={`iu-stat iu-stat-${tone(p.tone, "ink")}`} {...cite(p)}>
          <div className="iu-stat-label">{str(p.label)}</div>
          <div className="iu-stat-value">{str(p.value)}</div>
        </div>
      );

    case "Icon": {
      const big = p.size === "big";
      return (
        <span
          className={`iu-icon iu-icon-tone-${tone(p.tone, "theme")}`}
          {...cite(p)}
          dangerouslySetInnerHTML={{ __html: iconSvg(str(p.name), big ? "big" : "") }}
        />
      );
    }

    case "Bubble":
      return (
        <div className={`iu-bubble-row is-${p.side === "right" ? "right" : "left"}`} {...cite(p)}>
          {p.who ? <span className="iu-bubble-who">{str(p.who)}</span> : null}
          <p
            className={`iu-bubble iu-tone-${tone(p.tone, p.side === "right" ? "theme" : "soft")}`}
            dangerouslySetInnerHTML={{ __html: renderInline(childrenText(v)) }}
          />
        </div>
      );

    case "Divider":
      return <hr className="iu-divider" {...cite(p)} />;

    case "Button": {
      const clickable = hasEvent(v, "onClick");
      return (
        <button
          type="button"
          className={`iu-btn iu-btn-${str(p.variant, "soft")}`}
          disabled={!!p.disabled}
          onClick={clickable ? () => fire(v.v, "onClick", []) : undefined}
          {...cite(p)}
        >
          {childrenText(v)}
        </button>
      );
    }

    case "Slider":
      return <SliderView v={v} p={p} fire={fire} />;

    case "Checkbox":
      return <CheckboxView v={v} p={p} fire={fire} />;

    case "Progress": {
      const max = num(p.max, 100) || 100;
      const value = Math.max(0, Math.min(max, num(p.value, 0)));
      return (
        <div className="iu-progress" {...cite(p)}>
          <div
            className={`iu-progress-bar iu-fill-${tone(p.tone, "theme")}`}
            style={{ width: `${(value / max) * 100}%` }}
          />
        </div>
      );
    }

    case "Code": {
      const lines: string[] = Array.isArray(p.lines)
        ? p.lines.map((x: unknown) => String(x))
        : childrenText(v).split("\n");
      const highlight = new Set<number>(
        Array.isArray(p.highlight) ? p.highlight.map((n: unknown) => Number(n)) : []
      );
      return (
        <pre className="iu-code" {...cite(p)}>
          {lines.map((line, i) => (
            <span key={i} className={`iu-code-line${highlight.has(i + 1) ? " is-hl" : ""}`}>
              {line || " "}
            </span>
          ))}
        </pre>
      );
    }

    case "Table": {
      const head: string[] = Array.isArray(p.head) ? p.head.map((x: unknown) => String(x)) : [];
      const rows: any[] = Array.isArray(p.rows) ? p.rows : [];
      return (
        <div className="iu-table-wrap" {...cite(p)}>
          <table className="iu-table">
            {head.length > 0 && (
              <thead>
                <tr>
                  {head.map((h, i) => (
                    <th key={i} dangerouslySetInnerHTML={{ __html: renderInline(h) }} />
                  ))}
                </tr>
              </thead>
            )}
            <tbody>
              {rows.map((row, ri) => {
                const isObj = row && typeof row === "object" && !Array.isArray(row);
                const cells: unknown[] = Array.isArray(row) ? row : isObj && Array.isArray(row.cells) ? row.cells : [];
                const rowAttrs = isObj
                  ? {
                      "data-s": row.s ? String(row.s) : undefined,
                      "data-k": row.k ? String(row.k) : undefined,
                    }
                  : {};
                return (
                  <tr key={ri} {...rowAttrs}>
                    {cells.map((cell, ci) => (
                      <td key={ci} dangerouslySetInnerHTML={{ __html: renderInline(cell) }} />
                    ))}
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      );
    }

    case "Svg":
      return <Drawing v={v} />;

    case "When":
      if (!p.show) return null;
      return <>{renderChildren(v, fire)}</>;

    case "Markdown":
      return (
        <div
          className="iu-md"
          {...cite(p)}
          dangerouslySetInnerHTML={{ __html: markdownToHtml(p.md || "") }}
        />
      );

    default: {
      // Unknown tags never become a visible "Unsupported component" error banner: keep whatever
      // children the model wrote so the note still reads normally.
      const text = childrenText(v);
      const child = renderChildren(v, fire);
      const hasChild = Array.isArray(child) && child.length > 0;
      if (hasChild) return <div className="iu-stack iu-gap-md" {...cite(p)}>{child}</div>;
      if (text.trim()) return <p className="iu-text iu-size-md iu-tone-ink" {...cite(p)}>{text}</p>;
      return null;
    }
  }
}
