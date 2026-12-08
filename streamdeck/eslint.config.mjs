import js from "@eslint/js";
import tseslint from "typescript-eslint";

export default tseslint.config(
	{
		ignores: [
			"node_modules/",
			"com.pasta04.pettan.sdPlugin/bin/",
			"com.pasta04.pettan.sdPlugin/logs/",
			// Vendored, minified third-party code (spec 06 §6).
			"com.pasta04.pettan.sdPlugin/ui/sdpi-components.js",
		],
	},
	js.configs.recommended,
	...tseslint.configs.recommended,
	{
		files: ["**/*.mjs"],
		languageOptions: { globals: { console: "readonly", process: "readonly", URL: "readonly" } },
	},
	{
		rules: {
			"@typescript-eslint/no-unused-vars": ["error", { argsIgnorePattern: "^_" }],
			eqeqeq: ["error", "always"],
		},
	},
);
