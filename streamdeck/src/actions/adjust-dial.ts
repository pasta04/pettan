import { action, type DialDownEvent, type DialRotateEvent, type TouchTapEvent } from "@elgato/streamdeck";

import { defaultDialStep, displayName, formatValue, fromDisplay, parseNumber, readParam } from "../params";
import { NO_VALUE, valueIndicator } from "../render";
import { PettanAction, type ActionHandle } from "./base";
import { numericParam } from "./adjust-common";

export type AdjustDialSettings = { param: string; step: string };

/** `adjust-dial`: rotate to nudge a parameter, press or touch to reset it (spec 06 §4.2). */
@action({ UUID: "com.pasta04.pettan.adjust-dial" })
export class AdjustDialAction extends PettanAction<AdjustDialSettings> {
	protected withDefaults(settings: Partial<AdjustDialSettings>): AdjustDialSettings {
		const spec = numericParam(settings.param);
		const step = parseNumber(settings.step);
		return { param: spec.name, step: step === undefined ? String(defaultDialStep(spec)) : String(settings.step) };
	}

	protected override settingsChanged(previous: AdjustDialSettings, next: AdjustDialSettings): AdjustDialSettings {
		// The default step depends on the parameter, as for the adjust key (spec 06 §6).
		if (previous.param !== next.param) {
			return { ...next, step: String(defaultDialStep(numericParam(next.param))) };
		}
		return next;
	}

	protected async render(action: ActionHandle<AdjustDialSettings>, settings: AdjustDialSettings): Promise<void> {
		const spec = numericParam(settings.param);
		const active = this.active();
		const value = active === null ? undefined : readParam(active.adjustments, spec);
		await this.drawDial(action, {
			title: displayName(spec.name),
			value: value === undefined ? NO_VALUE : formatValue(spec, value),
			indicator: value === undefined ? 0 : valueIndicator(value, spec.min, spec.max),
		});
	}

	override async onDialRotate(ev: DialRotateEvent<AdjustDialSettings>): Promise<void> {
		const action = ev.action as unknown as ActionHandle<AdjustDialSettings>;
		const settings = this.settingsOf(action, ev.payload.settings);
		const spec = numericParam(settings.param);
		const step = parseNumber(settings.step) ?? defaultDialStep(spec);
		// All ticks of one event become one command (spec 06 §4.2).
		await this.run(action, {
			type: "nudge_adjustment",
			param: spec.name,
			delta: fromDisplay(spec, step * ev.payload.ticks),
		});
	}

	override async onDialDown(ev: DialDownEvent<AdjustDialSettings>): Promise<void> {
		await this.reset(ev.action as unknown as ActionHandle<AdjustDialSettings>, ev.payload.settings);
	}

	override async onTouchTap(ev: TouchTapEvent<AdjustDialSettings>): Promise<void> {
		await this.reset(ev.action as unknown as ActionHandle<AdjustDialSettings>, ev.payload.settings);
	}

	private async reset(action: ActionHandle<AdjustDialSettings>, fallback: Partial<AdjustDialSettings>): Promise<void> {
		const spec = numericParam(this.settingsOf(action, fallback).param);
		await this.run(action, { type: "reset_adjustments", params: [spec.name] });
	}
}
