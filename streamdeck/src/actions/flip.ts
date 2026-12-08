import { action, type KeyDownEvent } from "@elgato/streamdeck";

import { PettanAction, oneOf, type ActionHandle } from "./base";

const AXES = ["horizontal", "vertical"] as const;
export type FlipSettings = { axis: (typeof AXES)[number] };

/** `flip`: mirrors the frame. */
@action({ UUID: "com.pasta04.pettan.flip" })
export class FlipAction extends PettanAction<FlipSettings> {
	protected withDefaults(settings: Partial<FlipSettings>): FlipSettings {
		return { axis: oneOf(settings.axis, AXES, "horizontal") };
	}

	protected async render(action: ActionHandle<FlipSettings>): Promise<void> {
		await this.drawKey(action, { icon: "flip", dimmed: this.active() === null });
	}

	override async onKeyDown(ev: KeyDownEvent<FlipSettings>): Promise<void> {
		const action = ev.action as unknown as ActionHandle<FlipSettings>;
		await this.run(action, { type: "flip", axis: this.settingsOf(action, ev.payload.settings).axis });
	}
}
