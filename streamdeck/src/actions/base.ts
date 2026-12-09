import {
	SingletonAction,
	type DidReceiveSettingsEvent,
	type WillAppearEvent,
	type WillDisappearEvent,
} from "@elgato/streamdeck";

import type { Command, State } from "../protocol";
import { renderKey, svgDataUrl, type KeyFace } from "../render";

/** What actions need from `PettanClient`; tests substitute a fake. */
export interface ClientLike {
	readonly connected: boolean;
	readonly state: State | null;
	execute(command: Command): Promise<unknown>;
	on(event: "state", listener: (state: State | null) => void): unknown;
}

/** The parts of a key or dial action instance used here (both `KeyAction` and `DialAction` fit). */
export interface ActionHandle<S> {
	readonly id: string;
	setSettings(settings: S): Promise<void>;
	showAlert(): Promise<void>;
	isKey(): boolean;
	isDial(): boolean;
}

export interface KeyHandle<S> extends ActionHandle<S> {
	setImage(image?: string): Promise<void>;
	showOk(): Promise<void>;
}

export interface FeedbackPayload {
	[key: string]:
		| string
		| number
		| { value?: string | number; opacity?: number }
		| { enabled: boolean }
		| FeedbackPayload;
}

/**
 * Opacity of dial items when not connected or no tab is open (spec 06 §5.2). Layout opacity takes
 * one decimal only, so this is the nearest step to the keys' 35%.
 */
export const DIM_OPACITY = 0.4;

export interface DialHandle<S> extends ActionHandle<S> {
	setFeedback(payload: FeedbackPayload): Promise<void>;
	setFeedbackLayout(layout: string): Promise<void>;
}

export type SettingsValue = string | number | boolean | undefined;
export type Settings = { [key: string]: SettingsValue };

interface Instance<S> {
	action: ActionHandle<S>;
	settings: S;
}

/**
 * Common behaviour of all pettan actions: default settings, the list of visible instances
 * (registered in onWillAppear, removed in onWillDisappear; spec 06 §5), redraw on `state`,
 * and command execution with alert feedback (spec 06 §4.1).
 */
export abstract class PettanAction<S extends Settings> extends SingletonAction<S> {
	protected readonly instances = new Map<string, Instance<S>>();
	/** Last image / feedback sent per instance, so identical updates are skipped (spec 06 §5.1). */
	private readonly lastOutput = new Map<string, string>();

	constructor(protected readonly client: ClientLike) {
		super();
		client.on("state", () => this.renderAll());
	}

	/** Settings with defaults filled in (spec 06 §6: works even when the settings are empty). */
	protected abstract withDefaults(settings: Partial<S>): S;

	/** Draws one instance from the current client state. */
	protected abstract render(action: ActionHandle<S>, settings: S): Promise<void>;

	/** Hook for settings changed in the property inspector; returns the settings to keep. */
	protected settingsChanged(_previous: S, next: S): S {
		return next;
	}

	override async onWillAppear(ev: WillAppearEvent<S>): Promise<void> {
		const action = ev.action as unknown as ActionHandle<S>;
		const given = ev.payload.settings as Partial<S>;
		const settings = this.withDefaults(given);
		this.instances.set(action.id, { action, settings });
		if (!sameSettings(given, settings)) await action.setSettings(settings);
		await this.render(action, settings);
	}

	override onWillDisappear(ev: WillDisappearEvent<S>): void {
		this.instances.delete(ev.action.id);
		this.lastOutput.delete(ev.action.id);
	}

	override async onDidReceiveSettings(ev: DidReceiveSettingsEvent<S>): Promise<void> {
		const action = ev.action as unknown as ActionHandle<S>;
		const previous = this.instances.get(action.id)?.settings ?? this.withDefaults({});
		const given = this.withDefaults(ev.payload.settings as Partial<S>);
		const settings = this.settingsChanged(previous, given);
		this.instances.set(action.id, { action, settings });
		if (!sameSettings(ev.payload.settings as Partial<S>, settings)) await action.setSettings(settings);
		await this.render(action, settings);
	}

	/** Current settings of an instance (falls back to the event's settings). */
	protected settingsOf(action: ActionHandle<S>, fallback: Partial<S>): S {
		return this.instances.get(action.id)?.settings ?? this.withDefaults(fallback);
	}

	protected renderAll(): void {
		for (const { action, settings } of this.instances.values()) {
			void this.render(action, settings).catch(() => undefined);
		}
	}

	/** Sends a command; alerts when not connected or on failure, shows OK on success if asked. */
	protected async run(action: ActionHandle<S>, command: Command, options: { ok?: boolean } = {}): Promise<boolean> {
		if (!this.client.connected) {
			await action.showAlert();
			return false;
		}
		try {
			await this.client.execute(command);
		} catch {
			await action.showAlert();
			return false;
		}
		if (options.ok && action.isKey()) await (action as KeyHandle<S>).showOk();
		return true;
	}

	/** Sets the key image unless it is the same as the last one. */
	protected async drawKey(action: ActionHandle<S>, face: KeyFace): Promise<void> {
		if (!action.isKey()) return;
		const image = svgDataUrl(renderKey(face));
		if (this.lastOutput.get(action.id) === image) return;
		this.lastOutput.set(action.id, image);
		await (action as KeyHandle<S>).setImage(image);
	}

	/**
	 * Sets the dial feedback unless it is the same as the last one. Every item carries an explicit
	 * opacity: dimmed when not connected or no tab is open, like the keys (spec 06 §5.2). It is
	 * always sent because `setFeedback` keeps the previous opacity of items it does not mention.
	 * The layout's `icon` gets the opacity alone, so it keeps the action's own image (#15).
	 */
	protected async drawDial(action: ActionHandle<S>, payload: Record<string, string | number>): Promise<void> {
		if (!action.isDial()) return;
		const opacity = this.active() === null ? DIM_OPACITY : 1;
		const feedback: FeedbackPayload = { icon: { opacity } };
		for (const [k, v] of Object.entries(payload)) feedback[k] = { value: v, opacity };
		const key = JSON.stringify(feedback);
		if (this.lastOutput.get(action.id) === key) return;
		this.lastOutput.set(action.id, key);
		await (action as DialHandle<S>).setFeedback(feedback);
	}

	/** The active document, or null when not connected or no tab is open. */
	protected active(): NonNullable<State["active"]> | null {
		return this.client.connected ? (this.client.state?.active ?? null) : null;
	}
}

function sameSettings(a: object, b: object): boolean {
	const ka = Object.keys(a).filter((k) => (a as Settings)[k] !== undefined);
	const kb = Object.keys(b).filter((k) => (b as Settings)[k] !== undefined);
	return ka.length === kb.length && kb.every((k) => (a as Settings)[k] === (b as Settings)[k]);
}

/** Picks `value` if it is one of `allowed`, else `fallback`. */
export function oneOf<T extends string>(value: unknown, allowed: readonly T[], fallback: T): T {
	return typeof value === "string" && (allowed as readonly string[]).includes(value) ? (value as T) : fallback;
}
