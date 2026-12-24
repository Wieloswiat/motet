<script lang="ts">
	import { onMount } from 'svelte';
	import LocalChoice from '#lib/components/LocalChoice.svelte';
	import LocalSwitch from '#lib/components/LocalSwitch.svelte';
	import { getWorldReader } from './theme-reader.js';

	let ready = $state(false);
	const reader = getWorldReader();
	const current = $derived(reader.current);

	const modes = [
		['world', 'World', 'routine'],
		['system', 'System', 'contrast'],
		['light', 'Light', 'light_mode'],
		['dark', 'Dark', 'dark_mode']
	] as const;

	onMount(() => {
		ready = true;
	});
</script>

<section aria-labelledby="s-look">
	<h2 id="s-look">How this World looks to you</h2>
	<fieldset class="content" disabled={!ready}>
		<div class="mode">
			<LocalChoice
				label="Mode"
				options={modes}
				value={current.mode ?? reader.defaults.theme}
				choose={(mode) => reader.change({ ...current, mode })}
			/>
		</div>
		{#if reader.defaults.plain}
			<p>You’re using Motet appearance in every World.</p>
		{:else}
			<LocalSwitch
				label="Use Motet appearance here"
				checked={current.plain === true}
				change={(plain) => reader.change({ ...current, plain })}
			/>
			{#if !current.plain}
				{#if reader.defaults.decoration === 'off'}
					<p>Decoration is off in every World.</p>
				{:else}
					<LocalSwitch
						label="Decoration"
						checked={!current.hideDecoration}
						change={(on) => reader.change({ ...current, hideDecoration: !on })}
					/>
				{/if}
			{/if}
		{/if}
		{#if reader.issue}<p role="alert">{reader.issue}</p>{/if}
		<div class="reset">
			<p class="m-field__help">For this World only, in this browser.</p>
			<button
				class="m-button m-button--variant_text m-button--size_sm"
				type="button"
				disabled={!current.mode && !current.plain && !current.hideDecoration && !reader.issue}
				onclick={() => reader.change({})}>Reset to my defaults</button
			>
		</div>
	</fieldset>
</section>

<style>
	h2 {
		font: var(--display-weight) calc(24px * var(--display-adjust, 1))/1.15 var(--font-display);
		letter-spacing: var(--display-tracking);
		text-transform: var(--display-case);
		margin: 0 0 4px;
	}
	.content {
		min-width: 0;
		margin: 0;
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 4px;
		padding: 0;
		border: 0;
	}
	.mode {
		padding-block: 14px;
		border-bottom: 1px solid var(--line);
	}
	.mode :global(fieldset) {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 16px;
		flex-wrap: wrap;
	}
	.mode :global(legend) {
		float: inline-start;
		font: 600 16px/24px var(--font-ui);
		margin: 0;
	}
	.reset {
		display: flex;
		align-items: center;
		justify-content: space-between;
		flex-wrap: wrap;
		gap: 8px;
	}
	p {
		margin: 0;
	}
</style>
