<script lang="ts">
	import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
	import { page } from '$app/state';
	import { tick, type Snippet } from 'svelte';
	import { languages } from '#lib/components/motet/LanguagePicker.svelte';
	import { themeName } from '#lib/motet/theme.js';
	import About, { aboutIssue, buildDetails } from '#lib/world-management/About.svelte';
	import { facts, contentLines } from '#lib/world-management/about.js';
	import Recruiting, {
		buildRecruiting,
		recruitingIssue
	} from '#lib/world-management/Recruiting.svelte';
	import WorldLanguage from '#lib/world-management/WorldLanguage.svelte';
	import ThemeEditor from '#lib/world-management/ThemeEditor.svelte';
	import { worldHandle } from './handle.js';
	import SetupPreview, { policyLabel } from './SetupPreview.svelte';
	import SetupTable, { type TableChoices } from './SetupTable.svelte';
	import WorldDetails from './WorldDetails.svelte';

	let {
		details = $bindable(),
		creatorDirty = $bindable(false),
		input = $bindable(),
		domain,
		owner,
		children,
		privateSetup,
		onprepare
	}: {
		details: defs.Details;
		creatorDirty?: boolean;
		input: string;
		domain: string | null;
		owner: string;
		children: Snippet;
		privateSetup: boolean;
		onprepare: (handle: string, settings?: defs.Details) => void;
	} = $props();

	const segments = new Intl.Segmenter(undefined, { granularity: 'grapheme' });
	const id = $props.id();
	const steps = ['The World', 'Table', 'Look', 'People', 'Review'];
	let step = $state(0);
	let choices = $state<TableChoices>({});
	let heading: HTMLElement;
	const handle = $derived(worldHandle(input, domain));

	const normalized = $derived.by(() => {
		const draft = buildDetails(details);
		draft.config.recruiting = buildRecruiting(details);

		return draft;
	});

	const call = $derived(normalized.config.recruiting);

	const custom = $derived(
		!!normalized.description ||
			normalized.joinPolicy !== 'invite' ||
			Object.values(normalized.config).some((value) => value !== undefined)
	);

	const basics = $derived(
		aboutIssue({
			displayName: details.displayName,
			description: details.description,
			joinPolicy: details.joinPolicy
		})
	);

	const table = $derived(aboutIssue(details));
	const recruitment = $derived(recruitingIssue(details));

	const blocked = $derived.by(() => {
		if (!handle || basics) return 0;

		if (table) return 1;

		if (recruitment) return 3;

		return 4;
	});

	function visit(index: number) {
		if (index > step && index > blocked) return;
		step = index;
		void tick().then(() => heading?.focus());
	}

	function prepare() {
		if (handle && blocked === 4 && (step === 4 || !custom))
			onprepare(handle, custom ? normalized : undefined);
	}
</script>

