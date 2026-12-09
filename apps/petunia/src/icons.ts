// Inline stroke icons (16x16 grid, 1.4 stroke) taken from the UI mockup. No emoji, no external assets.

const PATHS = {
  search: '<circle cx="7" cy="7" r="4.5"/><path d="M10.5 10.5L14 14"/>',
  select: '<path d="M3 2l9 5-4 1.2L6.5 13z"/>',
  move: '<path d="M8 1.5v13M1.5 8h13M8 1.5l-2 2M8 1.5l2 2M8 14.5l-2-2M8 14.5l2-2M1.5 8l2-2M1.5 8l2 2M14.5 8l-2-2M14.5 8l-2 2"/>',
  rotate: '<path d="M13 8a5 5 0 1 1-1.5-3.6"/><path d="M12 1.5v3h-3"/>',
  scale: '<rect x="2" y="7" width="7" height="7"/><path d="M7 2h7v7M14 2L9 7"/>',
  bone: '<path d="M3 13L5 7l8-4-4 8z"/>',
  createBone: '<path d="M3 13L5 7l8-4-4 8z"/><circle cx="3" cy="13" r="1.3"/>',
  ik: '<path d="M2 13l4-7 5 3"/><circle cx="12.5" cy="10" r="2"/><circle cx="6" cy="6" r="1"/>',
  wdraw: '<path d="M3 13c2 0 3-1 3-3l6-6.5 1.5 1.5L7 11c-1 .3-2 2-4 2z"/><circle cx="12.5" cy="12" r="1.8" fill="currentColor" stroke="none"/>',
  wblur: '<circle cx="8" cy="8" r="5.5" stroke-dasharray="2 2"/><circle cx="8" cy="8" r="2"/>',
  wavg: '<path d="M2 10c2-4 4-4 6 0s4 4 6 0"/><path d="M2 8h12" stroke-dasharray="1.5 2"/>',
  wsmear: '<path d="M2.5 11c3-5 6 1 11-5"/><path d="M10 4.5l3.5 1.5L12 9.5"/>',
  wgrad: '<rect x="2.5" y="4" width="11" height="8" rx="1"/><path d="M5 4v8M8 4v8M11 4v8" opacity=".5"/>',
  picker: '<path d="M10 2.5l3.5 3.5-2 2-3.5-3.5zM8.5 5.5L3 11v2h2l5.5-5.5"/>',
  lasso: '<path d="M3 7c0-2.5 2.5-4.5 5.5-4.5s5 1.6 5 3.6-2.2 3.4-5 3.4c-.8 0-1.5-.1-2.2-.3"/><path d="M6.3 9.2c-1.2.6-1.8 1.5-1.4 2.6.4 1 1.4 1.7 2.4 1.7"/>',
  moveSel: '<rect x="2.5" y="2.5" width="6" height="6" stroke-dasharray="2 1.5"/><path d="M8 8l5.5 2-2.3 1.2L10 13.5z"/>',
  brush: '<circle cx="8" cy="8" r="5" opacity=".45"/><circle cx="8" cy="8" r="2.6"/>',
  rect: '<rect x="2.5" y="4" width="11" height="8"/>',
  ellipse: '<ellipse cx="8" cy="8" rx="5.5" ry="4"/>',
  marquee: '<rect x="2.5" y="2.5" width="11" height="11" stroke-dasharray="2 2"/>',
  pencil: '<path d="M3 13l1-3.5L11 2.5l2.5 2.5L6.5 12z"/>',
  eraser: '<path d="M6 13l-3.5-3.5 6-6L13 8l-5 5z"/><path d="M6 13h7.5"/>',
  fill: '<path d="M3 8l5-5 5 5-5 5z"/><path d="M13.5 11.5c0 1-.6 1.8-1.2 1.8s-1.3-.8-1.3-1.8.8-2 1.3-2.5c.4.5 1.2 1.5 1.2 2.5z"/>',
  line: '<path d="M3 13L13 3"/>',
  tool: '<path d="M10.5 2.5a3 3 0 0 0-3.8 3.8L2.5 10.5l3 3 4.2-4.2a3 3 0 0 0 3.8-3.8l-2 2-2-.5-.5-2z"/>',
  project: '<path d="M2 5l6-3 6 3v6l-6 3-6-3z"/><path d="M2 5l6 3 6-3M8 8v6"/>',
  skeleton: '<circle cx="8" cy="3.5" r="1.8"/><path d="M8 5.5v5M4 7.5h8M8 10.5l-3 3.5M8 10.5l3 3.5"/>',
  constraint: '<path d="M6.5 9.5l3-3"/><path d="M7 4.5l1-1a2.8 2.8 0 0 1 4 4l-1 1M9 11.5l-1 1a2.8 2.8 0 0 1-4-4l1-1"/>',
  image: '<rect x="2.5" y="2.5" width="11" height="11" rx="1"/><path d="M2.5 10.5l3-3 3 3 2-2 3 3"/>',
  weights: '<path d="M8 2s4.5 5 4.5 8a4.5 4.5 0 0 1-9 0C3.5 7 8 2 8 2z"/><path d="M5.5 10.5a2.5 2.5 0 0 0 2.5 2.5"/>',
  physics: '<circle cx="8" cy="8" r="2"/><ellipse cx="8" cy="8" rx="6.5" ry="2.8"/><ellipse cx="8" cy="8" rx="2.8" ry="6.5" transform="rotate(45 8 8)"/>',
  paint: '<path d="M13.5 2.5L8 9.5l-1.5-1.5 7-5.5z"/><path d="M6.5 9.5c-2 0-2.5 1.5-2.5 2.5S3 14 2 14c3 0 5-1 5-3"/>',
  lock: '<rect x="3.5" y="7" width="9" height="7" rx="1"/><path d="M5.5 7V5a2.5 2.5 0 0 1 5 0"/>',
  pin: '<path d="M10 2l4 4-2 1-2.5 2.5.5 3-1 1-3-3-4 4M6 6l1-1 3 .5L12.5 3"/>',
  eye: '<path d="M1.5 8s2.5-4.5 6.5-4.5S14.5 8 14.5 8 12 12.5 8 12.5 1.5 8 1.5 8z"/><circle cx="8" cy="8" r="1.8"/>',
  camera: '<rect x="1.5" y="4.5" width="9" height="7" rx="1.2"/><path d="M10.5 7.5l4-2v5l-4-2"/>',
  folder: '<path d="M2 4.5h4l1.5 1.5H14v6.5H2z"/>',
  filter: '<path d="M2 3h12l-4.5 5.5V13l-3-1.5v-3z"/>',
  chevronRight: '<path d="M6 4l4 4-4 4"/>',
  chevronDown: '<path d="M5 6l3 3 3-3"/>',
  grip: '<path d="M5 6h.01M8 6h.01M11 6h.01M5 10h.01M8 10h.01M11 10h.01" stroke-width="2"/>',
  onion: '<circle cx="6" cy="8" r="4"/><circle cx="10" cy="8" r="4" opacity=".55"/>',
  com: '<circle cx="8" cy="8" r="5"/><path d="M8 3v10M3 8h10"/>',
  trail: '<path d="M2 12c3-8 6 0 12-8" stroke-dasharray="1 2.5"/><circle cx="2.5" cy="12" r="1"/>',
  first: '<path d="M3.5 3v10M13 3L6 8l7 5z"/>',
  prev: '<path d="M11 3L5 8l6 5z"/>',
  play: '<path d="M4.5 2.5l9 5.5-9 5.5z" fill="currentColor"/>',
  next: '<path d="M5 3l6 5-6 5z"/>',
  last: '<path d="M12.5 3v10M3 3l7 5-7 5z"/>',
  loop: '<path d="M3 7V6a2 2 0 0 1 2-2h7l-2-2M13 9v1a2 2 0 0 1-2 2H4l2 2"/>',
  folderGroup: '<path d="M2 4.5h4l1.5 1.5H14v6.5H2z"/>',
  pause: '<path d="M5.5 3v10M10.5 3v10" stroke-width="2.2"/>',
  key: '<path d="M8 2l5 6-5 6-5-6z"/>',
  plus: '<path d="M8 3v10M3 8h10"/>',
  flag: '<path d="M4 14V2.5M4 3h8l-2 3 2 3H4"/>',
  clip: '<path d="M3 3v6a3 3 0 0 0 3 3h7M3 3h7M9 9l4 3-4 3"/>',
  up: '<path d="M4 10l4-4 4 4"/>',
  down: '<path d="M4 6l4 4 4-4"/>',
  trash: '<path d="M3 4.5h10M6.5 4.5V3h3v1.5M4.5 4.5l.7 8.5h5.6l.7-8.5"/>',
} as const;

export type IconName = keyof typeof PATHS;

export function iconSvg(name: IconName, size = 14): string {
  return `<svg aria-hidden="true" width="${size}" height="${size}" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" style="flex:none">${PATHS[name]}</svg>`;
}

/** A span wrapping the icon (so it can be coloured with CSS `color`). */
export function icon(name: IconName, size = 14, cls = ""): HTMLElement {
  const s = document.createElement("span");
  s.className = `ico ${cls}`.trim();
  s.innerHTML = iconSvg(name, size);
  return s;
}

/** The Petunia flower logo from the mockup. */
export const LOGO_SVG =
  '<svg role="img" aria-label="Petunia" width="20" height="20" viewBox="0 0 18 18"><g fill="#c94f7c"><circle cx="9" cy="4.6" r="3.4"/><circle cx="13.2" cy="7.7" r="3.4"/><circle cx="11.6" cy="12.6" r="3.4"/><circle cx="6.4" cy="12.6" r="3.4"/><circle cx="4.8" cy="7.7" r="3.4"/></g><circle cx="9" cy="9" r="2.4" fill="#f5d36b"/></svg>';
