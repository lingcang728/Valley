import type { ReactNode } from "react";
import { iconInner } from "./kit";

/**
 * People in drawings: flat figures with small heads and big, simple bodies. Who someone is shows in the
 * outline (build, hair, hat, clothes), what they do in arms, pose and the thing they hold, how they feel in
 * the posture and the face. Everyone called by the same `who` looks the same everywhere, and different people
 * look different, faces included. A note may add shapes of its own as children, in the same coordinates.
 *
 * All shapes stand in a box from -50 to 50, feet or lower edge at 50, head around (0, -31).
 */

type Hair = "short" | "swept" | "long" | "bob" | "bun" | "ponytail" | "curly" | "bald" | "beard" | "cap" | "scarf" | "afro" | "braids" | "wavy" | "mohawk";
type Build = "broad" | "slim" | "round" | "tall";
type Wear = "plain" | "shirt" | "tie" | "coat" | "hoodie" | "glasses" | "headphones" | "neckerchief" | "apron" | "labcoat" | "overalls" | "stripes" | "turtleneck";
type Pose = "bust" | "stand" | "walk" | "sit";
type Arms = "down" | "hold" | "wave" | "point" | "think" | "open";
type Hat = "beanie" | "hardhat" | "chef" | "grad" | "sunhat";

export const HAIRS: Hair[] = ["swept", "bob", "curly", "beard", "long", "afro", "short", "bun", "wavy", "bald", "ponytail", "braids"];
const BUILDS: Build[] = ["broad", "slim", "round", "tall"];
const WEARS: Wear[] = ["plain", "shirt", "hoodie", "coat", "glasses", "stripes", "turtleneck", "neckerchief", "overalls"];
const POSES: Pose[] = ["bust", "stand", "walk", "sit"];
const ARMS: Arms[] = ["down", "hold", "wave", "point", "think", "open"];

const BODY: Record<Build, string> = {
  broad: "M-36,50 C-39,12 -29,-6 -7,-12 L7,-12 C29,-6 39,12 36,50 Z",
  slim: "M-23,50 C-25,18 -20,-7 -6,-12 L6,-12 C20,-7 25,18 23,50 Z",
  round: "M-33,50 C-46,24 -30,-7 -6,-11 L6,-11 C30,-7 46,24 33,50 Z",
  tall: "M-34,50 L-22,3 C-20,-8 -13,-13 -5,-13 L5,-13 C13,-13 20,-8 22,3 L34,50 Z",
};

