// Writes the icon files under com.pasta04.pettan.sdPlugin/imgs/ from src/icons.ts (spec 06 §5.3).
// Usage: npm run icons
// The plugin icon must be PNG (256 and 512 px). It is only a rounded square, a polyline and a
// circle, so a small supersampling rasteriser here avoids depending on an SVG renderer.
// Loads the TypeScript module directly through Node's type stripping (Node 22.18+).
import { Buffer } from "node:buffer";
import { mkdirSync, writeFileSync } from "node:fs";
import zlib from "node:zlib";
import path from "node:path";
import url from "node:url";

import { ACTION_ICON_NAMES, PE, PLUGIN_ICON, categorySvg, iconSvg, keySvg, pluginSvg } from "../src/icons.ts";

const here = path.dirname(url.fileURLToPath(import.meta.url));
const root = path.join(here, "..", "com.pasta04.pettan.sdPlugin", "imgs");
const appRes = path.join(here, "..", "..", "crates", "pettan-app", "res");

function write(relative, content) {
	const file = path.join(root, relative);
	mkdirSync(path.dirname(file), { recursive: true });
	writeFileSync(file, content);
}

for (const name of ACTION_ICON_NAMES) {
	write(`actions/${name}/icon.svg`, iconSvg(name));
	write(`actions/${name}/key.svg`, keySvg(name));
}
write("plugin/category.svg", categorySvg());
write("plugin/icon.svg", pluginSvg());

write("plugin/icon.png", rasterPluginIcon(256));
write("plugin/icon@2x.png", rasterPluginIcon(512));
// The pettan.exe icon (spec 07 §7) is the same picture, so both stay in step.
writeFileSync(path.join(appRes, "pettan.ico"), ico([16, 20, 24, 32, 40, 48, 64, 256]));
console.log("icons written");

/** ICO with one PNG image per size (PNG entries are accepted since Windows Vista). */
function ico(sizes) {
	const images = sizes.map((s) => rasterPluginIcon(s));
	const header = Buffer.alloc(6 + 16 * sizes.length);
	header.writeUInt16LE(0, 0);
	header.writeUInt16LE(1, 2); // type: icon
	header.writeUInt16LE(sizes.length, 4);
	let offset = header.length;
	sizes.forEach((s, i) => {
		const e = 6 + 16 * i;
		header[e] = s >= 256 ? 0 : s; // 0 means 256
		header[e + 1] = s >= 256 ? 0 : s;
		header.writeUInt16LE(1, e + 4); // planes
		header.writeUInt16LE(32, e + 6); // bits per pixel
		header.writeUInt32LE(images[i].length, e + 8);
		header.writeUInt32LE(offset, e + 12);
		offset += images[i].length;
	});
	return Buffer.concat([header, ...images]);
}

function distanceToSegment(px, py, [ax, ay], [bx, by]) {
	const dx = bx - ax;
	const dy = by - ay;
	const t = Math.max(0, Math.min(1, ((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)));
	return Math.hypot(px - (ax + t * dx), py - (ay + t * dy));
}

function insideRoundedRect(x, y, { x: rx0, y: ry0, size, rx }) {
	const cx = Math.min(Math.max(x, rx0 + rx), rx0 + size - rx);
	const cy = Math.min(Math.max(y, ry0 + rx), ry0 + size - rx);
	return x >= rx0 && x <= rx0 + size && y >= ry0 && y <= ry0 + size && Math.hypot(x - cx, y - cy) <= rx;
}

/** Same picture as pluginSvg(): accent rounded square, white "ぺ". */
function rasterPluginIcon(size) {
	const { accent, rect, glyph } = PLUGIN_ICON;
	const [ar, ag, ab] = [1, 3, 5].map((i) => parseInt(accent.slice(i, i + 2), 16));
	const half = (glyph.strokeWidth * glyph.scale) / 2;
	const map = ([x, y]) => [glyph.offset + x * glyph.scale, glyph.offset + y * glyph.scale];
	const points = PE.stroke.map(map);
	const [ccx, ccy] = map([PE.circle.cx, PE.circle.cy]);
	const cr = PE.circle.r * glyph.scale;
	const n = 4; // 4 × 4 samples per pixel
	const raw = Buffer.alloc(size * (size * 4 + 1));
	for (let py = 0; py < size; py++) {
		raw[py * (size * 4 + 1)] = 0; // filter: none
		for (let px = 0; px < size; px++) {
			let bg = 0;
			let fg = 0;
			for (let sy = 0; sy < n; sy++) {
				for (let sx = 0; sx < n; sx++) {
					const x = ((px + (sx + 0.5) / n) / size) * 20;
					const y = ((py + (sy + 0.5) / n) / size) * 20;
					if (!insideRoundedRect(x, y, rect)) continue;
					bg++;
					let d = Math.abs(Math.hypot(x - ccx, y - ccy) - cr);
					for (let i = 0; i + 1 < points.length; i++) d = Math.min(d, distanceToSegment(x, y, points[i], points[i + 1]));
					if (d <= half) fg++;
				}
			}
			const o = py * (size * 4 + 1) + 1 + px * 4;
			const alpha = bg / (n * n);
			const white = bg === 0 ? 0 : fg / bg;
			raw[o] = Math.round(ar + (255 - ar) * white);
			raw[o + 1] = Math.round(ag + (255 - ag) * white);
			raw[o + 2] = Math.round(ab + (255 - ab) * white);
			raw[o + 3] = Math.round(alpha * 255);
		}
	}
	return png(size, size, raw);
}

function png(width, height, raw) {
	const chunk = (type, data) => {
		const length = Buffer.alloc(4);
		length.writeUInt32BE(data.length);
		const body = Buffer.concat([Buffer.from(type, "ascii"), data]);
		const crc = Buffer.alloc(4);
		crc.writeUInt32BE(zlib.crc32(body));
		return Buffer.concat([length, body, crc]);
	};
	const header = Buffer.alloc(13);
	header.writeUInt32BE(width, 0);
	header.writeUInt32BE(height, 4);
	header.set([8, 6, 0, 0, 0], 8); // 8-bit RGBA
	return Buffer.concat([
		Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
		chunk("IHDR", header),
		chunk("IDAT", zlib.deflateSync(raw, { level: 9 })),
		chunk("IEND", Buffer.alloc(0)),
	]);
}
