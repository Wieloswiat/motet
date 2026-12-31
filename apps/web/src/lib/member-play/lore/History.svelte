<script lang="ts">
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import { ancestors } from '#lib/lore/pages.js';
	import type { Entry, Library } from './api.js';
	import KeepVersion from './KeepVersion.svelte';
	import Reader from './Reader.svelte';

	let {
		current,
		previous,
		pages,
		more,
		writable,
		onback,
		onolder,
		onrestore
	}: {
		current: Entry;
		previous?: Entry;
		pages: Library['pages'];
		more: boolean;
		writable: boolean;
		onback: () => void;
		onolder: (before: string) => void;
		onrestore: (source: Entry, keepVersion: boolean) => void;
	} = $props();

	const prefs = localPreferences();
	let keepVersion = $state(false);
	const index = $derived(new Map(pages.map((page) => [page.page, page])));
	const parent = $derived(previous?.parent ? index.get(previous.parent) : undefined);

	const unavailable = $derived(
		previous &&
			((previous.parent &&
				(!parent || ancestors(parent, index).some((item) => item.page === current.page))) ||
				previous.links.some((page) => !index.has(page)))
	);

	function restore(version: Entry) {
		if (!writable || unavailable) return;
		const date = prefs.dateLabel(version.updatedAt);

		if (
			window.confirm(
				`Restore version ${version.revision} from ${date} as a new edit? This replaces the title, text, facts, parent and related pages.`
			)
		) {
			onrestore(version, keepVersion);
		}
	}
</script>

<div class="line">
	<button type="button" class="m-button m-button--variant_text m-button--size_sm" onclick={onback}
		>Back to current page</button
	>
	{#if more && previous}
		{@const before = previous.revision}
		<button
			type="button"
			class="m-button m-button--variant_outline m-button--size_sm"
			onclick={() => onolder(before)}>Older version</button
		>
	{/if}
</div>
<div>
	<h2>History of <bdi>{current.title}</bdi></h2>
	<p>
		Current version {current.revision} ·
		<time datetime={current.updatedAt}>{prefs.dateLabel(current.updatedAt)}</time>
	</p>
</div>
{#if previous}
	{@const version = previous}
	<section aria-label="Previous version">
		<h3>
			Previous version {version.revision} ·
			<time datetime={version.updatedAt}>{prefs.dateLabel(version.updatedAt)}</time>
		</h3>
		{#if version.parent}<p>Parent: <bdi>{parent?.title ?? 'Unavailable'}</bdi></p>{/if}
		<Reader page={version} {pages} />
	</section>
	{#if writable}
		{#if unavailable}
			<p>This version can’t be restored because its parent or related pages changed.</p>
		{:else}
			<KeepVersion bind:checked={keepVersion} disabled={false} retaining={current.keepVersion} />
			<button
				type="button"
				class="m-button m-button--variant_filled"
				onclick={() => restore(version)}>Restore as new edit</button
			>
		{/if}
	{/if}
{:else}
	<p>No previous versions have been shared for this page.</p>
{/if}

<style>
	.line {
		display: flex;
		flex-wrap: wrap;
		justify-content: space-between;
		gap: 8px;
	}
	section {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 12px;
	}
	h2,
	h3,
	p {
		margin: 0;
	}
	h3 {
		font: var(--text-ui-label);
	}
	button {
		cursor: pointer;
		justify-self: start;
	}
</style>
