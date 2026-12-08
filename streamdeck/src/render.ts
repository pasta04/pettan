// Key images (spec 06 §5.1): SVG strings, 144 × 144, set with setImage as data URLs.

import { placeIcon } from "./icons";

export const ACCENT = "#4c9aff";
export const KEY_SIZE = 144;
/** Opacity of the icon when there is nothing to act on (spec 06 §5.1). */
export const DIMMED_OPACITY = 0.35;

const FONT = `font-family="Segoe UI, Yu Gothic UI, sans-serif" font-weight="600" text-anchor="middle"`;

export interface KeyFace {
	/** Icon name from icons.ts. */
	icon: string;
	/** Draw the icon at 35% opacity (not connected, no tab, nothing to undo...). */
	dimmed?: boolean;
	/** Accent background (toggle on, current tool...). */
	active?: boolean;
	/** Large number under a small icon (adjust actions). */
	value?: { text: string; accent: boolean };
	/** Small text under the icon (zoom percentage). */
	caption?: string;
}

function escapeXml(text: string): string {
	return text.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
}

export function renderKey(face: KeyFace): string {
	const parts: string[] = [];
	parts.push(`<rect width="${KEY_SIZE}" height="${KEY_SIZE}" fill="${face.active ? ACCENT : "#000000"}"/>`);

	let icon: string;
	if (face.value !== undefined) {
		icon = placeIcon(face.icon, 48, 14, 48);
	} else if (face.caption !== undefined) {
		icon = placeIcon(face.icon, 36, 12, 72);
	} else {
		icon = placeIcon(face.icon, 28, 28, 88);
	}
	parts.push(face.dimmed ? `<g opacity="${DIMMED_OPACITY}">${icon}</g>` : icon);

	if (face.value !== undefined) {
		const fill = face.value.accent ? ACCENT : "#ffffff";
		parts.push(`<text x="72" y="120" font-size="44" fill="${fill}" ${FONT}>${escapeXml(face.value.text)}</text>`);
	} else if (face.caption !== undefined) {
		parts.push(`<text x="72" y="126" font-size="26" fill="#ffffff" ${FONT}>${escapeXml(face.caption)}</text>`);
	}

	return (
		`<svg xmlns="http://www.w3.org/2000/svg" width="${KEY_SIZE}" height="${KEY_SIZE}" ` +
		`viewBox="0 0 ${KEY_SIZE} ${KEY_SIZE}">${parts.join("")}</svg>`
	);
}

export function svgDataUrl(svg: string): string {
	return "data:image/svg+xml;charset=utf8," + encodeURIComponent(svg);
}

/** `zoom` (1.0 = 100%) as a percentage label. */
export function formatZoom(zoom: number): string {
	return `${Math.round(zoom * 100)}%`;
}

/** Angle in degrees as `-1.30°` (no `+` for positive values, spec 06 §5.1). */
export function formatAngle(angle: number): string {
	const text = angle.toFixed(2);
	return (Number(text) === 0 ? text.replace(/^-/, "") : text) + "°";
}

function clamp100(x: number): number {
	return Number.isFinite(x) ? Math.min(100, Math.max(0, x)) : 0;
}

/** Dial bar positions (spec 06 §5.2). */
export function valueIndicator(value: number, min: number, max: number): number {
	return clamp100(((value - min) / (max - min)) * 100);
}

export function angleIndicator(angle: number): number {
	return clamp100(((angle + 45) / 90) * 100);
}

export function zoomIndicator(zoom: number): number {
	return clamp100((Math.log2(zoom / 0.01) / Math.log2(3200)) * 100);
}

/** Shortens a tab title to fit the dial's value field: full-width characters count as 2. */
export function truncateTitle(title: string, maxWidth = 12): string {
	// Latin-1 and half-width katakana are narrow; everything else counts as wide.
	const width = (c: string): number => {
		const cp = c.codePointAt(0) ?? 0;
		return cp <= 0xff || (cp >= 0xff61 && cp <= 0xff9f) ? 1 : 2;
	};
	const chars = Array.from(title);
	let total = 0;
	for (const c of chars) total += width(c);
	if (total <= maxWidth) return title;
	let out = "";
	let used = 0;
	for (const c of chars) {
		if (used + width(c) > maxWidth - 1) break;
		out += c;
		used += width(c);
	}
	return out + "…";
}

/** Value shown on dials when not connected (spec 06 §5.2). */
export const NO_VALUE = "—";
