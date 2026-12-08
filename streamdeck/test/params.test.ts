import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

import {
	DISPLAY_NAMES,
	PARAMS,
	defaultDialStep,
	defaultKeyStep,
	formatValue,
	fromDisplay,
	getParam,
	isDefault,
	nestedValues,
	numericParams,
	parseNumber,
	readParam,
	toDisplay,
	toggleParams,
	type ParamSpec,
} from "../src/params";
import type { Adjustments } from "../src/protocol";
import { DEFAULT_ADJUSTMENTS } from "./fixtures";
import { TOGGLE_PARAMS } from "../src/actions/toggle";

const UI = path.join(__dirname, "..", "com.pasta04.pettan.sdPlugin", "ui");

function spec(name: string): ParamSpec {
	const p = getParam(name);
	if (p === undefined) throw new Error(name);
	return p;
}


/** `<option value>` → label pairs of the select bound to `setting` in a property inspector. */
function options(file: string, setting: string): [string, string][] {
	const html = readFileSync(path.join(UI, file), "utf8");
	const select = new RegExp(`<sdpi-select setting="${setting.replace(".", "\\.")}"[^>]*>([\\s\\S]*?)</sdpi-select>`).exec(html);
	if (select === null) throw new Error(`${file}: no select for ${setting}`);
	return [...(select[1] as string).matchAll(/<option value="([^"]*)">([^<]*)<\/option>/g)].map((m) => [
		m[1] as string,
		m[2] as string,
	]);
}

describe("parameter table (spec 06 §4.3)", () => {
	it("has a display name for every parameter and nothing else", () => {
		expect(Object.keys(DISPLAY_NAMES).sort()).toEqual(PARAMS.map((p) => p.name).sort());
	});

	it("matches the shape dump_params writes", () => {
		for (const p of PARAMS) {
			expect(["number", "bool", "enum"]).toContain(p.kind);
			expect(p.min).toBeLessThanOrEqual(p.default);
			expect(p.default).toBeLessThanOrEqual(p.max);
			expect(p.values !== undefined).toBe(p.kind === "enum");
		}
		expect(toggleParams().map((p) => p.name)).toEqual([...TOGGLE_PARAMS]);
	});

	it("uses display units for steps", () => {
		expect(defaultDialStep(spec("exposure"))).toBe(0.05);
		expect(defaultKeyStep(spec("exposure"))).toBe(0.25);
		expect(defaultDialStep(spec("black_point"))).toBe(1);
		expect(defaultKeyStep(spec("black_point"))).toBe(5);
		expect(defaultKeyStep(spec("contrast"))).toBe(5);
		expect(fromDisplay(spec("white_point"), 255)).toBe(1);
		expect(toDisplay(spec("white_point"), 1)).toBe(255);
	});

	it("formats like the GUI panel", () => {
		expect(formatValue(spec("exposure"), 0.5)).toBe("0.50");
		expect(formatValue(spec("exposure"), -1.25)).toBe("-1.25");
		expect(formatValue(spec("exposure"), -0.001)).toBe("0.00");
		expect(formatValue(spec("black_point"), 10 / 255)).toBe("10");
		expect(formatValue(spec("contrast"), 20)).toBe("20");
		expect(formatValue(spec("gamma"), 1)).toBe("1.00");
		expect(isDefault(spec("white_point"), 1)).toBe(true);
		expect(isDefault(spec("contrast"), 3)).toBe(false);
	});

	it("reads nested and non-numeric values", () => {
		const adj: Adjustments = {
			...DEFAULT_ADJUSTMENTS,
			grayscale: true,
			binarize: { ...DEFAULT_ADJUSTMENTS.binarize, method: "adaptive", threshold: 90 },
		};
		expect(readParam(adj, spec("binarize.threshold"))).toBe(90);
		expect(readParam(adj, spec("grayscale"))).toBe(1);
		expect(readParam(adj, spec("invert"))).toBe(0);
		expect(readParam(adj, spec("binarize.method"))).toBe(1);
	});

	it("nests dotted names for set_adjustments", () => {
		expect(nestedValues("binarize.threshold", 100)).toEqual({ binarize: { threshold: 100 } });
		expect(nestedValues("contrast", 20)).toEqual({ contrast: 20 });
	});

	it("parses numbers typed in the property inspector", () => {
		expect(parseNumber("5")).toBe(5);
		expect(parseNumber(" -2.5 ")).toBe(-2.5);
		expect(parseNumber("－５")).toBe(-5);
		expect(parseNumber("")).toBeUndefined();
		expect(parseNumber("abc")).toBeUndefined();
		expect(parseNumber(3)).toBe(3);
		expect(parseNumber(undefined)).toBeUndefined();
	});
});

describe("property inspectors list the parameter table (spec 06 §6)", () => {
	const numeric = numericParams().map((p): [string, string] => [p.name, DISPLAY_NAMES[p.name] as string]);

	it.each(["adjust.html", "adjust-set.html", "adjust-dial.html"])("%s", (file) => {
		expect(options(file, "param")).toEqual(numeric);
	});

	it("adjust-reset.html offers all parameters first", () => {
		expect(options("adjust-reset.html", "param")).toEqual([["all", "すべて"], ...numeric]);
	});

	it("toggle.html offers the four switches", () => {
		expect(options("toggle.html", "param")).toEqual(TOGGLE_PARAMS.map((n) => [n, DISPLAY_NAMES[n]]));
	});
});
