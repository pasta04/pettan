import { action, type KeyDownEvent } from "@elgato/streamdeck";

import type { ZoomMode } from "../protocol";
import { formatZoom } from "../render";
import { PettanAction, oneOf, type ActionHandle } from "./base";

const MODES = ["fit", "actual", "in", "out"] as const satisfies readonly ZoomMode[];
export type ZoomSettings = { mode: ZoomMode };

/** `zoom`: sets the zoom; fit / actual keys show the current zoom (spec 06 §5.1). */
@action({ UUID: "com.pasta04.pettan.zoom" })
export class ZoomAction extends PettanAction<ZoomSettings> {
	protected withDefaults(settings: Partial<ZoomSettings>): ZoomSettings {
		return { mode: oneOf(settings.mode, MODES, "fit") };
	}

	protected async render(action: ActionHandle<ZoomSettings>, settings: ZoomSettings): Promise<void> {
		const active = this.active();
		const icon = settings.mode === "in" ? "zoom-in" : settings.mode === "out" ? "zoom-out" : "zoom";
		if (active === null) {
			await this.drawKey(action, { icon, dimmed: true });
		} else if (settings.mode === "fit" || settings.mode === "actual") {
			await this.drawKey(action, { icon, caption: formatZoom(active.zoom) });
		} else {
			await this.drawKey(action, { icon });
		}
	}

	override async onKeyDown(ev: KeyDownEvent<ZoomSettings>): Promise<void> {
		const action = ev.action as unknown as ActionHandle<ZoomSettings>;
		await this.run(action, { type: "set_zoom", mode: this.settingsOf(action, ev.payload.settings).mode });
	}
}
