import { action, type KeyDownEvent } from "@elgato/streamdeck";

import type { Tool } from "../protocol";
import { PettanAction, oneOf, type ActionHandle } from "./base";

const TOOLS = ["hand", "move", "crop", "straighten"] as const satisfies readonly Tool[];
export type ToolSettings = { tool: Tool };

/** `tool`: selects a tool; shows that tool's icon, with an accent background while it is current. */
@action({ UUID: "com.pasta04.pettan.tool" })
export class ToolAction extends PettanAction<ToolSettings> {
	protected withDefaults(settings: Partial<ToolSettings>): ToolSettings {
		return { tool: oneOf(settings.tool, TOOLS, "move") };
	}

	protected async render(action: ActionHandle<ToolSettings>, settings: ToolSettings): Promise<void> {
		const active = this.active();
		await this.drawKey(action, {
			// The toolbar's picture of the chosen tool, so the key says what it does (spec 06 §5.1, #23).
			icon: `tool-${settings.tool}`,
			dimmed: active === null,
			active: active !== null && active.tool === settings.tool,
		});
	}

	override async onKeyDown(ev: KeyDownEvent<ToolSettings>): Promise<void> {
		const action = ev.action as unknown as ActionHandle<ToolSettings>;
		await this.run(action, { type: "set_tool", tool: this.settingsOf(action, ev.payload.settings).tool });
	}
}
