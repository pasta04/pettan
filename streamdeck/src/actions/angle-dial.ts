import { action, type DialDownEvent, type DialRotateEvent, type TouchTapEvent } from "@elgato/streamdeck";

import { parseNumber } from "../params";
import { NO_VALUE, angleIndicator, formatAngle } from "../render";
import { PettanAction, type ActionHandle } from "./base";

export type AngleDialSettings = { step: string };

/** Degrees per tick by default (spec 06 §4.2). */
export const DEFAULT_ANGLE_STEP = 0.1;

/** `angle-dial`: rotate for fine angle, press to reset it, touch to straighten automatically. */
@action({ UUID: "com.pasta04.pettan.angle-dial" })
export class AngleDialAction extends PettanAction<AngleDialSettings> {
	protected withDefaults(settings: Partial<AngleDialSettings>): AngleDialSettings {
		return { step: parseNumber(settings.step) === undefined ? String(DEFAULT_ANGLE_STEP) : String(settings.step) };
	}

	protected async render(action: ActionHandle<AngleDialSettings>): Promise<void> {
		const active = this.active();
		await this.drawDial(action, {
			title: "角度",
			value: active === null ? NO_VALUE : formatAngle(active.angle),
			indicator: active === null ? 0 : angleIndicator(active.angle),
		});
	}

	override async onDialRotate(ev: DialRotateEvent<AngleDialSettings>): Promise<void> {
		const action = ev.action as unknown as ActionHandle<AngleDialSettings>;
		const step = parseNumber(this.settingsOf(action, ev.payload.settings).step) ?? DEFAULT_ANGLE_STEP;
		await this.run(action, { type: "nudge_angle", delta: step * ev.payload.ticks });
	}

	override async onDialDown(ev: DialDownEvent<AngleDialSettings>): Promise<void> {
		await this.run(ev.action as unknown as ActionHandle<AngleDialSettings>, { type: "reset_angle" });
	}

	override async onTouchTap(ev: TouchTapEvent<AngleDialSettings>): Promise<void> {
		await this.run(ev.action as unknown as ActionHandle<AngleDialSettings>, { type: "auto_straighten" });
	}
}
