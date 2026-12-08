import { action, type KeyDownEvent } from "@elgato/streamdeck";

import { fromDisplay, nestedValues, parseNumber, toDisplay } from "../params";
import { PettanAction, type ActionHandle } from "./base";
import { numericParam, valueFace } from "./adjust-common";

export type AdjustSetSettings = { param: string; value: string };

/** `adjust-set`: sets a parameter to a fixed value (display units in the settings). */
@action({ UUID: "com.pasta04.pettan.adjust-set" })
export class AdjustSetAction extends PettanAction<AdjustSetSettings> {
	protected withDefaults(settings: Partial<AdjustSetSettings>): AdjustSetSettings {
		const spec = numericParam(settings.param);
		const value = parseNumber(settings.value);
		return {
			param: spec.name,
			value: value === undefined ? String(toDisplay(spec, spec.default)) : String(settings.value),
		};
	}

	protected async render(action: ActionHandle<AdjustSetSettings>, settings: AdjustSetSettings): Promise<void> {
		await this.drawKey(action, valueFace("adjust-set", numericParam(settings.param), this.active()));
	}

	override async onKeyDown(ev: KeyDownEvent<AdjustSetSettings>): Promise<void> {
		const action = ev.action as unknown as ActionHandle<AdjustSetSettings>;
		const settings = this.settingsOf(action, ev.payload.settings);
		const spec = numericParam(settings.param);
		const value = parseNumber(settings.value) ?? toDisplay(spec, spec.default);
		// Nested object for set_adjustments (spec 06 §4.1).
		await this.run(action, { type: "set_adjustments", values: nestedValues(spec.name, fromDisplay(spec, value)) });
	}
}
