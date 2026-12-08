import { action, type KeyDownEvent } from "@elgato/streamdeck";

import { getParam, readParam, type ParamSpec } from "../params";
import { PettanAction, type ActionHandle } from "./base";

export const TOGGLE_PARAMS = ["grayscale", "invert", "binarize.enabled", "binarize.method"] as const;
export type ToggleSettings = { param: string };

function toggleParam(name: unknown): ParamSpec {
	const valid = typeof name === "string" && (TOGGLE_PARAMS as readonly string[]).includes(name);
	return getParam(valid ? (name as string) : TOGGLE_PARAMS[0]) as ParamSpec;
}

/** `toggle`: flips a boolean parameter, or switches the binarize method. */
@action({ UUID: "com.pasta04.pettan.toggle" })
export class ToggleAction extends PettanAction<ToggleSettings> {
	protected withDefaults(settings: Partial<ToggleSettings>): ToggleSettings {
		return { param: toggleParam(settings.param).name };
	}

	protected async render(action: ActionHandle<ToggleSettings>, settings: ToggleSettings): Promise<void> {
		const active = this.active();
		if (active === null) {
			await this.drawKey(action, { icon: "toggle", dimmed: true });
			return;
		}
		// On = true for booleans, "adaptive" (index 1) for the method.
		const value = readParam(active.adjustments, toggleParam(settings.param));
		await this.drawKey(action, { icon: "toggle", active: value === 1 });
	}

	override async onKeyDown(ev: KeyDownEvent<ToggleSettings>): Promise<void> {
		const action = ev.action as unknown as ActionHandle<ToggleSettings>;
		const spec = toggleParam(this.settingsOf(action, ev.payload.settings).param);
		await this.run(action, { type: "nudge_adjustment", param: spec.name, delta: 1 });
	}
}
