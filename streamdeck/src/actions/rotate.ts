import { action, type KeyDownEvent } from "@elgato/streamdeck";

import { parseNumber } from "../params";
import type { Command } from "../protocol";
import { PettanAction, type ActionHandle } from "./base";

export type RotateSettings = { angle: string };

/** ±90 and 180 are exact quarter turns (rotate_90); other angles are fine rotations (spec 06 §4.1). */
export function rotateCommand(angle: number): Command {
	if (angle === 90) return { type: "rotate_90", direction: "cw" };
	if (angle === -90) return { type: "rotate_90", direction: "ccw" };
	if (angle === 180 || angle === -180) return { type: "rotate_90", direction: "180" };
	return { type: "nudge_angle", delta: angle };
}

/** `rotate`: rotates by a fixed angle. */
@action({ UUID: "com.pasta04.pettan.rotate" })
export class RotateAction extends PettanAction<RotateSettings> {
	protected withDefaults(settings: Partial<RotateSettings>): RotateSettings {
		return { angle: parseNumber(settings.angle) === undefined ? "90" : String(settings.angle) };
	}

	protected async render(action: ActionHandle<RotateSettings>, settings: RotateSettings): Promise<void> {
		const angle = parseNumber(settings.angle) ?? 90;
		await this.drawKey(action, { icon: angle < 0 ? "rotate-ccw" : "rotate", dimmed: this.active() === null });
	}

	override async onKeyDown(ev: KeyDownEvent<RotateSettings>): Promise<void> {
		const action = ev.action as unknown as ActionHandle<RotateSettings>;
		const angle = parseNumber(this.settingsOf(action, ev.payload.settings).angle) ?? 90;
		await this.run(action, rotateCommand(angle));
	}
}
