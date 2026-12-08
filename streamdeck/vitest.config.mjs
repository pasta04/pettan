import { defineConfig } from "vitest/config";

export default defineConfig({
	// Vite's transformer (oxc) can only lower decorators in their legacy form; Node cannot run
	// standard decorators yet. The SDK's @action decorator behaves the same in both forms (it
	// returns a subclass that sets `manifestId`), so tests use the legacy lowering while the
	// bundle keeps TypeScript's standard decorators.
	oxc: { decorator: { legacy: true } },
	test: {
		include: ["test/**/*.test.ts"],
		environment: "node",
	},
});
