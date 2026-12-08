import { action, type DialDownEvent, type DialRotateEvent, type TouchTapEvent } from "@elgato/streamdeck";

import { NO_VALUE, formatZoom, zoomIndicator } from "../render";
import { PettanAction, type ActionHandle } from "./base";

export type ZoomDialSettings = Record<string, never>;

/** `zoom-dial`: rotate to zoom in steps, press for fit, touch for 100%. */
@action({ UUID: "com.pasta04.pettan.zoom-dial" })
export class ZoomDialAction extends PettanAction<ZoomDialSettings> {
	protected withDefaults(): ZoomDialSettings {
		return {};
	}

	protected async render(action: ActionHandle<ZoomDialSettings>): Promise<void> {
		const active = this.active();
		await this.drawDial(action, {
			title: "ズーム",
			value: active === null ? NO_VALUE : formatZoom(active.zoom),
			indicator: active === null ? 0 : zoomIndicator(active.zoom),
		});
	}

	override async onDialRotate(ev: DialRotateEvent<ZoomDialSettings>): Promise<void> {
		await this.run(ev.action as unknown as ActionHandle<ZoomDialSettings>, {
			type: "nudge_zoom",
			steps: ev.payload.ticks,
		});
	}

	override async onDialDown(ev: DialDownEvent<ZoomDialSettings>): Promise<void> {
		await this.run(ev.action as unknown as ActionHandle<ZoomDialSettings>, { type: "set_zoom", mode: "fit" });
	}

	override async onTouchTap(ev: TouchTapEvent<ZoomDialSettings>): Promise<void> {
		await this.run(ev.action as unknown as ActionHandle<ZoomDialSettings>, { type: "set_zoom", mode: "actual" });
	}
}
