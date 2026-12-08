import { action, type KeyDownEvent, type KeyUpEvent, type WillDisappearEvent } from "@elgato/streamdeck";

import { defaultKeyStep, fromDisplay, parseNumber } from "../params";
import { PettanAction, type ActionHandle } from "./base";
import { numericParam, valueFace } from "./adjust-common";

export type AdjustSettings = { param: string; step: string };

/** Long press: repeat after 400 ms, then every 80 ms (spec 06 §4.1). */
export const REPEAT_DELAY_MS = 400;
export const REPEAT_INTERVAL_MS = 80;

/** `adjust`: nudges a parameter by a signed step; repeats while held. */
@action({ UUID: "com.pasta04.pettan.adjust" })
export class AdjustAction extends PettanAction<AdjustSettings> {
	private readonly repeats = new Map<string, { delay: NodeJS.Timeout; interval?: NodeJS.Timeout }>();

	protected withDefaults(settings: Partial<AdjustSettings>): AdjustSettings {
		const spec = numericParam(settings.param);
		const step = parseNumber(settings.step);
		return { param: spec.name, step: step === undefined ? String(defaultKeyStep(spec)) : String(settings.step) };
	}

	protected override settingsChanged(previous: AdjustSettings, next: AdjustSettings): AdjustSettings {
		// A step chosen for one parameter rarely suits another: use the new parameter's default (spec 06 §6).
		if (previous.param !== next.param) {
			return { ...next, step: String(defaultKeyStep(numericParam(next.param))) };
		}
		return next;
	}

	protected async render(action: ActionHandle<AdjustSettings>, settings: AdjustSettings): Promise<void> {
		await this.drawKey(action, valueFace("adjust", numericParam(settings.param), this.active()));
	}

	override async onKeyDown(ev: KeyDownEvent<AdjustSettings>): Promise<void> {
		const action = ev.action as unknown as ActionHandle<AdjustSettings>;
		this.stopRepeat(action.id);
		const settings = this.settingsOf(action, ev.payload.settings);
		// Arm the repeat before the first await, so a key-up that arrives meanwhile cancels it.
		const entry: { delay: NodeJS.Timeout; interval?: NodeJS.Timeout } = {
			delay: setTimeout(() => {
				entry.interval = setInterval(() => {
					void this.nudge(action, settings).then((ok) => {
						if (!ok) this.stopRepeat(action.id, entry);
					});
				}, REPEAT_INTERVAL_MS);
			}, REPEAT_DELAY_MS),
		};
		this.repeats.set(action.id, entry);
		if (!(await this.nudge(action, settings))) this.stopRepeat(action.id, entry);
	}

	override onKeyUp(ev: KeyUpEvent<AdjustSettings>): void {
		this.stopRepeat(ev.action.id);
	}

	override onWillDisappear(ev: WillDisappearEvent<AdjustSettings>): void {
		this.stopRepeat(ev.action.id);
		super.onWillDisappear(ev);
	}

	private nudge(action: ActionHandle<AdjustSettings>, settings: AdjustSettings): Promise<boolean> {
		const spec = numericParam(settings.param);
		const step = parseNumber(settings.step) ?? defaultKeyStep(spec);
		return this.run(action, { type: "nudge_adjustment", param: spec.name, delta: fromDisplay(spec, step) });
	}

	/** Stops the repeat of `id` (only if it is still `expected`, when given). */
	private stopRepeat(id: string, expected?: object): void {
		const entry = this.repeats.get(id);
		if (entry === undefined || (expected !== undefined && entry !== expected)) return;
		clearTimeout(entry.delay);
		if (entry.interval !== undefined) clearInterval(entry.interval);
		this.repeats.delete(id);
	}
}
