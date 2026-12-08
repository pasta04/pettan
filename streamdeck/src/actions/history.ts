import { action, type KeyDownEvent } from "@elgato/streamdeck";

import { PettanAction, oneOf, type ActionHandle } from "./base";

const DIRECTIONS = ["undo", "redo"] as const;
export type HistorySettings = { direction: (typeof DIRECTIONS)[number] };

/** `history`: undo / redo; dimmed when there is nothing to undo / redo. */
@action({ UUID: "com.pasta04.pettan.history" })
export class HistoryAction extends PettanAction<HistorySettings> {
	protected withDefaults(settings: Partial<HistorySettings>): HistorySettings {
		return { direction: oneOf(settings.direction, DIRECTIONS, "undo") };
	}

	protected async render(action: ActionHandle<HistorySettings>, settings: HistorySettings): Promise<void> {
		const active = this.active();
		const redo = settings.direction === "redo";
		const available = active !== null && (redo ? active.can_redo : active.can_undo);
		await this.drawKey(action, { icon: redo ? "history-redo" : "history", dimmed: !available });
	}

	override async onKeyDown(ev: KeyDownEvent<HistorySettings>): Promise<void> {
		const action = ev.action as unknown as ActionHandle<HistorySettings>;
		await this.run(action, { type: this.settingsOf(action, ev.payload.settings).direction });
	}
}
