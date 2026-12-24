<script lang="ts">
	import { onMount } from 'svelte';
	import type { at_motet_pilot_moderationsafety as api } from '@motet/lexicons';
	import { XrpcError } from '#lib/api.js';
	import LocalChoice from '#lib/components/LocalChoice.svelte';
	import { byteLength } from '#lib/text.js';
	import { clearOnLeave, filters, type Filters } from './api.js';
	import { safetyUpdates } from './reading.js';

	let {
		actor,
		subject,
		deferRefresh = false
	}: { actor: string; subject?: string; deferRefresh?: boolean } = $props();

	const id = $props.id();
	let saved = $state.raw<Filters>();
	let busy = $state(false);
	let issue = $state('');
	let status = $state('');
	let draft = $state('');
	let input = $state<HTMLInputElement>();
	let changed = false;
	const word = $derived(draft.trim());

	const duplicate = $derived(
		saved?.words.some((value) => value.toLowerCase() === word.toLowerCase())
	);

	const long = $derived(byteLength(word) > 128);

	const signal = clearOnLeave(() => {
		saved = undefined;
		draft = '';
		issue = 'Reload to check your account.';
		status = '';
	});

	const categories = [
		['muted', 'Muted', 'volume_off', 'unmute', 'Unmute'],
		['blocked', 'Blocked', 'block', 'unblock', 'Unblock']
	] as const;

	type Edit = Pick<
		api.ModerationSafetyInput,
		'action' | 'subject' | 'words' | 'content' | 'spoilers'
	>;

	function refreshReaders() {
		window.dispatchEvent(new Event('motet:safety-changed'));
	}

	onMount(() => {
		void update({ action: 'get' });

		return () => {
			// Do not unmount the post or its open report dialog in the middle of a block.
			if (changed && deferRefresh) refreshReaders();
		};
	});

	async function update(edit: Edit) {
		if (busy || signal.aborted || (!saved && edit.action !== 'get')) return;
		busy = true;
		issue = '';
		status = '';

		try {
			const next = await filters({ ...edit, actor, revision: saved?.revision }, signal);

			if (signal.aborted) return;
			saved = next;

			if (edit.action !== 'get') status = 'Safety settings updated.';
		} catch (error) {
			if (signal.aborted) return;
			saved = undefined;

			if (error instanceof XrpcError && error.error === 'Conflict')
				issue = 'Your safety settings changed elsewhere. Reload them before trying again.';
			else if (edit.action === 'get')
				issue = 'Couldn’t load your safety settings. Check your account.';
			else issue = 'Couldn’t confirm the change. Reload your settings to check.';
		} finally {
			busy = false;

			// A lost response doesn't mean the change failed.
			if (edit.action !== 'get') {
				changed = true;
				safetyUpdates().postMessage('changed');

				if (!deferRefresh || signal.aborted) refreshReaders();
			}
		}
	}

	async function save(change: Pick<Edit, 'words' | 'content' | 'spoilers'>) {
		if (!saved || busy) return;
		const { words, content, spoilers } = saved;
		await update({ action: 'save', words, content, spoilers, ...change });
	}

	async function add(event: SubmitEvent) {
		event.preventDefault();

		if (!saved || busy || !word || long || duplicate || saved.words.length >= 100) return;
		await save({ words: [...saved.words, word] });

		if (saved?.words.includes(word)) draft = '';
		input?.focus();
	}
</script>

