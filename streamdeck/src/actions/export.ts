import { action, type KeyDownEvent } from "@elgato/streamdeck";

import { parseNumber } from "../params";
import type { ExportFormat } from "../protocol";
import { PettanAction, oneOf, type ActionHandle } from "./base";

const FORMATS = ["jpeg", "png", "tiff"] as const satisfies readonly ExportFormat[];
/** `quality` comes from an sdpi-range (number) or older text settings (string). */
export type ExportSettings = { format: ExportFormat; quality: number };

export const DEFAULT_QUALITY = 92;

/** `export`: quick export next to the source file (pettan never overwrites, spec 01 §9.1). */
@action({ UUID: "com.pasta04.pettan.export" })
export class ExportAction extends PettanAction<ExportSettings> {
	protected withDefaults(settings: Partial<ExportSettings>): ExportSettings {
		const quality = parseNumber(settings.quality);
		return {
			format: oneOf(settings.format, FORMATS, "jpeg"),
			// pettan rejects out-of-range quality instead of clamping; keep the setting valid here.
			quality: quality === undefined ? DEFAULT_QUALITY : Math.min(100, Math.max(1, Math.round(quality))),
		};
	}

	protected async render(action: ActionHandle<ExportSettings>): Promise<void> {
		await this.drawKey(action, { icon: "export", dimmed: this.active() === null });
	}

	override async onKeyDown(ev: KeyDownEvent<ExportSettings>): Promise<void> {
		const action = ev.action as unknown as ActionHandle<ExportSettings>;
		const { format, quality } = this.settingsOf(action, ev.payload.settings);
		await this.run(action, { type: "export_quick", format, quality }, { ok: true });
	}
}