/** Hair behind the head, and over it. */
const HAIR: Record<Hair, { back?: string; front?: string; tint?: boolean }> = {
  short: { front: "M-11.8,-30 C-13.5,-43 -6,-47.5 1,-47 C10,-47 13.5,-41 11.8,-30 C10,-37 6,-39.5 0,-39.5 C-6,-39.5 -10,-37 -11.8,-30 Z" },
  swept: { front: "M-11.8,-29 C-15,-43 -6,-51 7,-50 C16,-48 14,-38 11.8,-31 C10,-37 5,-41 -2,-38.5 C-7,-37 -10,-34 -11.8,-29 Z" },
  long: {
    back: "M-14,-31 C-16,-51 16,-51 14,-31 C13,-19 20,-9 17,3 C8,8 -8,8 -17,3 C-20,-9 -13,-19 -14,-31 Z",
    front: "M-11.8,-28 C-13,-42 -5,-46 1,-46 C9,-46 13,-41 11.8,-28 C10,-36 7,-40 3,-41.5 C-1,-38 -8,-37 -11.8,-28 Z",
  },
  bob: { back: "M-14.5,-32 C-16,-51 16,-51 14.5,-32 L16,-18 C9,-14.5 -9,-14.5 -16,-18 Z", front: "M-12.4,-30 C-14.5,-52 14.5,-52 12.4,-30 C7,-36 -7,-36 -12.4,-30 Z" },
  bun: { back: "M0,-58 a6.5,6.5 0 1 1 -0.01,0 Z", front: "M-11.8,-30 C-13.5,-43 -6,-47.5 0,-47.5 C6,-47.5 13.5,-43 11.8,-30 C9,-38 4,-41 0,-41 C-4,-41 -9,-38 -11.8,-30 Z" },
  ponytail: { back: "M5,-46 C24,-50 27,-28 19,-9 C17,-20 14,-30 7,-36 Z", front: "M-11.8,-30 C-13.5,-43 -6,-47.5 1,-47 C10,-47 13.5,-41 11.8,-30 C9,-37 3,-42 -4,-39 C-8,-37 -10,-34 -11.8,-30 Z" },
  curly: {
    back: "M-12,-24 a6.5,6.5 0 0 1 -4,-10 a7,7 0 0 1 5,-10 a8,8 0 0 1 11,-6 a8,8 0 0 1 12,6 a7,7 0 0 1 4,10 a6.5,6.5 0 0 1 -4,10 Z",
    front: "M-12.5,-31 a5,5 0 0 1 1,-8.5 a6,6 0 0 1 7,-6.5 a7,7 0 0 1 9,0 a6,6 0 0 1 7,6.5 a5,5 0 0 1 1,8.5 a4.4,4.4 0 0 1 -6,-4 a5,5 0 0 1 -7,-1 a5,5 0 0 1 -7,1 a4.4,4.4 0 0 1 -5,4 Z",
  },
  afro: { back: "M-13,-19 C-27,-25 -25,-54 0,-55 C25,-54 27,-25 13,-19 Z", front: "M-12,-29 C-15,-52 15,-52 12,-29 C9,-38 5,-40 0,-40 C-5,-40 -9,-38 -12,-29 Z" },
  wavy: {
    back: "M-13,-34 C-17,-52 17,-52 14,-34 C19,-28 14,-23 18,-17 C21,-10 15,-5 11,-6 L-11,-6 C-16,-5 -21,-11 -17,-17 C-14,-23 -19,-28 -13,-34 Z",
    front: "M-12,-28 C-14,-43 -5,-47.5 2,-47 C10,-47 14,-41 12,-28 C11,-34 9,-37 5,-39 C1,-34 -7,-33 -12,-28 Z",
  },
  braids: {
    back: "M-11,-30 C-19,-27 -13,-21 -17,-16 C-20,-10 -14,-7 -17,-1 L-13,1 C-9,-5 -13,-9 -10,-15 C-8,-21 -12,-24 -9,-29 Z M11,-30 C19,-27 13,-21 17,-16 C20,-10 14,-7 17,-1 L13,1 C9,-5 13,-9 10,-15 C8,-21 12,-24 9,-29 Z",
    front: "M-12,-28 C-15,-52 15,-52 12,-28 C10,-36 6,-39 0,-43 C-6,-39 -10,-36 -12,-28 Z",
  },
  mohawk: { front: "M-5,-42 C-8,-53 -2,-57 3,-57 C8,-56 9,-49 6,-41 C2,-43 -2,-43 -5,-42 Z" },
  bald: {},
  beard: { front: "M-11.8,-31 C-13.5,-44 -6,-47 0,-47 C7,-47 13.5,-43 11.8,-31 C10,-38 5,-40 0,-40 C-5,-40 -10,-38 -11.8,-31 Z M-11.4,-30 C-11,-12 11,-12 11.4,-30 C7,-25 4,-26.5 0,-26.5 C-4,-26.5 -7,-25 -11.4,-30 Z" },
  cap: { front: "M-12.5,-34 C-13,-49 13,-49 12.5,-34 L22,-33 C22,-30.5 16,-30 12,-30.5 L-12.5,-31 Z", tint: true },
  scarf: { back: "M-14.5,-30 C-16,-51 16,-51 14.5,-30 C16,-16 13,-8 0,-6 C-13,-8 -16,-16 -14.5,-30 Z", front: "M-13,-29 C-15,-52 15,-52 13,-29 C10,-38 5,-40.5 0,-40.5 C-5,-40.5 -10,-38 -13,-29 Z", tint: true },
};

