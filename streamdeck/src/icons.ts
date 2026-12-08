// Line-art icons (spec 06 §5.3): simple shapes, drawn on a 20 × 20 grid in white.
// The files under com.pasta04.pettan.sdPlugin/imgs/ are generated from here by `npm run icons`,
// and a test checks they are up to date, so the key images and the action list cannot drift.
//
// This module has no imports so that scripts/icons.mjs can load it with Node's type stripping.

const S = 'fill="none" stroke="#ffffff" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"';
const F = 'fill="#ffffff"';

/** "ぺ": the stroke of へ and the handakuten circle, on the 20 × 20 grid. */
export const PE = {
	stroke: [
		[3.5, 12.5],
		[8, 7.5],
		[16, 15],
	] as [number, number][],
	circle: { cx: 15, cy: 5.5, r: 1.8 },
};

function peGlyph(strokeWidth: number): string {
	const d = PE.stroke.map(([x, y], i) => `${i === 0 ? "M" : "L"}${x} ${y}`).join(" ");
	const style = S.replace('stroke-width="1.5"', `stroke-width="${strokeWidth}"`);
	return `<path d="${d}" ${style}/><circle cx="${PE.circle.cx}" cy="${PE.circle.cy}" r="${PE.circle.r}" ${style}/>`;
}

/** Plugin icon layout on the 20 × 20 grid; scripts/icons.mjs rasterises the same numbers to PNG. */
export const PLUGIN_ICON = {
	accent: "#4c9aff",
	rect: { x: 1, y: 1, size: 18, rx: 4.5 },
	glyph: { offset: 2.5, scale: 0.75, strokeWidth: 2.2 },
};

/**
 * The tool icons of pettan's toolbar (crates/pettan-app/src/ui/toolbar.rs `icon`), which are drawn
 * on a 24 × 24 grid: scaled to this 20 × 20 grid, with the stroke widened so it stays 1.5 (#23).
 */
const S24 = S.replace('stroke-width="1.5"', 'stroke-width="1.8"');
function grid24(markup: string): string {
	return `<g transform="scale(${20 / 24})">${markup}</g>`;
}

/** Inner markup per icon name. Names with a suffix are variants chosen by a setting. */
export const ICONS: Readonly<Record<string, string>> = {
	adjust: `<path d="M3 6 H17 M3 14 H17" ${S}/><circle cx="7" cy="6" r="2.2" ${F}/><circle cx="13" cy="14" r="2.2" ${F}/>`,
	"adjust-set": `<path d="M3 13 H17" ${S}/><path d="M7.5 5 H12.5 L10 8.5 Z" ${F}/><path d="M10 10.5 V15.5" ${S}/>`,
	"adjust-reset": `<path d="M5 6.5 A6 6 0 1 1 4 10.5" ${S}/><path d="M4.5 3 V6.8 H8.3" ${S}/><circle cx="10" cy="10.5" r="1.8" ${F}/>`,
	toggle: `<rect x="2.5" y="6" width="15" height="8" rx="4" ${S}/><circle cx="13.5" cy="10" r="2.2" ${F}/>`,
	rotate: `<path d="M15 6.5 A6 6 0 1 0 16 10.5" ${S}/><path d="M15.5 3 V6.8 H11.7" ${S}/>`,
	"rotate-ccw": `<path d="M5 6.5 A6 6 0 1 1 4 10.5" ${S}/><path d="M4.5 3 V6.8 H8.3" ${S}/>`,
	flip: `<path d="M10 2.5 V17.5" ${S} stroke-dasharray="1.5 2"/><path d="M8 5 V15 H3 Z" ${S}/><path d="M12 5 V15 H17 Z" ${F}/>`,
	auto: `<path d="M3.5 16.5 L12 8" ${S}/><path d="M14.5 2.5 V7.5 M12 5 H17 M16.5 10 V13 M15 11.5 H18" ${S}/>`,
	history: `<path d="M7 5 L3.5 8.5 L7 12" ${S}/><path d="M3.5 8.5 H12 A4 4 0 0 1 12 16.5 H8.5" ${S}/>`,
	"history-redo": `<path d="M13 5 L16.5 8.5 L13 12" ${S}/><path d="M16.5 8.5 H8 A4 4 0 0 0 8 16.5 H11.5" ${S}/>`,
	tab: `<path d="M2.5 16.5 V4.5 H8.5 V7 H17.5 V16.5 Z" ${S}/><path d="M9 10 H13.5 M11.5 8 L13.5 10 L11.5 12" ${S}/>`,
	"tab-prev": `<path d="M2.5 16.5 V4.5 H8.5 V7 H17.5 V16.5 Z" ${S}/><path d="M13.5 12 H9 M11 10 L9 12 L11 14" ${S}/>`,
	close: `<path d="M2.5 16.5 V4.5 H8.5 V7 H17.5 V16.5 Z" ${S}/><path d="M8 9.5 L12 13.5 M12 9.5 L8 13.5" ${S}/>`,
	zoom: `<circle cx="8.5" cy="8.5" r="5.5" ${S}/><path d="M12.5 12.5 L17 17" ${S}/>`,
	"zoom-in": `<circle cx="8.5" cy="8.5" r="5.5" ${S}/><path d="M12.5 12.5 L17 17 M6 8.5 H11 M8.5 6 V11" ${S}/>`,
	"zoom-out": `<circle cx="8.5" cy="8.5" r="5.5" ${S}/><path d="M12.5 12.5 L17 17 M6 8.5 H11" ${S}/>`,
	compare: `<rect x="2.5" y="4" width="15" height="12" rx="1" ${S}/><path d="M3.25 4.75 H10 V15.25 H3.25 Z" ${F}/><path d="M10 2.5 V17.5" ${S}/>`,
	tool: `<path d="M6 2.5 V14 H17.5" ${S}/><path d="M2.5 6 H14 V17.5" ${S}/>`,
	"tool-hand": grid24(`<path d="M5 12 V6 A1.5 1.5 0 0 1 8 6 V12 M8 12 V3.5 A1.5 1.5 0 0 1 11 3.5 V12 M11 12 V4 A1.5 1.5 0 0 1 14 4 V12 M14 12 V6.5 A1.5 1.5 0 0 1 17 6.5 V12" ${S24}/><path d="M5.9 18.4 L2.42 13.49 A1.2 1.2 0 0 1 4.38 12.11 L5 13 V12 M5.9 18.4 L8 21.5 H15 L17 17 V12" ${S24}/>`),
	"tool-move": grid24(`<path d="M12 5 V19 M5 12 H19" ${S24}/><path d="M12 1.5 L15.5 6.5 H8.5 Z M12 22.5 L8.5 17.5 H15.5 Z M1.5 12 L6.5 8.5 V15.5 Z M22.5 12 L17.5 15.5 V8.5 Z" ${F}/>`),
	"tool-crop": grid24(`<path d="M6 1 V18 H23 M1 6 H18 V23" ${S24}/>`),
	"tool-straighten": grid24(`<path d="M2 20 H22 M3 15 L21 5" ${S24}/><circle cx="3" cy="15" r="1.8" ${F}/><circle cx="21" cy="5" r="1.8" ${F}/>`),
	export: `<path d="M3.5 12 V16.5 H16.5 V12" ${S}/><path d="M10 3 V12 M6.5 6.5 L10 3 L13.5 6.5" ${S}/>`,
	launch: `<rect x="2.5" y="2.5" width="15" height="15" rx="3.5" ${S}/><path d="M8 6.5 V13.5 L13.5 10 Z" ${F}/>`,
	"adjust-dial": `<circle cx="10" cy="10" r="6.5" ${S}/><path d="M10 10 L10 5.5" ${S}/><path d="M2.5 15 L1.5 17 M17.5 15 L18.5 17" ${S}/>`,
	"angle-dial": `<path d="M2.5 16 H17.5 M2.5 16 L13.5 5" ${S}/><path d="M9 16 A6.5 6.5 0 0 0 7.1 11.4" ${S}/>`,
	"zoom-dial": `<circle cx="8.5" cy="8.5" r="5.5" ${S}/><path d="M12.5 12.5 L17 17 M6 8.5 H11 M8.5 6 V11" ${S}/>`,
	"tab-dial": `<path d="M5 16.5 V5.5 H9.5 V7.5 H15 V16.5 Z" ${S}/><path d="M3 10 L1.5 12 L3 14 M17 10 L18.5 12 L17 14" ${S}/>`,
};

