// Parameter table (spec 06 §4.3). The table itself comes from pettan-core (spec 01 §6.1) via
// `cargo run -p pettan-core --example dump_params`; only the display names live here.

import table from "./params.generated.json";
import type { AdjustmentValues, Adjustments } from "./protocol";

export type ParamKind = "number" | "bool" | "enum";

export interface ParamSpec {
	name: string;
	kind: ParamKind;
	min: number;
	max: number;
	default: number;
	step: number;
	display_scale: number;
	digits: number;
	values?: string[];
}

export const PARAMS: readonly ParamSpec[] = table as ParamSpec[];

export const DISPLAY_NAMES: Readonly<Record<string, string>> = {
	exposure: "露出",
	brightness: "明るさ",
	contrast: "コントラスト",
	highlights: "ハイライト",
	shadows: "シャドウ",
	black_point: "黒点",
	white_point: "白点",
	gamma: "ガンマ",
	temperature: "色温度",
	tint: "色かぶり補正",
	saturation: "彩度",
	vibrance: "自然な彩度",
	hue: "色相",
	sharpen: "シャープ",
	denoise: "ノイズ除去",
	grayscale: "グレースケール",
	invert: "階調反転",
	"binarize.enabled": "2 値化",
	"binarize.method": "2 値化 方式",
	"binarize.threshold": "しきい値",
	"binarize.radius": "2 値化 半径",
	"binarize.offset": "2 値化 オフセット",
	"binarize.softness": "2 値化 なめらかさ",
};

/** Value of `param` meaning "all parameters" for `adjust-reset`. */
export const ALL_PARAMS = "all";

const byName = new Map(PARAMS.map((p) => [p.name, p]));

export function getParam(name: string | undefined): ParamSpec | undefined {
	return name === undefined ? undefined : byName.get(name);
}

export function displayName(name: string): string {
	return DISPLAY_NAMES[name] ?? name;
}

/** Parameters selectable by `adjust`, `adjust-set`, `adjust-reset` and the adjust dial. */
export function numericParams(): ParamSpec[] {
	return PARAMS.filter((p) => p.kind === "number");
}

/** Parameters selectable by `toggle` (spec 06 §4.1). */
export function toggleParams(): ParamSpec[] {
	return PARAMS.filter((p) => p.kind !== "number");
}

/** Removes float noise such as 5.0000005 from `step × display_scale`. */
function tidy(x: number): number {
	return Number(x.toPrecision(6));
}

export function toDisplay(spec: ParamSpec, internal: number): number {
	return tidy(internal * spec.display_scale);
}

export function fromDisplay(spec: ParamSpec, display: number): number {
	return display / spec.display_scale;
}

/** Default dial step per tick, in display units (spec 06 §4.3). */
export function defaultDialStep(spec: ParamSpec): number {
	return tidy(spec.step * spec.display_scale);
}

/** Default `adjust` key step, in display units: `step × 5` (spec 06 §4.3). */
export function defaultKeyStep(spec: ParamSpec): number {
	return tidy(spec.step * 5 * spec.display_scale);
}

/** Formats an internal value as the GUI panel does: display value with `digits` decimals, no `+`. */
export function formatValue(spec: ParamSpec, internal: number): string {
	const text = (internal * spec.display_scale).toFixed(spec.digits);
	// toFixed keeps the sign of tiny negatives ("-0.00"); show them as zero.
	return Number(text) === 0 ? text.replace(/^-/, "") : text;
}

/** Reads `param` from `Adjustments` as a number (bool → 0/1, enum → index). */
export function readParam(adjustments: Adjustments, spec: ParamSpec): number | undefined {
	let value: unknown = adjustments;
	for (const key of spec.name.split(".")) {
		if (typeof value !== "object" || value === null) return undefined;
		value = (value as Record<string, unknown>)[key];
	}
	if (typeof value === "number") return value;
	if (typeof value === "boolean") return value ? 1 : 0;
	if (typeof value === "string" && spec.values !== undefined) {
		const index = spec.values.indexOf(value);
		return index >= 0 ? index : undefined;
	}
	return undefined;
}

/** Whether the value differs from the default, compared at display precision. */
export function isDefault(spec: ParamSpec, internal: number): boolean {
	return formatValue(spec, internal) === formatValue(spec, spec.default);
}

/** `binarize.threshold` → `{binarize: {threshold: value}}` for `set_adjustments` (spec 06 §4.1). */
export function nestedValues(name: string, value: number | boolean | string): AdjustmentValues {
	const keys = name.split(".");
	let result: AdjustmentValues | number | boolean | string = value;
	for (let i = keys.length - 1; i >= 0; i--) {
		result = { [keys[i] as string]: result };
	}
	return result as AdjustmentValues;
}

/** Parses a number typed in the property inspector; accepts full-width digits and signs. */
export function parseNumber(value: unknown): number | undefined {
	if (typeof value === "number") return Number.isFinite(value) ? value : undefined;
	if (typeof value !== "string") return undefined;
	const normalized = value
		.trim()
		.replace(/[０-９．]/g, (c) => String.fromCharCode(c.charCodeAt(0) - 0xfee0))
		.replace(/[−－]/g, "-")
		.replace(/＋/g, "+");
	if (normalized === "") return undefined;
	const n = Number(normalized);
	return Number.isFinite(n) ? n : undefined;
}
