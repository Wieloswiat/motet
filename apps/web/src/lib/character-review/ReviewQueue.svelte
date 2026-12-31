<script lang="ts">
	import SafePost from '#lib/moderation/SafePost.svelte';
	import SafetyReader from '#lib/moderation/SafetyReader.svelte';
	import { sheetText } from '../../routes/characters/safety.js';
	import { portraitUrl } from '../../routes/characters/portrait.js';
	import SheetBody from '../../routes/characters/SheetBody.svelte';
	import { labels, type Result, type Preview, type Entry } from './api.js';

	let {
		result,
		preview,
		open,
		change
	}: {
		result: Result;
		preview?: Preview;
		open: (entry?: Entry) => void;
		change: (action: string, entry?: Entry) => void;
	} = $props();

	const entries = $derived(
		result.entries.toSorted(
			(a, b) => Number(b.status === 'pending') - Number(a.status === 'pending')
		)
	);
</script>

{#snippet actions(entry: Entry)}
	{#if !result.owner && result.actor === entry.author}
		<p>Ask another reviewer to decide on your character.</p>
	{:else if !result.archived}
		<div class="actions">
			{#if entry.status === 'pending'}
				<button
					class="m-button m-button--variant_filled"
					type="button"
					onclick={() => change('approve', entry)}>Approve this version</button
				>
				<button
					class="m-button m-button--variant_text m-button--tone_danger"
					type="button"
					onclick={() => change('decline', entry)}>Decline</button
				>
			{:else if entry.status === 'approved'}
				<button
					class="m-button m-button--variant_outline"
					type="button"
					onclick={() => change('retire', entry)}>Retire character</button
				>
			{:else if entry.status === 'retired'}
				<button
					class="m-button m-button--variant_outline"
					type="button"
					onclick={() => change('reinstate', entry)}>Reinstate this version</button
				>
			{/if}
		</div>
	{/if}
{/snippet}

{#snippet queue()}
	{#if preview}
		{@const { entry, sheet } = preview}
		<button class="m-button m-button--variant_text" type="button" onclick={() => open()}
			>Back to requests</button
		>
		<strong>{labels.get(entry.status)}</strong>
		{#if sheet?.publicCard}
			{@const card = sheet.publicCard}
			<SafePost author={entry.author} text={sheetText(card)}>
				<SheetBody
					card={{ name: card.name, summary: card.summary, sheet: card.sheet }}
					player={entry.author}
					author={entry.author}
					portrait={portraitUrl(entry.author, card)}
				/>
				{@render actions(entry)}
			</SafePost>
		{:else if sheet?.privateCard}
			<SheetBody membersOnly card={sheet.privateCard} player={entry.author} author={entry.author} />
			{@render actions(entry)}
		{:else}
			<p>This character changed. Ask the player to submit the new version.</p>
		{/if}
	{:else}
		{#if result.owner && !result.archived}
			<button
				type="button"
				class="m-button m-button--variant_outline"
				onclick={() => change(result.enabled ? 'disable' : 'enable')}
				>{result.enabled ? 'Turn off approval' : 'Require approval'}</button
			>
		{/if}
		{#if result.enabled}
			<h4>Requests · {entries.length}</h4>
			{#each entries as entry, index (`${entry.author}/${entry.id}`)}
				<button type="button" class="m-page__navItem request" onclick={() => open(entry)}>
					<span
						><strong>{labels.get(entry.status)}</strong> · {index + 1}<br /><bdi
							>{result.actor === entry.author ? 'You' : entry.author}</bdi
						></span
					>
					<span>Read card <span class="m-icon" aria-hidden="true">chevron_right</span></span>
				</button>
			{:else}
				<p>No requests yet. Players can ask for approval from their character sheets.</p>
			{/each}
		{/if}
	{/if}
{/snippet}

{#if result.membersOnly || !preview?.sheet?.publicCard}
	{@render queue()}
{:else}
	<SafetyReader actor={result.actor} page={preview} items={[preview]}>
		{#snippet children(checked)}
			{#if checked}{@render queue()}{/if}
		{/snippet}
	</SafetyReader>
{/if}

<style>
	.request {
		display: flex;
		justify-content: space-between;
		align-items: center;
		width: 100%;
		gap: 10px;
		padding-block: 12px;
		height: auto;
		white-space: normal;
		text-align: start;
		overflow-wrap: anywhere;
		border-bottom: 1px solid var(--line);
	}
	.request span:last-child {
		white-space: nowrap;
		color: var(--accent-ink);
	}
	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
	}
</style>