/** Small signs of a feeling, and how the head is held: [tilt, forward, down]. */
const MOODS: Record<string, { hold: [number, number, number]; mouth?: string; brows?: string; shut?: boolean }> = {
  happy: { hold: [-5, 0, -1], mouth: "M-4.5,-26 Q0,-21 4.5,-26" },
  sad: { hold: [10, 3, 4], mouth: "M-3.5,-23.5 Q0,-26 3.5,-23.5", shut: true },
  angry: { hold: [5, 4, 1], mouth: "M-3.5,-24 H3.5", brows: "M-7.5,-36 L-2.5,-34 M7.5,-36 L2.5,-34" },
  worried: { hold: [7, 1, 2], mouth: "M-3.5,-24 Q-1.7,-26 0,-24 T3.5,-24", brows: "M-7,-34.5 L-3,-36.5 M7,-34.5 L3,-36.5" },
  surprised: { hold: [-4, -1, -3], mouth: "M0,-26.5 a2,2.4 0 1 0 0.01,0", brows: "M-7,-36.5 Q-5,-38 -3,-36.5 M7,-36.5 Q5,-38 3,-36.5" },
  tired: { hold: [14, 4, 5], mouth: "M-3,-24 H3", shut: true },
};

/** Faces of people whose feeling does not matter: a few lines each, and some have none. */
const FACES: { eyes?: "dots" | "lines" | "arcs"; mouth?: string; nose?: boolean; brows?: boolean; blush?: boolean }[] = [
  { eyes: "dots", mouth: "M-3.5,-25 Q0,-22 3.5,-25" },
  { eyes: "dots", nose: true, brows: true },
  {},
  { eyes: "arcs", mouth: "M-3,-24.5 Q0,-22 3,-24.5", blush: true },
  { eyes: "dots", mouth: "M-2.5,-24 H3", brows: true },
  { eyes: "lines", nose: true, mouth: "M-3,-23.5 Q0.5,-22.5 3,-24.5" },
  { eyes: "dots", blush: true, mouth: "M-2,-24.5 Q0,-23 2,-24.5" },
];

/** What sits on the head instead of hair on top, drawn over it. */
const HATS: Record<Hat, [path: string, fill: "own" | "soft" | "dark" | "sun"][]> = {
  beanie: [["M-13,-36 C-14,-56 14,-56 13,-36 Z", "own"], ["M-14,-39 H14 V-33.5 H-14 Z", "soft"]],
  hardhat: [["M-13,-37 C-14,-56 14,-56 13,-37 Z", "sun"], ["M-16.5,-38.5 H17 C18,-35 16,-34.5 14,-34.5 H-15 C-17,-34.5 -17.5,-36 -16.5,-38.5 Z", "sun"]],
  chef: [["M-11,-37 V-46 C-19,-47 -17,-59 -8,-57 C-5,-64 5,-64 8,-57 C17,-59 19,-47 11,-46 V-37 Z", "soft"]],
  grad: [["M-11.5,-35 V-45 H11.5 V-35 C6,-38 -6,-38 -11.5,-35 Z", "dark"], ["M0,-55 L22,-47 L0,-39.5 L-22,-47 Z", "dark"]],
  sunhat: [["M-10.5,-39 C-11,-56 11,-56 10.5,-39 Z", "soft"], ["M-23,-37 C-14,-43 14,-43 23,-37 C14,-33.5 -14,-33.5 -23,-37 Z", "soft"]],
};

const TORSO = "M-23,50 C-26,16 -23,-8 -7,-12 L7,-12 C23,-8 26,16 23,50 Z";

/** Arms that do something: [path of the sleeve, hand x, hand y]. Drawn for the right side; `both` mirrors it. */
const REACH: Record<Exclude<Arms, "down">, { arm: string; hand: [number, number]; both?: boolean }> = {
  hold: { arm: "M23,4 Q37,33 10,31", hand: [6, 31], both: true },
  wave: { arm: "M22,4 Q47,8 41,-18", hand: [40, -24] },
  point: { arm: "M22,4 Q34,14 48,3", hand: [53, 1] },
  think: { arm: "M23,4 L29,27 L12,-7", hand: [8, -14] },
  open: { arm: "M22,4 Q33,28 47,12", hand: [51, 8], both: true },
};

const hash = (s: string) => [...s].reduce((n, c) => Math.imul(n ^ c.charCodeAt(0), 16777619) >>> 0, 2166136261);
const pick = <V,>(list: readonly V[], given: unknown, seed: number): V => (list.includes(given as V) ? (given as V) : list[seed % list.length]);

