import { action, type KeyDownEvent } from "@elgato/streamdeck";

import { PettanAction, oneOf, type ActionHandle } from "./base";

const DIRECTIONS = ["next", "prev"] as const;
export type TabSettings = { direction: (typeof DIRECTIONS)[number] };

/** `tab`: switches to the next / previous tab. */
@action({ UUID: "com.pasta04.pettan.tab" })
export class TabAction extends PettanAction<TabSettings> {
	protected withDefaults(settings: Partial<TabSettings>): TabSettings {
		return { direction: oneOf(settings.direction, DIRECTIONS, "next") };
	}

	protected async render(action: ActionHandle<TabSettings>, settings: TabSettings): Promise<void> {
		const icon = settings.direction === "prev" ? "tab-prev" : "tab";
		await this.drawKey(action, { icon, dimmed: this.active() === null });
	}

	override async onKeyDown(ev: KeyDownEvent<TabSettings>): Promise<void> {
		const action = ev.action as unknown as ActionHandle<TabSettings>;
		await this.run(action, { type: "switch_tab", direction: this.settingsOf(action, ev.payload.settings).direction });
	}
}
