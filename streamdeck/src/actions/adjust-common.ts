// Helpers shared by the adjustment actions (adjust, adjust-set, adjust-reset, adjust-dial).

import { formatValue, getParam, isDefault, numericParams, readParam, type ParamSpec } from "../params";
import type { KeyFace } from "../render";
import type { ActiveDocument } from "../protocol";

export const DEFAULT_PARAM = "exposure";

/** The numeric parameter named by the settings, or the default one. */
export function numericParam(name: unknown): ParamSpec {
	const spec = typeof name === "string" ? getParam(name) : undefined;
	if (spec !== undefined && spec.kind === "number") return spec;
	return getParam(DEFAULT_PARAM) ?? (numericParams()[0] as ParamSpec);
}

/** Key face for adjust / adjust-set / adjust-reset: small icon and the current value (spec 06 §5.1). */
export function valueFace(icon: string, spec: ParamSpec, active: ActiveDocument | null): KeyFace {
	if (active === null) return { icon, dimmed: true };
	const value = readParam(active.adjustments, spec);
	if (value === undefined) return { icon };
	return { icon, value: { text: formatValue(spec, value), accent: !isDefault(spec, value) } };
}