/** How someone looks: what was said about them, and for the rest something that stays the same for them. */
export function looks(p: Record<string, any>) {
  const seed = hash(String(p.who || p.tone || "theme"));
  const hair = (Object.keys(HAIR) as Hair[]).includes(p.hair) ? (p.hair as Hair) : HAIRS[seed % HAIRS.length];
  const wear = pick([...WEARS, "tie", "headphones", "apron", "labcoat"] as Wear[], p.wear, (seed >>> 5) % WEARS.length);
  const skin = Number(p.skin) >= 1 && Number(p.skin) <= 5 ? Math.round(Number(p.skin)) : 1 + ((seed >>> 9) % 5);
  // Brown hair on brown skin would melt into one shape.
  const shade = p.age === "old" ? 4 : skin > 3 ? 1 : 1 + ((seed >>> 13) % 3);
  return {
    hair, wear, skin, shade,
    build: pick(BUILDS, p.build, seed >>> 3),
    child: p.age === "child",
    face: p.face === "none" ? {} : FACES[(seed >>> 7) % FACES.length],
    pose: pick(POSES, p.pose, 0),
    arms: pick(ARMS, p.arms, p.holding ? 1 : 0),
    hat: (p.hat in HATS ? p.hat : undefined) as Hat | undefined,
  };
}

/** Where the bust drawing lies in the box: a whole figure is the same bust, smaller, on legs. */
function frame(p: Record<string, any>): { scale: number; down: number } {
  const full = POSES.includes(p.pose) && p.pose !== "bust";
  const [scale, down] = full ? [0.56, p.pose === "sit" ? -12 : -22] : [1, 0];
  // Children stand on the same ground and are smaller.
  return p.age === "child" ? { scale: scale * 0.7, down: down * 0.7 + 15 } : { scale, down };
}

/** The room of head and hair, and of the body, as shares of the size, from the figure's middle. */
export function roomOf(p: Record<string, any>) {
  const { scale, down } = frame(p);
  const top = (-49 * scale + down) / 100;
  const head = { top, h: 0.36 * scale, r: 0.16 * scale };
  const wide = p.arms && p.arms !== "down" ? 0.48 : p.pose && p.pose !== "bust" ? 0.4 : 0.33;
  return { head, body: { top: top + head.h, r: wide * scale } };
}

