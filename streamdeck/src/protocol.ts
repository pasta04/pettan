// Types shared with pettan's control API (spec 04 §5, spec 01 §6 and §9).
// Only the commands this plugin sends are modelled here.

export type BinarizeMethod = "fixed" | "adaptive";

export interface Binarize {
	enabled: boolean;
	method: BinarizeMethod;
	threshold: number;
	radius: number;
	offset: number;
	softness: number;
}

export interface Adjustments {
	exposure: number;
	brightness: number;
	contrast: number;
	highlights: number;
	shadows: number;
	black_point: number;
	white_point: number;
	gamma: number;
	temperature: number;
	tint: number;
	saturation: number;
	vibrance: number;
	hue: number;
	sharpen: number;
	denoise: number;
	grayscale: boolean;
	invert: boolean;
	binarize: Binarize;
}

export type Tool = "hand" | "move" | "crop" | "straighten";

export interface ActiveDocument {
	document_id: number;
	title: string;
	dirty: boolean;
	width: number;
	height: number;
	angle: number;
	zoom: number;
	can_undo: boolean;
	can_redo: boolean;
	selected_layer_id: number;
	adjustments: Adjustments;
	compare: boolean;
	tool: Tool;
}

/** Payload of the `state` notification and the `subscribe` result (spec 04 §5.2). */
export interface State {
	document_count: number;
	active: ActiveDocument | null;
}

/** A partial `Adjustments` object, as `set_adjustments.values` takes it. */
export type AdjustmentValues = { [key: string]: number | boolean | string | AdjustmentValues };

export type ZoomMode = "fit" | "actual" | "in" | "out";
export type AutoAdjustKind = "levels" | "white_balance" | "threshold";
export type ExportFormat = "jpeg" | "png" | "tiff";

export type Command =
	| { type: "nudge_adjustment"; param: string; delta: number }
	| { type: "set_adjustments"; values: AdjustmentValues }
	| { type: "reset_adjustments"; params?: string[] }
	| { type: "rotate_90"; direction: "cw" | "ccw" | "180" }
	| { type: "nudge_angle"; delta: number }
	| { type: "reset_angle" }
	| { type: "flip"; axis: "horizontal" | "vertical" }
	| { type: "auto_straighten" }
	| { type: "auto_extract" }
	| { type: "auto_trim" }
	| { type: "auto_adjust"; kind: AutoAdjustKind }
	| { type: "undo" }
	| { type: "redo" }
	| { type: "switch_tab"; direction: "next" | "prev" }
	| { type: "close_document" }
	| { type: "set_zoom"; mode: ZoomMode }
	| { type: "nudge_zoom"; steps: number }
	| { type: "set_compare"; on: boolean }
	| { type: "set_tool"; tool: Tool }
	| { type: "export_quick"; format: ExportFormat; quality: number };

/** Commands that may run long (spec 06 §3: 120 s instead of 10 s). */
const LONG_COMMANDS: ReadonlySet<Command["type"]> = new Set([
	"export_quick",
	"auto_straighten",
	"auto_extract",
	"auto_trim",
	"auto_adjust",
]);

export const DEFAULT_TIMEOUT_MS = 10_000;
export const LONG_TIMEOUT_MS = 120_000;

export function timeoutFor(command: Command): number {
	return LONG_COMMANDS.has(command.type) ? LONG_TIMEOUT_MS : DEFAULT_TIMEOUT_MS;
}