/** Icons chosen by a setting; they have no files of their own. */
const VARIANTS = [
	"rotate-ccw",
	"history-redo",
	"tab-prev",
	"zoom-in",
	"zoom-out",
	"tool-hand",
	"tool-move",
	"tool-crop",
	"tool-straighten",
];

/** The action names that have their own icon files (`imgs/actions/<name>/`). */
export const ACTION_ICON_NAMES: readonly string[] = Object.keys(ICONS).filter(
	(name) => !VARIANTS.includes(name),
);

function inner(name: string): string {
	const markup = ICONS[name];
	if (markup === undefined) throw new Error(`unknown icon: ${name}`);
	return markup;
}

/** `icon.svg`: action list icon, 20 × 20. */
export function iconSvg(name: string): string {
	return `<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 20 20">${inner(name)}</svg>\n`;
}

/** `key.svg`: default key image, 72 × 72, the icon centred on a black key. */
export function keySvg(name: string): string {
	return (
		`<svg xmlns="http://www.w3.org/2000/svg" width="72" height="72" viewBox="0 0 72 72">` +
		`<rect width="72" height="72" fill="#000000"/>` +
		`<g transform="translate(16 16) scale(2)">${inner(name)}</g></svg>\n`
	);
}

/** Icon markup placed in a box of `size` at (`x`, `y`) inside a larger SVG. */
export function placeIcon(name: string, x: number, y: number, size: number): string {
	return `<g transform="translate(${x} ${y}) scale(${size / 20})">${inner(name)}</g>`;
}

/** Category icon: "ぺ" in a rounded square, monochrome white on transparent (28 × 28). */
export function categorySvg(): string {
	return (
		`<svg xmlns="http://www.w3.org/2000/svg" width="28" height="28" viewBox="0 0 20 20">` +
		`<rect x="1.5" y="1.5" width="17" height="17" rx="4" ${S}/>` +
		`<g transform="translate(2.5 2.5) scale(0.75)">${peGlyph(1.5)}</g></svg>\n`
	);
}

/** Plugin icon source: white "ぺ" on an accent rounded square. Rasterised to PNG (256 / 512). */
export function pluginSvg(): string {
	const { accent, rect, glyph } = PLUGIN_ICON;
	return (
		`<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="0 0 20 20">` +
		`<rect x="${rect.x}" y="${rect.y}" width="${rect.size}" height="${rect.size}" rx="${rect.rx}" fill="${accent}"/>` +
		`<g transform="translate(${glyph.offset} ${glyph.offset}) scale(${glyph.scale})">${peGlyph(glyph.strokeWidth)}</g></svg>\n`
	);
}
