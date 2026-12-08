import type { Adjustments } from "../src/protocol";

/** Default adjustments (spec 01 §6). */
export const DEFAULT_ADJUSTMENTS: Adjustments = {
	exposure: 0,
	brightness: 0,
	contrast: 0,
	highlights: 0,
	shadows: 0,
	black_point: 0,
	white_point: 1,
	gamma: 1,
	temperature: 0,
	tint: 0,
	saturation: 0,
	vibrance: 0,
	hue: 0,
	sharpen: 0,
	denoise: 0,
	grayscale: false,
	invert: false,
	binarize: { enabled: false, method: "fixed", threshold: 128, radius: 25, offset: 10, softness: 0 },
};
