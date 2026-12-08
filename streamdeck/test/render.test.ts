import { describe, expect, it } from "vitest";

import {
	angleIndicator,
	formatAngle,
	formatZoom,
	renderKey,
	svgDataUrl,
	truncateTitle,
	valueIndicator,
	zoomIndicator,
} from "../src/render";

describe("key images (spec 06 §5.1)", () => {
	it("dims the icon when there is nothing to act on", () => {
		expect(renderKey({ icon: "flip", dimmed: true })).toMatchSnapshot();
	});

	it("shows an adjustment value, accented when not default", () => {
		expect(renderKey({ icon: "adjust", value: { text: "0.00", accent: false } })).toMatchSnapshot();
		expect(renderKey({ icon: "adjust", value: { text: "-1.25", accent: true } })).toMatchSnapshot();
	});

	it("uses the accent background for active toggles", () => {
		expect(renderKey({ icon: "toggle", active: true })).toMatchSnapshot();
	});

	it("shows the zoom as a caption", () => {
		expect(renderKey({ icon: "zoom", caption: formatZoom(0.25) })).toMatchSnapshot();
	});

	it("draws fixed icons", () => {
		expect(renderKey({ icon: "history-redo" })).toMatchSnapshot();
	});

	it("escapes text", () => {
		expect(renderKey({ icon: "zoom", caption: "<&>" })).toContain("&#60;&#38;&#62;");
	});

	it("encodes a data URL", () => {
		expect(svgDataUrl("<svg/>")).toBe("data:image/svg+xml;charset=utf8,%3Csvg%2F%3E");
	});
});

describe("dial values (spec 06 §5.2)", () => {
	it("formats angle and zoom", () => {
		expect(formatAngle(-1.3)).toBe("-1.30°");
		expect(formatAngle(2)).toBe("2.00°");
		expect(formatAngle(-0.001)).toBe("0.00°");
		expect(formatZoom(1)).toBe("100%");
		expect(formatZoom(0.25)).toBe("25%");
	});

	it("computes bar positions", () => {
		expect(valueIndicator(0, -100, 100)).toBe(50);
		expect(valueIndicator(1, 0, 1)).toBe(100);
		expect(angleIndicator(-45)).toBe(0);
		expect(angleIndicator(0)).toBe(50);
		expect(zoomIndicator(0.01)).toBe(0);
		expect(zoomIndicator(32)).toBeCloseTo(100);
		expect(zoomIndicator(1)).toBeCloseTo((Math.log2(100) / Math.log2(3200)) * 100);
		expect(zoomIndicator(1000)).toBe(100);
	});

	it("shortens long tab titles", () => {
		expect(truncateTitle("scan.jpg")).toBe("scan.jpg");
		expect(truncateTitle("very_long_file_name.jpg")).toBe("very_long_f…");
		expect(truncateTitle("スキャン画像その1.png")).toBe("スキャン画…");
	});
});
