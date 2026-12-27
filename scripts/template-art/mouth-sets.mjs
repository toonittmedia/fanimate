// Six mouth sets to insert from Layer > Add Mouth Set: nine files per set, named after
// Rhubarb's letters (A to H and X).
//
//   node scripts/template-art/mouth-sets.mjs [sheet.html]
//
// writes crates/fanimate-editor/assets/mouthsets/<set>/<letter>.svg. Every file is 240 x 180
// with the mouth around (120, 90). Shapes have few points on purpose: people open them to see
// how a mouth is built.
import { fileURLToPath } from 'node:url';
import { writeFileSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { write, path, svg, group } from './lib.mjs';

const OUT = join(dirname(fileURLToPath(import.meta.url)), '../../crates/fanimate-editor/assets/mouthsets');
const LETTERS = ['A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'X'];
const r = (n) => Math.round(n * 10) / 10;
const p = ([x, y]) => `${r(x)} ${r(y)}`;

/** Cubic segments of a smooth curve through `pts` (Catmull-Rom), ends included. */
function segments(pts, tension = 1) {
  return pts.slice(0, -1).map((a, i) => {
    const before = pts[i - 1] ?? a;
    const b = pts[i + 1];
    const after = pts[i + 2] ?? b;
    const k = tension / 6;
    return [a, [a[0] + (b[0] - before[0]) * k, a[1] + (b[1] - before[1]) * k], [b[0] - (after[0] - a[0]) * k, b[1] - (after[1] - a[1]) * k], b];
  });
}
const cubics = (segs) => segs.map((s) => `C${p(s[1])} ${p(s[2])} ${p(s[3])}`).join('');
const open = (pts, t) => `M${p(pts[0])}${cubics(segments(pts, t))}`;
/** A closed shape from two edges that meet in sharp corners: left to right, then back. */
const lens = (top, bottom, t) => `${open(top, t)}${cubics(segments(bottom, t))}Z`;
/** Straight sides, for cut paper. */
const poly = (pts) => `M${pts.map(p).join('L')}Z`;
const move = (pts, dx, dy) => pts.map(([x, y]) => [x + dx, y + dy]);

/** A brush line: thin at both ends, `w` thick in the middle, as one filled shape. */
function brush(pts, w, lean = 0.55) {
  const side = (sign) =>
    pts.map(([x, y], i) => {
      const a = pts[Math.max(i - 1, 0)];
      const b = pts[Math.min(i + 1, pts.length - 1)];
      const len = Math.hypot(b[0] - a[0], b[1] - a[1]) || 1;
      const u = i / (pts.length - 1);
      const half = (w / 2) * (0.25 + Math.sin(Math.PI * (u ** (lean * 2))) * 0.75);
      return [x - ((b[1] - a[1]) / len) * half * sign, y + ((b[0] - a[0]) / len) * half * sign];
    });
  const there = side(1);
  const back = side(-1).reverse();
  return `${open(there)}L${p(back[0])}${cubics(segments(back))}Z`;
}

// The nine poses, drawn a little off true on purpose: no mouth is a mirror image.
// top runs left corner to right corner, bottom runs right to left.
const POSES = {
  A: { seam: [[72, 91], [98, 88], [121, 91], [145, 87], [169, 89]], press: 1 },
  B: { top: [[70, 88], [96, 82], [121, 84], [147, 80], [171, 86]], bottom: [[171, 86], [146, 98], [119, 101], [93, 99], [70, 88]], teeth: 8, lower: 6 },
  C: { top: [[72, 86], [95, 73], [122, 75], [149, 71], [170, 83]], bottom: [[170, 83], [151, 108], [120, 116], [91, 109], [72, 86]], teeth: 11, tongue: 13 },
  D: { top: [[69, 81], [92, 63], [121, 67], [151, 61], [174, 78]], bottom: [[174, 78], [158, 119], [123, 137], [87, 122], [69, 81]], teeth: 13, tongue: 22 },
  E: { top: [[89, 85], [99, 66], [121, 61], [143, 65], [153, 83]], bottom: [[153, 83], [146, 112], [122, 122], [98, 114], [89, 85]], teeth: 7, tongue: 15 },
  F: { top: [[101, 89], [108, 77], [121, 75], [134, 76], [141, 88]], bottom: [[141, 88], [135, 102], [121, 106], [108, 103], [101, 89]], round: true },
  G: { top: [[73, 85], [96, 77], [121, 79], [147, 76], [169, 83]], bottom: [[169, 83], [148, 95], [120, 98], [93, 96], [73, 85]], teeth: 16, bite: true },
  H: { top: [[75, 84], [97, 72], [121, 74], [147, 70], [167, 82]], bottom: [[167, 82], [149, 108], [121, 117], [94, 109], [75, 84]], teeth: 9, tongue: 33, lift: true },
  X: { seam: [[78, 88], [99, 95], [122, 97], [145, 93], [163, 84]] },
};

/** The band of teeth hanging from the top edge (or standing on the bottom one). */
function band(edge, depth, inset = 0.82) {
  const mid = edge[Math.floor(edge.length / 2)];
  const near = edge.map(([x, y], i) => [mid[0] + (x - mid[0]) * inset, i === 0 || i === edge.length - 1 ? y + (mid[1] - y) * 0.45 : y]);
  const low = move(near, 0, depth).reverse();
  low[0][1] -= depth * 0.45;
  low[low.length - 1][1] -= depth * 0.45;
  return { near, low };
}

function tongue(pose, t) {
  const b = pose.bottom;
  const floor = [b[3], b[2], b[1]];
  const rise = pose.tongue;
  const crown = pose.lift
    ? [[floor[2][0] - 8, floor[2][1] - 15], [floor[1][0] + 16, pose.top[2][1] + 13], [floor[1][0], pose.top[2][1] + 9], [floor[1][0] - 15, pose.top[2][1] + 14], [floor[0][0] + 9, floor[0][1] - 15]]
    : [[floor[2][0] - 9, floor[2][1] - rise * 0.55], [floor[1][0] + 4, floor[1][1] - rise], [floor[0][0] + 9, floor[0][1] - rise * 0.7]];
  return lens(floor, [floor[2], ...crown, floor[0]], t);
}

// ---- the sets ----

/** Brush ink: a heavy top line, a light bottom one. */
function ink(pose) {
  const black = '#1d171b';
  const out = [];
  if (pose.seam) {
    out.push(['line', brush(pose.seam, pose.press ? 11 : 8), { fill: black }]);
    if (pose.press) out.push(['lower lip', brush([[99, 103], [118, 107], [140, 102]], 5), { fill: black }]);
    return out;
  }
  out.push(['inside', lens(pose.top, pose.bottom), { fill: '#7a2230' }]);
  if (pose.tongue) out.push(['tongue', tongue(pose), { fill: '#e0707a' }]);
  if (pose.teeth) {
    const t = band(pose.top, pose.teeth);
    out.push(['teeth', lens(t.near, t.low), { fill: '#fffaf0' }]);
  }
  if (pose.round) {
    out.push(['lips', lens(pose.top, pose.bottom), { stroke: black, sw: 9 }]);
    out.push(['crease left', brush([[90, 80], [95, 88], [91, 98]], 4), { fill: black }]);
    out.push(['crease right', brush([[152, 79], [147, 89], [151, 99]], 4), { fill: black }]);
    return out;
  }
  out.push(['bottom line', brush(pose.bottom, 6, 0.45), { fill: black }]);
  out.push(['top line', brush(pose.top, 10), { fill: black }]);
  return out;
}

/** Pencil: graphite lines that miss each other a little, and no colour. */
function pencil(pose) {
  const lead = '#3b3a40';
  const line = (id, pts, w = 3.2) => [id, open(pts), { stroke: lead, sw: w }];
  const ghost = (id, pts) => [id, open(pts.map(([x, y], i) => [x + (i % 2 ? 2 : -3), y + (i % 3 ? -2 : 2)])), { stroke: '#9d9ba4', sw: 1.6 }];
  if (pose.seam) {
    const out = [ghost('sketch', pose.seam), line('line', pose.seam, 3.6)];
    if (pose.press) out.push(line('lower lip', [[101, 103], [119, 106], [139, 102]], 2.4));
    return out;
  }
  const out = [['inside', lens(pose.top, pose.bottom), { fill: '#5d5b66' }]];
  if (pose.teeth) {
    const t = band(pose.top, pose.teeth);
    out.push(['teeth', lens(t.near, t.low), { fill: '#f6f2ea', stroke: lead, sw: 2 }]);
  }
  if (pose.tongue) out.push(['tongue', tongue(pose), { fill: '#cfccd2', stroke: lead, sw: 2 }]);
  out.push(ghost('sketch top', pose.top), ghost('sketch bottom', pose.bottom));
  out.push(line('top', pose.top), line('bottom', pose.bottom, 2.8));
  if (pose.round) out.push(line('crease left', [[91, 81], [96, 89], [92, 97]], 2), line('crease right', [[151, 80], [146, 89], [150, 98]], 2));
  return out;
}

/** Full lips in colour, with a little light on the lower one. */
function lips(pose) {
  if (pose.round) {
    const ring = (dx, up, down) => lens([[121 - dx, 90], [121 - dx * 0.65, 90 - up], [121, 90 - up + 3], [121 + dx * 0.65, 90 - up], [121 + dx, 89]], [[121 + dx, 89], [121 + dx * 0.65, 90 + down], [121, 90 + down + 3], [121 - dx * 0.65, 90 + down], [121 - dx, 90]]);
    return [
      ['lips', ring(31, 25, 24), { fill: '#b4495a' }],
      ['upper shade', lens([[93, 85], [106, 69], [121, 72], [136, 68], [150, 84]], [[150, 84], [135, 80], [121, 83], [107, 80], [93, 85]]), { fill: '#a23f52' }],
      ['inside', ring(13, 12, 11), { fill: '#4b1623' }],
      ['shine', brush([[108, 108], [121, 112], [134, 107]], 4), { fill: '#e79aa4' }],
    ];
  }
  const skin = '#b4495a';
  const upper = '#a23f52';
  const dark = '#4b1623';
  const shine = '#e79aa4';
  const cx = 121;
  const top = pose.seam ?? pose.top;
  const bottom = pose.seam ? [...pose.seam].reverse() : pose.bottom;
  const [left, right] = [top[0], top[top.length - 1]];
  const high = Math.min(...top.map((q) => q[1]));
  const low = Math.max(...bottom.map((q) => q[1]));
  const wide = Math.min(1, (right[0] - left[0]) / 100);
  const bow = [left, [(left[0] + cx) / 2, high - 6 - 5 * wide], [cx - 11 * wide, high - 14], [cx, high - 9], [cx + 12 * wide, high - 15], [(right[0] + cx) / 2, high - 6 - 6 * wide], right];
  const full = pose.round ? 17 : 19;
  const under = [right, [(right[0] + cx) / 2 + 3, low + full * 0.75], [cx, low + full], [(left[0] + cx) / 2 - 3, low + full * 0.75], left];
  const out = [];
  if (!pose.seam) {
    out.push(['inside', lens(pose.top, pose.bottom), { fill: dark }]);
    if (pose.tongue) out.push(['tongue', tongue(pose), { fill: '#d4636f' }]);
    if (pose.teeth) {
      const t = band(pose.top, pose.teeth);
      out.push(['teeth', lens(t.near, t.low), { fill: '#f7efe6' }]);
    }
  }
  // G: the lower lip comes up over nothing, so the teeth rest on it
  out.push(['upper lip', lens(bow, [...top].reverse()), { fill: upper }]);
  out.push(['lower lip', lens(pose.bite ? [...bottom].reverse() : [...bottom].reverse(), under), { fill: skin }]);
  out.push(['shine', brush([[cx - 20, low + full * 0.42], [cx - 2, low + full * 0.55], [cx + 17, low + full * 0.4]], 5), { fill: shine }]);
  if (pose.seam) out.push(['seam', brush(pose.seam, 4.5), { fill: dark }]);
  return out;
}

/** Rubber hose: big D shapes, a fat tongue and one thick even line. */
const HOSE = {
  A: { seam: [[70, 90], [95, 94], [122, 91], [148, 93], [172, 87]], dimple: true, press: true },
  B: { top: [[66, 79], [96, 83], [124, 82], [152, 78], [176, 70]], bottom: [[176, 70], [160, 100], [125, 110], [88, 104], [66, 79]], grin: true },
  C: { top: [[68, 76], [96, 76], [123, 73], [150, 72], [172, 68]], bottom: [[172, 68], [164, 112], [124, 130], [83, 113], [68, 76]], teeth: 15, tongue: 20 },
  D: { top: [[62, 66], [91, 64], [121, 59], [154, 60], [180, 57]], bottom: [[180, 57], [172, 128], [126, 160], [78, 132], [62, 66]], teeth: 17, tongue: 36 },
  E: { top: [[86, 70], [96, 48], [122, 42], [148, 50], [156, 72]], bottom: [[156, 72], [153, 122], [124, 140], [93, 124], [86, 70]], tongue: 26 },
  F: { top: [[102, 86], [108, 72], [122, 68], [137, 73], [141, 87]], bottom: [[141, 87], [137, 105], [122, 111], [107, 105], [102, 86]], round: true },
  G: { top: [[68, 78], [94, 76], [123, 75], [151, 73], [173, 69]], bottom: [[173, 69], [154, 93], [123, 100], [91, 96], [68, 78]], teeth: 22, bite: true },
  H: { top: [[72, 76], [96, 71], [122, 69], [150, 68], [170, 66]], bottom: [[170, 66], [158, 112], [123, 128], [87, 112], [72, 76]], teeth: 11, tongue: 46, lift: true },
  X: { seam: [[80, 86], [101, 96], [124, 98], [146, 93], [164, 81]], dimple: true },
};
function hose(_, letter) {
  const pose = HOSE[letter];
  const black = '#14111a';
  const line = (id, d, w = 9) => [id, d, { stroke: black, sw: w }];
  if (pose.seam) {
    const out = [line('line', open(pose.seam), letter === 'A' ? 10 : 8)];
    if (pose.dimple) {
      const [a, b] = [pose.seam[0], pose.seam[pose.seam.length - 1]];
      out.push(line('dimple left', open([[a[0] - 2, a[1] - 9], [a[0] - 1, a[1]], [a[0] + 4, a[1] + 7]]), 5));
      out.push(line('dimple right', open([[b[0] - 6, b[1] - 8], [b[0] + 1, b[1]], [b[0] + 3, b[1] + 9]]), 5));
    }
    if (pose.press) out.push(line('lower lip', open([[96, 106], [121, 111], [147, 105]]), 6));
    return out;
  }
  const out = [['inside', lens(pose.top, pose.bottom), { fill: '#3a0d16' }]];
  if (pose.tongue) out.push(['tongue', tongue(pose), { fill: '#f2665f' }]);
  if (pose.teeth) {
    const t = band(pose.top, pose.teeth, 0.9);
    out.push(['teeth', lens(t.near, t.low), { fill: '#ffffff', stroke: black, sw: 4 }]);
  }
  if (pose.grin) {
    out.push(['teeth', lens(pose.top, pose.bottom), { fill: '#ffffff' }]);
    out.push(line('bite', open([[68, 81], [96, 91], [124, 93], [152, 87], [174, 72]]), 4));
  }
  out.push(line('outline', lens(pose.top, pose.bottom), pose.round ? 12 : 9));
  if (pose.round) out.push(line('crease left', open([[89, 78], [94, 87], [90, 98]]), 4), line('crease right', open([[154, 77], [149, 87], [153, 99]]), 4));
  return out;
}

/** Side view, facing right: the lips stick out past the face on the right. */
const SIDE = {
  A: { gap: 0, out: 0 },
  B: { gap: 9, out: -2, teeth: true },
  C: { gap: 26, out: 0, teeth: true, tongue: 9 },
  D: { gap: 48, out: -3, teeth: true, tongue: 16 },
  E: { gap: 34, out: 9, tongue: 10 },
  F: { gap: 17, out: 14 },
  G: { gap: 7, out: -4, teeth: true, bite: true },
  H: { gap: 27, out: -2, teeth: true, tongue: 30 },
  X: { gap: 0, out: -4, smile: true },
};
function side(_, letter) {
  const { gap, out: push, teeth, tongue: t, bite, smile } = SIDE[letter];
  const ink = '#2a1c20';
  const lip = '#c25f63';
  const corner = [letter === 'F' ? 122 : letter === 'E' ? 100 : 82, smile ? 84 : 91];
  const tipX = 162 + push;
  const hi = gap === 0 ? 90 : 89 - gap * 0.4;
  const lo = gap === 0 ? 89 : 92 + gap * 0.6;
  const under = bite ? tipX - 17 : tipX - 5;
  const near = (x) => corner[0] + ((x - 82) * (tipX - corner[0])) / (tipX - 82);
  const top = [corner, [near(110), 84 - gap * 0.3], [near(138), hi - 3], [tipX, hi]];
  const bottom = [[under, lo], [near(134), lo + 3], [near(108), 98 + gap * 0.35], corner];
  const parts = [];
  if (gap > 0) {
    parts.push(['inside', lens(top, [top[3], ...bottom]), { fill: '#54141f' }]);
    if (t) parts.push(['tongue', lens([corner, [110, 98 + gap * 0.3 - t * 0.55], [138, lo - t * 0.75], [under - 9, lo - 3]], [[under - 9, lo - 3], [128, lo + 2], corner]), { fill: '#dc6f77' }]);
    if (teeth) parts.push(['teeth', lens([[118, hi + 1], [136, hi - 2], [tipX - 9, hi + 1]], [[tipX - 9, hi + 1], [tipX - 13, hi + (bite ? 17 : 11)], [120, hi + 9], [118, hi + 1]]), { fill: '#fbf4ea' }]);
  }
  const upperLip = lens([corner, [near(112), 75 - gap * 0.3], [near(140), hi - 15], [tipX + 2, hi - 9], [tipX + 6, hi]], [[tipX + 6, hi], [near(138), hi - 1], [near(110), gap === 0 ? 91 : 86 - gap * 0.3], corner]);
  const lowerLip = lens([corner, [near(108), gap === 0 ? 90 : 97 + gap * 0.35], [near(134), gap === 0 ? 89 : lo + 1], [under, lo]], [[under, lo], [under - 3, lo + 11], [near(132), lo + 16], [near(103), 106 + gap * 0.35], corner]);
  parts.push(['lower lip', lowerLip, { fill: lip, stroke: ink, sw: 2.5 }]);
  parts.push(['upper lip', upperLip, { fill: '#aa4a53', stroke: ink, sw: 2.5 }]);
  if (gap === 0) parts.push(['seam', brush([corner, [110, 92], [140, 90], [tipX, smile ? 89 : 90]], 3.5), { fill: ink }]);
  if (smile) parts.push(['dimple', brush([[76, 76], [80, 85], [88, 91]], 4), { fill: ink }]);
  return parts;
}

/** Cut paper: straight sides and flat colour, like pieces on a table. */
function paper(pose) {
  const hole = '#2c1e3f';
  const rim = '#e8604c';
  const grown = (pts, dx, dy) => {
    const cx = pts.reduce((s, q) => s + q[0], 0) / pts.length;
    const cy = pts.reduce((s, q) => s + q[1], 0) / pts.length;
    return pts.map(([x, y]) => [x + Math.sign(x - cx) * dx, y + Math.sign(y - cy) * dy]);
  };
  if (pose.seam) {
    const s = pose.seam;
    const thick = pose.press ? 8 : 5;
    const strip = [s[0], s[2], s[4], [s[4][0] - 3, s[4][1] + thick], [s[2][0] + 2, s[2][1] + thick + 2], [s[0][0] + 4, s[0][1] + thick]];
    return [['lips', poly(strip), { fill: rim }]];
  }
  const ring = [pose.top[0], pose.top[1], pose.top[3], pose.top[4], pose.bottom[1], pose.bottom[2], pose.bottom[3]];
  const out = [
    ['lips', poly(grown(ring, 8, 7)), { fill: rim }],
    ['inside', poly(ring), { fill: hole }],
  ];
  if (pose.tongue) {
    const b = pose.bottom;
    out.push(['tongue', poly([b[3], b[2], b[1], [b[1][0] - 8, b[1][1] - pose.tongue * 0.35], [b[2][0] + 14, b[2][1] - (pose.lift ? 36 : pose.tongue * 0.75)], [b[2][0] - 14, b[2][1] - (pose.lift ? 37 : pose.tongue * 0.8)], [b[3][0] + 8, b[3][1] - pose.tongue * 0.35]]), { fill: '#f49a8a' }]);
  }
  if (pose.teeth) {
    const [a, b] = [pose.top[1], pose.top[3]];
    out.push(['teeth', poly([a, pose.top[2], b, [b[0] - 3, b[1] + pose.teeth], [a[0] + 4, a[1] + pose.teeth + 2]]), { fill: '#fdf6e8' }]);
  }
  return out;
}

export const SETS = { ink, pencil, lips, hose, side, paper };

/**
 * The same mouth on a head turned three-quarters to the right: the far half is
 * foreshortened, the line bends round the face and the far corner rides up a little.
 */
function turned([x, y]) {
  const dx = x - 120;
  const across = dx * 0.76 - 0.24 * (Math.hypot(dx, 22) - 22);
  const round = (dx / 62) ** 2 * (dx > 0 ? 5 : 2);
  return [128 + across, y + 2 - dx * 0.07 - round + (1 - Math.min(1, Math.abs(dx) / 60)) * 3];
}
/** Move every point of a path made of M, C and L commands. */
const turnPath = (d) => d.replace(/(-?[\d.]+) (-?[\d.]+)/g, (_, x, y) => p(turned([Number(x), Number(y)])));
for (const [name, draw] of Object.entries({ ink, pencil, lips, hose, paper })) {
  SETS[`${name}-34`] = (pose, letter) => draw(pose, letter).map(([id, d, style]) => [id, turnPath(d), style]);
}

let sheet = '<body style="margin:0;background:#e9b98f;font:13px sans-serif">';
sheet += `<div style="display:flex"><b style="width:70px"></b>${LETTERS.map((l) => `<b style="width:150px;text-align:center">${l}</b>`).join('')}</div>`;
for (const [name, draw] of Object.entries(SETS)) {
  sheet += `<div style="display:flex;align-items:center;border-top:1px solid #0003"><b style="width:70px">${name}</b>`;
  for (const letter of LETTERS) {
    const file = svg(240, 180, group(`mouth ${letter}`, draw(POSES[letter], letter).map(([id, dd, style]) => path(id, dd, style))));
    write(join(OUT, name, `${letter}.svg`), file);
    sheet += file.replace('<svg ', '<svg style="width:150px;height:112px" ');
  }
  sheet += '</div>';
}
if (process.argv[2]) writeFileSync(process.argv[2], sheet);
console.log(`wrote ${Object.keys(SETS).length * LETTERS.length} mouth shapes to ${OUT}`);
