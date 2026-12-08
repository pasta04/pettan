import { action, type KeyDownEvent } from "@elgato/streamdeck";

import { ALL_PARAMS, getParam } from "../params";
import { PettanAction, type ActionHandle } from "./base";
import { valueFace } from "./adjust-common";

export type AdjustResetSettings = { param: string };

/** `adjust-reset`: resets one parameter, or all of them. */
@action({ UUID: "com.pasta04.pettan.adjust-reset" })
export class AdjustResetAction extends PettanAction<AdjustResetSettings> {
	protected withDefaults(settings: Partial<AdjustResetSettings>): AdjustResetSettings {
		const spec = getParam(settings.param);
		return { param: spec !== undefined && spec.kind === "number" ? spec.name : ALL_PARAMS };
	}

	protected async render(action: ActionHandle<AdjustResetSettings>, settings: AdjustResetSettings): Promise<void> {
		const spec = getParam(settings.param);
		const active = this.active();
		if (spec === undefined) {
			// "All parameters" has no single value to show: plain icon (spec 06 §5.1).
			await this.drawKey(action, { icon: "adjust-reset", dimmed: active === null });
		} else {
			await this.drawKey(action, valueFace("adjust-reset", spec, active));
		}
	}

	override async onKeyDown(ev: KeyDownEvent<AdjustResetSettings>): Promise<void> {
		const action = ev.action as unknown as ActionHandle<AdjustResetSettings>;
		const spec = getParam(this.settingsOf(action, ev.payload.settings).param);
		// Dotted names stay strings in reset_adjustments.params (spec 06 §4.1).
		await this.run(
			action,
			spec === undefined ? { type: "reset_adjustments" } : { type: "reset_adjustments", params: [spec.name] },
		);
	}
}