{#snippet row(label: string, value: string | undefined, index: number)}
	{#if value}<div class="row">
			<dt>{label}</dt>
			<dd dir="auto">{value}</dd>
			<button
				type="button"
				class="m-button m-button--variant_text m-button--size_sm"
				aria-label="Change {label.toLowerCase()}"
				onclick={() => visit(index)}>Change</button
			>
		</div>{/if}
{/snippet}

<div class="setup">
	<div class="form">
		{#if !privateSetup}<div class="m-steps__root">
				<ol class="m-steps__list" aria-label="World setup">
					{#each steps as title, i (title)}
						<li
							class="m-steps__step"
							data-state={i < step ? 'complete' : i === step ? 'current' : 'upcoming'}
							aria-current={i === step ? 'step' : undefined}
						>
							<span class="m-steps__marker" aria-hidden="true"
								>{#if i < step}<span class="m-icon">check</span>{:else}{i + 1}{/if}</span
							>
							<button
								class="m-steps__title"
								aria-label="Step {i + 1}: {title}"
								type="button"
								disabled={i > step && i > blocked}
								onclick={() => visit(i)}>{title}</button
							>
						</li>
					{/each}
				</ol>
			</div>{/if}
		<section class="cw-card m-vt-pane" aria-label="World details">
			<h2 class="cw-h" tabindex="-1" bind:this={heading}>
				{privateSetup ? 'World members' : steps[step]}
			</h2>
			{#if step === 0}
				{@render children()}
				{#if !privateSetup}
					<WorldDetails
						{domain}
						bind:name={details.displayName}
						bind:input
						blocked={!!basics}
						button="{steps[1]} →"
						oncreate={() => visit(1)}
					>
						<div class="m-textarea__root">
							<label class="m-field__label" for="{id}-about">In a few lines</label>
							<textarea
								class="m-textarea__control m-textarea__control--face_reading"
								id="{id}-about"
								aria-describedby="{id}-counter"
								rows="3"
								style="--rows:3"
								maxlength="8000"
								bind:value={details.description}></textarea>
							<div class="m-textarea__footer">
								<span></span><span id="{id}-counter" class="m-textarea__counter"
									>{[...segments.segment(details.description?.trim() ?? '')].length} / 2,000</span
								>
							</div>
						</div>
						<WorldLanguage bind:details />
						<p class="cw-note">
							The World’s name, handle and settings will be public. You can also set up the table,
							theme and recruiting later in Manage.
						</p>
						{#if basics && details.displayName.trim()}<p role="alert">{basics}</p>{/if}
						{#snippet secondary(disabled)}
							{#if !custom}
								<button
									class="m-button m-button--variant_text"
									type="button"
									{disabled}
									onclick={prepare}>Continue to World key</button
								>
							{:else}
								<button
									class="m-button m-button--variant_text"
									type="button"
									disabled={disabled || blocked < 4}
									onclick={() => visit(4)}>Review settings</button
								>
							{/if}
						{/snippet}
					</WorldDetails>{/if}
			{:else if step === 1}
				{#if details.config}<SetupTable bind:config={details.config} bind:choices />{/if}
				<About bind:details tableOnly />
			{:else if step === 2 && details.config}
				<ThemeEditor
					actor={page.data.session?.did}
					bind:creatorDirty
					bind:theme={details.config.theme}
					name={details.displayName}
					description={details.description}
				/>
			{:else if step === 3}
				<p>World owner: <bdi>{owner}</bdi>. Anyone can read its scenes.</p>
				<Recruiting bind:details />
			{:else if step === 4}
				<dl>
					{@render row('Name', normalized.displayName, 0)}
					{@render row('Account', `@${handle}`, 0)}
					{@render row('Description', normalized.description, 0)}
					{@render row(
						'Language',
						languages.find((language) => language.code === normalized.config.language)?.name,
						0
					)}
					{#each facts as [key, label] (key)}{@render row(label, normalized.config[key], 1)}{/each}
					{@render row('Tags', normalized.config.tags?.join(', '), 1)}
					{#each contentLines as [key, label] (key)}{@render row(
							label,
							normalized.config[key]?.join(', '),
							1
						)}{/each}
					{@render row('Table rules', normalized.config.rules, 1)}
					{@render row('Theme', themeName(normalized.config.theme), 2)}
					{@render row('Joining', policyLabel(normalized.joinPolicy), 3)}
					{@render row('Recruiting', call?.title, 3)}
					{@render row('Notice', call?.notice, 3)}
					{@render row('Seats', call?.seats?.toString(), 3)}
					{@render row(
						'Closes',
						call?.closesAt ? new Date(call.closesAt).toLocaleString() : undefined,
						3
					)}
					{@render row('Questions', call?.fields?.map((field) => field.label).join('\n'), 3)}
				</dl>
				<p>
					After you save your key and choose <strong>Create World</strong>, <bdi>@{handle}</bdi> and
					its settings will be public. Anyone can read the scenes.
					{#if call?.fields?.length}Questions are public, but answers are private.{/if}
				</p>
			{/if}
			{#if step > 0}
				{#if step === 1 && table}<p role="alert">{table}</p>{/if}
				<div class="actions">
					<button
						class="m-button m-button--variant_text"
						type="button"
						onclick={() => visit(step - 1)}
						><span class="m-icon" aria-hidden="true">arrow_back</span>Back</button
					>
					{#if step === 4}
						<button
							type="button"
							class="m-button m-button--variant_filled"
							disabled={blocked < 4}
							onclick={prepare}>Continue to World key</button
						>
					{:else}
						<button
							type="button"
							class="m-button m-button--variant_filled"
							disabled={blocked <= step}
							onclick={() => visit(step + 1)}
							>{steps[step + 1]}<span class="m-icon" aria-hidden="true">arrow_forward</span></button
						>
					{/if}
				</div>
			{/if}
		</section>
	</div>
	{#if !privateSetup}<aside aria-label="World preview">
			<strong class="cw-note">How it looks</strong>
			<SetupPreview {details} {owner} {handle} />
		</aside>{/if}
</div>

<style>
	.setup {
		display: flex;
		flex-wrap: wrap;
		gap: 24px 40px;
		align-items: flex-start;
	}
	.form {
		flex: 999 1 520px;
		max-width: 720px;
		min-width: 0;
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 20px;
	}
	aside {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 10px;
		flex: 1 1 300px;
		min-width: 0;
	}
	@media (min-width: 1000px) {
		aside {
			position: sticky;
			max-width: 380px;
			top: calc(var(--chrome-offset, 72px) + 16px);
		}
	}
	.m-steps__list {
		grid-template-columns: repeat(5, minmax(0, 1fr));
	}
	.m-steps__step {
		--step-gap: 22px;
		grid-template-columns: minmax(0, 1fr);
		justify-items: center;
		align-content: start;
		padding: 0;
	}
	.m-steps__step:not(:last-child)::after {
		inset-inline: calc(50% + var(--step-gap)) calc(-50% + var(--step-gap));
		top: 13px;
		bottom: auto;
		width: auto;
		height: 2px;
		pointer-events: none;
	}
	.m-steps__title {
		cursor: pointer;
		border: none;
		background: none;
		text-align: center;
		padding: 0;
	}
	.m-steps__title:disabled {
		cursor: default;
		color: var(--ink-muted);
	}
	.m-steps__title::before {
		content: '';
		position: absolute;
		inset: 0;
	}
	.m-steps__step:focus-within .m-steps__marker {
		outline: 2px solid var(--focus);
		outline-offset: 3px;
	}
	@container (max-width:559px) {
		.m-steps__step {
			--step-gap: 19px;
			row-gap: 6px;
		}
		.m-steps__title {
			font-size: 12px;
			line-height: 16px;
			overflow-wrap: anywhere;
		}
	}
	dl {
		margin: 0;
	}
	.row {
		display: grid;
		grid-template-columns: minmax(80px, 1fr) minmax(0, 2fr) auto;
		gap: 10px;
		align-items: center;
		padding-block: 10px;
		border-bottom: 1px solid var(--line);
	}
	dt {
		font-weight: 600;
	}
	dd {
		margin: 0;
		white-space: pre-wrap;
	}
	@media (max-width: 560px) {
		.row {
			grid-template-columns: 1fr auto;
		}
		dd {
			grid-column: 1/-1;
		}
		.row button {
			grid-area: 1/2;
		}
	}
</style>