{#if saved}
	{@const current = saved}
	<fieldset class="filters" disabled={busy}>
		<legend class="m-visually-hidden">Safety settings</legend>
		{#if !subject}
			<section aria-labelledby="{id}-labels">
				<h3 id="{id}-labels">Labelled content</h3>
				<p>
					Choose how to read public posts labelled by their authors. Spoilers never open
					automatically.
				</p>
				<div class="choices">
					<LocalChoice
						label="Content warnings"
						value={saved.content}
						options={[
							['show', 'Show'],
							['warn', 'Warn'],
							['hide', 'Hide']
						]}
						choose={(content) => save({ content })}
					/>
					<LocalChoice
						label="Spoilers"
						value={saved.spoilers}
						options={[
							['warn', 'Warn'],
							['hide', 'Hide']
						]}
						choose={(spoilers) => save({ spoilers })}
					/>
				</div>
				<div class="row">
					<span>Posts labelled hidden</span><span class="m-meta"
						><span class="m-icon m-icon--sm" aria-hidden="true">lock</span>Always hidden</span
					>
				</div>
				<form onsubmit={add} class="m-field__root">
					<label class="m-field__label" for={id}>Muted words</label>
					<div class="m-tags__root">
						{#each saved.words as term (term)}
							<span class="m-tags__tag"
								><bdi>{term}</bdi><button
									class="m-tags__remove"
									type="button"
									aria-label="Remove {term}"
									onclick={() => save({ words: current.words.filter((value) => value !== term) })}
									><span class="m-icon" aria-hidden="true">close</span></button
								></span
							>
						{/each}
						<input
							{id}
							class="m-tags__control"
							placeholder="Add a word"
							bind:this={input}
							bind:value={draft}
							aria-describedby="{id}-help"
							autocomplete="off"
							spellcheck="false"
							maxlength="128"
						/>
						<button
							class="m-button m-button--variant_tonal m-button--size_sm"
							type="submit"
							disabled={!word || long || duplicate || saved.words.length >= 100}>Add</button
						>
					</div>
					<div id="{id}-help" class="m-field__help">
						{#if long}Use up to 128 bytes per word.{:else if duplicate}Already muted.{:else if saved.words.length >= 100}Remove
							a word to add another.{:else}Posts containing this text fold behind a warning. Matches
							ignore case.{/if}
					</div>
				</form>
			</section>
		{/if}
		<section aria-labelledby="{id}-accounts">
			<h3 id="{id}-accounts">{subject ? 'Mute or block' : 'Blocked and muted accounts'}</h3>
			<p>
				Mute folds a player’s posts. Block hides them. Neither prevents them reading public posts or
				changes World membership.
			</p>
			{#if subject}
				{@const muted = saved.muted.includes(subject)}
				{@const blocked = saved.blocked.includes(subject)}
				<div class="buttons">
					<button
						type="button"
						class="m-button m-button--variant_outline"
						disabled={!muted && saved.muted.length >= 500}
						onclick={() => update({ action: muted ? 'unmute' : 'mute', subject })}
						><span class="m-icon" aria-hidden="true">volume_off</span>{muted
							? 'Unmute'
							: 'Mute'}</button
					>
					<button
						type="button"
						class="m-button m-button--variant_outline"
						disabled={!blocked && saved.blocked.length >= 500}
						onclick={() => update({ action: blocked ? 'unblock' : 'block', subject })}
						><span class="m-icon" aria-hidden="true">block</span>{blocked
							? 'Unblock'
							: 'Block'}</button
					>
				</div>
				{#if saved.muted.length >= 500 || saved.blocked.length >= 500}<p>
						You can mute and block up to 500 accounts each.
					</p>{/if}
			{:else}
				{#each categories as [key, label, icon, action, undo] (key)}
					{#each saved[key] as did (did)}
						<div class="row">
							<bdi>{did}</bdi>
							<span class="m-meta"
								><span class="m-icon m-icon--sm" aria-hidden="true">{icon}</span>{label}</span
							>
							<button
								class="m-button m-button--variant_outline m-button--size_sm"
								type="button"
								aria-label="{undo} {did}"
								onclick={() => update({ action, subject: did })}>{undo}</button
							>
						</div>
					{/each}
				{/each}
				{#if !saved.muted.length && !saved.blocked.length}<p>No accounts blocked or muted.</p>{/if}
			{/if}
		</section>
	</fieldset>
{/if}
{#if issue}
	<p role="alert">{issue}</p>
	{#if !signal.aborted}<button
			class="m-button m-button--variant_text m-button--size_sm"
			type="button"
			disabled={busy}
			onclick={() => update({ action: 'get' })}>Reload safety settings</button
		>{/if}
{/if}
{#if busy || status}<p role="status">{busy ? 'Checking safety settings…' : status}</p>{/if}

<style>
	.filters {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 28px;
		min-width: 0;
		padding: 0;
		border: 0;
		margin: 0;
		overflow-wrap: anywhere;
	}
	h3 {
		margin: 0;
		font: 600 16px/22px var(--font-ui);
	}
	p,
	.m-meta {
		font: 400 14px/20px var(--font-ui);
		color: var(--ink-muted);
		margin: 6px 0;
	}
	.row,
	.choices,
	.buttons {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 12px;
	}
	.choices {
		margin: 16px 0;
		gap: 16px 28px;
	}
	.row {
		padding-block: 12px;
		border-top: 1px solid var(--line);
	}
	.row :first-child {
		margin-inline-end: auto;
	}
	.buttons {
		margin-top: 12px;
	}
	.m-tags__tag {
		max-width: 100%;
		height: auto;
		white-space: normal;
		overflow-wrap: anywhere;
	}
	.m-tags__control {
		min-width: 8ch;
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
</style>
