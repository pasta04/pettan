import { action, type KeyDownEvent, type KeyUpEvent } from "@elgato/streamdeck";

import { PettanAction, oneOf, type ActionHandle } from "./base";

const BEHAVIORS = ["hold", "toggle"] as const;
export type CompareSettings = { behavior: (typeof BEHAVIORS)[number] };

/** `compare`: shows the unadjusted image while held, or toggles it. */
@action({ UUID: "com.pasta04.pettan.compare" })
export class CompareAction extends PettanAction<CompareSettings> {
	protected withDefaults(settings: Partial<CompareSettings>): CompareSettings {
		return { behavior: oneOf(settings.behavior, BEHAVIORS, "hold") };
	}

	protected async render(action: ActionHandle<CompareSettings>, settings: CompareSettings): Promise<void> {
		const active = this.active();
		await this.drawKey(action, {
			icon: "compare",
			dimmed: active === null,
			active: settings.behavior === "toggle" && active !== null && active.compare,
		});
	}

	override async onKeyDown(ev: KeyDownEvent<CompareSettings>): Promise<void> {
		const action = ev.action as unknown as ActionHandle<CompareSettings>;
		if (this.settingsOf(action, ev.payload.settings).behavior === "hold") {
			await this.run(action, { type: "set_compare", on: true });
		} else {
			const on = !(this.client.state?.active?.compare ?? false);
			await this.run(action, { type: "set_compare", on });
		}
	}

	override async onKeyUp(ev: KeyUpEvent<CompareSettings>): Promise<void> {
		const action = ev.action as unknown as ActionHandle<CompareSettings>;
		// Releasing a hold must always restore the view; skip silently when the connection is gone.
		if (this.settingsOf(action, ev.payload.settings).behavior === "hold" && this.client.connected) {
			await this.run(action, { type: "set_compare", on: false });
		}
	}
}
