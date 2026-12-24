<script lang="ts" module>
	import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
	import { nameTooLong } from '#lib/text.js';
	import { facts, contentLines } from './about.js';
	import { invalidText } from './ApplicationField.svelte';

	const graphemes = new Intl.Segmenter(undefined, { granularity: 'grapheme' });

	function descriptionLength(description?: string) {
		return [...graphemes.segment(description?.trim() ?? '')].length;
	}

	export function buildDetails(details: defs.Details) {
		const config: defs.Config = { ...details.config };

		for (const [key] of facts) config[key] = config[key]?.trim() || undefined;
		config.rules = config.rules?.trim() || undefined;

		return {
			...details,
			displayName: details.displayName.trim(),
			description: details.description?.trim() || undefined,
			config
		};
	}

	export function aboutIssue(details: defs.Details): string {
		const { displayName, description, config } = buildDetails(details);

		if (!displayName || nameTooLong(displayName) || /\p{Cc}/u.test(displayName))
			return 'Enter a name of up to 64 characters.';

		if (
			description &&
			(invalidText(description, 8000, true) || descriptionLength(description) > 2000)
		)
			return 'Use up to 2,000 characters (8,000 bytes) for About.';

		if (invalidText(config.rules ?? '', 8000, true))
			return 'Use up to 8,000 bytes for table rules.';

		if (
			config.language &&
			(invalidText(config.language, 35) || !/^[a-z]{2,3}(-[a-z0-9]{1,8})*$/i.test(config.language))
		)
			return 'Choose a main language or clear it.';

		for (const [key, label] of facts) {
			if (invalidText(config[key] ?? '', 160)) return `Use up to 160 bytes for ${label}.`;
		}

		for (const [key, label] of [['tags', 'Tags'] as const, ...contentLines]) {
			const tags = config[key] ?? [];

			if (tags.length > 12 || tags.some((tag) => !tag.trim() || invalidText(tag, 96)))
				return `${label}: use up to 12 items, each up to 96 bytes.`;
		}

		return '';
	}
</script>

<script lang="ts">
	import Tags from './Tags.svelte';
	import WorldLanguage from './WorldLanguage.svelte';

	let { details = $bindable(), tableOnly = false }: { details: defs.Details; tableOnly?: boolean } =
		$props();

	const id = $props.id();
	const descriptionCount = $derived(descriptionLength(details.description));
</script>

<div class="fields">
	{#if !tableOnly}
		<label class="m-field__root">
			<span class="m-field__label">Name</span>
			<span class="m-input__root"
				><input
					class="m-input__control"
					required
					maxlength="640"
					bind:value={details.displayName}
				/></span
			>
		</label>
		<div class="m-textarea__root">
			<label class="m-field__label" for="{id}-about">About</label>
			<textarea
				class="m-textarea__control m-textarea__control--face_reading"
				id="{id}-about"
				aria-describedby="{id}-about-count"
				rows="5"
				style="--rows:5"
				maxlength="8000"
				bind:value={details.description}></textarea>
			<div class="m-textarea__footer">
				<span class="m-textarea__counter" id="{id}-about-count">{descriptionCount} / 2,000</span>
			</div>
		</div>
	{/if}
	{#if details.config}
		{#if !tableOnly}<WorldLanguage bind:details />{/if}
		<div class="table">
			{#each facts.filter(([key]) => !tableOnly || key === 'postLength') as [key, label] (key)}
				<label class="m-field__root">
					<span class="m-field__label">{label}</span>
					<span class="m-input__root"
						><input
							class="m-input__control"
							maxlength="160"
							placeholder={key === 'postLength' ? 'e.g. 2–3 paragraphs' : undefined}
							bind:value={details.config[key]}
						/></span
					>
				</label>
			{/each}
		</div>
		<Tags label="Tags" bind:values={details.config.tags} />
		<fieldset class="fields">
			<legend>Content lines</legend>
			{#each contentLines as [key, label] (key)}
				<Tags {label} bind:values={details.config[key]} />
			{/each}
		</fieldset>
		<label class="m-textarea__root">
			<span class="m-field__label">Table rules</span>
			<textarea
				class="m-textarea__control m-textarea__control--face_reading"
				rows="4"
				style="--rows:4"
				maxlength="8000"
				bind:value={details.config.rules}></textarea>
		</label>
	{/if}
</div>

<style>
	.fields,
	.table {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		min-width: 0;
		gap: 20px;
	}
	.table {
		grid-template-columns: repeat(auto-fit, minmax(min(224px, 100%), 1fr));
		gap: 16px;
	}
	legend {
		font: 600 16px/24px var(--font-ui);
		margin-bottom: 12px;
	}
</style>