export function Figure({ p, color, soft, children }: { p: Record<string, any>; color: string; soft: string; children?: ReactNode }): ReactNode {
  const { hair, wear, skin, shade, build, face, pose, arms, hat } = looks(p);
  const mood = MOODS[String(p.mood)];
  const [tilt, ahead, down] = mood?.hold ?? (arms === "think" ? [6, 1, 1] : [0, 0, 0]);
  const side = p.look === "left" ? -1 : 1;
  const turn = p.look === "left" ? -2.6 : p.look === "right" ? 2.6 : 0;
  // Hair under a hat stays below it.
  const h = hat && ["afro", "bun", "mohawk", "swept"].includes(hair) ? HAIR.short : HAIR[hair];
  const flesh = `var(--skin-${skin})`;
  const hairFill = h.tint ? soft : `var(--hair-${shade})`;
  const line = { stroke: "var(--ink)", fill: "none" };
  const shadow = { stroke: "var(--ink)", opacity: 0.2, fill: "none" };
  const cloth = wear === "labcoat" ? "var(--paper)" : color;
  const eyes = mood ? (mood.shut ? "lines" : "dots") : face.eyes;
  const mouth = mood ? mood.mouth : face.mouth;
  const lookOf = { own: color, soft: hat === "chef" ? "var(--paper)" : soft, dark: "var(--ink)", sun: "var(--hat-sun)" };
  const ears = !["long", "bob", "wavy", "scarf", "afro", "curly"].includes(hair) && wear !== "headphones";
  const reach = arms === "down" ? null : REACH[arms];
  const full = pose !== "bust";
  const body = full ? TORSO : BODY[build];

  const head = (
    <g transform={`translate(${ahead * side} ${down}) rotate(${tilt * side} 0 -14)`}>
      {h.back && <path d={h.back} style={{ fill: hairFill }} />}
      <path d="M-5,-24 L-5.5,-8 C-3,-4 3,-4 5.5,-8 L5,-24 Z" style={{ fill: flesh }} />
      {/* The shadow under the chin is all it takes to lift a flat head off the neck. */}
      <path d="M-5,-20 C-2,-15.5 3,-15.5 5,-20 L5,-23 L-5,-23 Z" style={{ fill: "var(--ink)", opacity: 0.16 }} />
      {ears && <path d="M-11,-33 a2.6,3.2 0 1 0 0.6,6 Z M11,-33 a2.6,3.2 0 1 1 -0.6,6 Z" style={{ fill: flesh }} />}
      <ellipse cx={0} cy={-31} rx={11} ry={13} style={{ fill: flesh }} />
      {(eyes || mouth || face.nose) && (
        <g transform={`translate(${turn} 0)`} style={line} strokeWidth={1.5}>
          {!mood && face.blush && <path d="M-7,-26.8 h0.01 M7,-26.8 h0.01" style={{ stroke: "var(--blush)" }} strokeWidth={4} />}
          {eyes === "dots" && <path d="M-4.6,-31 v0.01 M4.6,-31 v0.01" strokeWidth={2.8} />}
          {eyes === "lines" && <path d="M-6.5,-30.5 h4 M2.5,-30.5 h4" />}
          {eyes === "arcs" && <path d="M-6.8,-30 q2,-2.6 4,0 M2.8,-30 q2,-2.6 4,0" />}
          {mouth && hair !== "beard" && <path d={mouth} />}
          {mood ? mood.brows && <path d={mood.brows} /> : face.brows && <path d="M-7,-35 q2.2,-1.4 4.4,-0.4 M2.6,-35.4 q2.2,-1 4.4,0.4" />}
          {!mood && face.nose && <path d={`M0,-30 l${side * 1.8},3.6 h${-side * 1.6}`} strokeWidth={1.2} />}
        </g>
      )}
      {h.front && <path d={h.front} style={{ fill: hairFill }} />}
      {wear === "glasses" && (
        <g transform={`translate(${turn} 0)`} style={line} strokeWidth={1.4}>
          <circle cx={-4.8} cy={-31} r={3.9} />
          <circle cx={4.8} cy={-31} r={3.9} />
          <path d="M-0.9,-31 H0.9" />
        </g>
      )}
      {hat && HATS[hat].map(([d, fill]) => <path key={d} d={d} style={{ fill: lookOf[fill] }} />)}
      {wear === "headphones" && (
        <g>
          <path d="M-12.5,-31 C-13.5,-52 13.5,-52 12.5,-31" style={line} strokeWidth={2.4} />
          <path d="M-12.5,-35 v8 M12.5,-35 v8" style={line} strokeWidth={5} />
        </g>
      )}
    </g>
  );

  const sleeve = (flip: number) =>
    reach && (
      <g key={flip} transform={`scale(${flip} 1)`}>
        <path d={reach.arm} style={{ ...shadow, opacity: 0.16 }} strokeWidth={16} />
        <path d={reach.arm} style={{ stroke: cloth, fill: "none" }} strokeWidth={13} />
        <circle cx={reach.hand[0]} cy={reach.hand[1]} r={6} style={{ fill: flesh }} />
      </g>
    );
  // An arm at rest is only the fold where it lies against the body.
  const rest = (flip: number) => (
    <path key={`r${flip}`} transform={`scale(${flip} 1)`} d={full ? "M15,48 C15,34 16,24 14,14" : build === "slim" ? "M14,50 C14,36 15,28 13,18" : "M21,50 C20,36 21,26 18,15"} style={shadow} strokeWidth={1.8} />
  );

  const { scale, down: lower } = frame(p);
  return (
    <g strokeLinecap="round" strokeLinejoin="round">
      {full && <Legs pose={pose} child={p.age === "child"} side={side} />}
      <g transform={scale === 1 && !lower ? undefined : `translate(0 ${lower}) scale(${scale})`}>
        {wear === "hoodie" && <path d="M-17,-7 C-20,-24 20,-24 17,-7 C10,2 -10,2 -17,-7 Z" style={{ fill: color }} />}
        <path d={body} style={{ fill: cloth }} />
        {wear === "labcoat" && <path d={body} style={{ fill: "var(--ink)", opacity: 0.06 }} />}
        {wear === "stripes" && <path d={full ? "M-23,8 H23 M-24.5,20 H24.5 M-24.5,32 H24.5" : build === "slim" ? "M-20,8 H20 M-22,21 H22 M-23,34 H23" : "M-25,8 H25 M-29,21 H29 M-31,34 H31"} style={{ stroke: soft, fill: "none" }} strokeWidth={4.5} strokeLinecap="butt" />}
        {(wear === "coat" || wear === "tie" || wear === "labcoat") && <path d="M-6.5,-12.2 L0,16 L6.5,-12.2 Z" style={{ fill: wear === "labcoat" ? color : "var(--paper)" }} />}
        {(wear === "coat" || wear === "labcoat") && <path d="M-6.5,-12.2 L-13,3 L0,24 L13,3 L6.5,-12.2 M0,24 V50" style={{ ...shadow, opacity: 0.24 }} strokeWidth={1.8} />}
        {wear === "tie" && <path d="M-2.4,-7 L2.4,-7 L3.6,11 L0,16 L-3.6,11 Z" style={{ fill: "var(--ink)" }} />}
        {wear === "shirt" && <path d="M-7,-12 L-10,-4 L0,0 L10,-4 L7,-12 Z" style={{ fill: soft }} />}
        {wear === "hoodie" && <path d="M-4,2 V15 M4,2 V13" style={{ stroke: "var(--paper)", fill: "none" }} strokeWidth={1.8} />}
        {(wear === "apron" || wear === "overalls") && <path d="M-9,-9 L-10,8 H10 L9,-9 M-14,50 V14 C-14,10 -12,8 -9,8 H9 C12,8 14,10 14,14 V50 Z" style={{ fill: wear === "apron" ? "var(--paper)" : soft, stroke: wear === "apron" ? "var(--paper)" : soft }} strokeWidth={2.4} fillRule="nonzero" />}
        {reach ? [reach.both ? null : rest(-side)] : [rest(-1), rest(1)]}
        {head}
        {wear === "turtleneck" && <path d="M-7,-15 C-4,-12.5 4,-12.5 7,-15 L8.5,-8 C4,-3 -4,-3 -8.5,-8 Z" style={{ fill: color }} />}
        {wear === "neckerchief" && <path d="M-9,-12 C-4,-6 4,-6 9,-12 L11,-5 C5,1 1,1 3,13 L-4,11 C-3,2 -7,0 -11,-5 Z" style={{ fill: soft }} />}
        {reach && (reach.both ? [sleeve(-1), sleeve(1)] : sleeve(side))}
        {p.holding && iconInner(String(p.holding)) && (
          <g transform={reach && !reach.both ? `translate(${reach.hand[0] * side - 14} ${reach.hand[1] - 30})` : "translate(-15 1)"}>
            <g transform="scale(1.25)" style={line} strokeWidth={2} dangerouslySetInnerHTML={{ __html: iconInner(String(p.holding)) }} />
          </g>
        )}
      </g>
      {children}
    </g>
  );
}

function Legs({ pose, child, side }: { pose: Pose; child: boolean; side: number }) {
  const [legs, shoes] =
    pose === "walk"
      ? ["M-3,4 Q-6,24 -17,43 M4,4 Q11,22 13,45", "M-20,45 l7,2 M12,47.5 h7"]
      : pose === "sit"
        ? ["M-2,14 H16 V44 M-2,14 H30 V44", "M15,47.5 h7 M29,47.5 h7"]
        : ["M-6,4 V45 M6,4 V45", "M-10,47.5 h5 M5,47.5 h5"];
  return (
    <g transform={`${child ? "translate(0 15) scale(.7) " : ""}scale(${side} 1)`} style={{ fill: "none" }}>
      <path d={legs} style={{ stroke: "var(--trousers)" }} strokeWidth={10} />
      <path d={shoes} style={{ stroke: "var(--ink)" }} strokeWidth={5} />
    </g>
  );
}
