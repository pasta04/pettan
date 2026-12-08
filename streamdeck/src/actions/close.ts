import { action, type KeyDownEvent } from "@elgato/streamdeck";

import { PettanAction, type ActionHandle } from "./base";

export type CloseSettings = Record<string, never>;

/** `close`: closes the active tab. pettan refuses unsaved tabs, which shows the alert. */
@action({ UUID: "com.pasta04.pettan.close" })
export class CloseAction extends PettanAction<CloseSettings> {
	protected withDefaults(): CloseSettings {
		return {};
	}

	protected async render(action: ActionHandle<CloseSettings>): Promise<void> {
		await this.drawKey(action, { icon: "close", dimmed: this.active() === null });
	}

	override async onKeyDown(ev: KeyDownEvent<CloseSettings>): Promise<void> {
		await this.run(ev.action as unknown as ActionHandle<CloseSettings>, { type: "close_document" });
	}
}
