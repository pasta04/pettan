import { action, type DialRotateEvent } from "@elgato/streamdeck";

import { NO_VALUE, truncateTitle } from "../render";
import { PettanAction, type ActionHandle } from "./base";

export type TabDialSettings = Record<string, never>;

/** `tab-dial`: one `switch_tab` per tick (spec 06 §4.2); shows the active tab's title. */
@action({ UUID: "com.pasta04.pettan.tab-dial" })
export class TabDialAction extends PettanAction<TabDialSettings> {
	protected withDefaults(): TabDialSettings {
		return {};
	}

	protected async render(action: ActionHandle<TabDialSettings>): Promise<void> {
		const active = this.active();
		// Layout $A1 (no bar), set in the manifest.
		await this.drawDial(action, { title: "タブ", value: active === null ? NO_VALUE : truncateTitle(active.title) });
	}

	override async onDialRotate(ev: DialRotateEvent<TabDialSettings>): Promise<void> {
		const action = ev.action as unknown as ActionHandle<TabDialSettings>;
		const ticks = ev.payload.ticks;
		const direction = ticks > 0 ? "next" : "prev";
		if (!this.client.connected) {
			await action.showAlert(); // once, not once per tick
			return;
		}
		// Sent without waiting for each reply; pettan handles them in order (spec 06 §4.2).
		await Promise.all(
			Array.from({ length: Math.abs(ticks) }, () => this.run(action, { type: "switch_tab", direction })),
		);
	}
}
