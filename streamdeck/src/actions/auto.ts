import { action, type KeyDownEvent } from "@elgato/streamdeck";

import type { Command } from "../protocol";
import { PettanAction, oneOf, type ActionHandle } from "./base";

export const AUTO_KINDS = ["straighten", "extract", "trim", "levels", "white_balance", "threshold"] as const;
export type AutoKind = (typeof AUTO_KINDS)[number];
export type AutoSettings = { kind: AutoKind };

export function autoCommand(kind: AutoKind): Command {
	switch (kind) {
		case "straighten":
			return { type: "auto_straighten" };
		case "extract":
			return { type: "auto_extract" };
		case "trim":
			return { type: "auto_trim" };
		default:
			return { type: "auto_adjust", kind };
	}
}

/** `auto`: runs one of the automatic operations; shows OK when it finishes. */
@action({ UUID: "com.pasta04.pettan.auto" })
export class AutoAction extends PettanAction<AutoSettings> {
	protected withDefaults(settings: Partial<AutoSettings>): AutoSettings {
		return { kind: oneOf(settings.kind, AUTO_KINDS, "straighten") };
	}

	protected async render(action: ActionHandle<AutoSettings>): Promise<void> {
		await this.drawKey(action, { icon: "auto", dimmed: this.active() === null });
	}

	override async onKeyDown(ev: KeyDownEvent<AutoSettings>): Promise<void> {
		const action = ev.action as unknown as ActionHandle<AutoSettings>;
		await this.run(action, autoCommand(this.settingsOf(action, ev.payload.settings).kind), { ok: true });
	}
}
