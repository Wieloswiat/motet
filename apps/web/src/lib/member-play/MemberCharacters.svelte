<script lang="ts">
	import { flushSync, onDestroy, tick } from 'svelte';
	import { XrpcError } from '#lib/api.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import { accountLabel, type Account } from '#lib/components/accounts.js';
	import CardFields from '../../routes/characters/CardFields.svelte';
	import SheetBody from '../../routes/characters/SheetBody.svelte';
	import {
		changed,
		checkText,
		filled,
		publicSheet,
		validDraftSheet,
		type Sheet
	} from '../../routes/characters/card.js';
	import CharacterList from './CharacterList.svelte';
	import { memberCharacters, type Character, type CharacterRequest } from './characters.js';
	import { guardProse } from './leave.js';

	let {
		player,
		world,
		onback
	}: {
		player: Account;
		world: string;
		onback: () => void;
	} = $props();

	const actor = $derived(player.did);
	let requests = new AbortController();
	let paused = $state(false);
	let renew = $state(false);
	let conflict = $state(false);
	let start = $state<string>();
	let reopen = $state<string>();
	let heading = $state<HTMLHeadingElement>();
	let card = $state.raw<Character>();
	let owner = $state(false);
	let archived = $state(false);
	let editing = $state(false);
	let removing = $state(false);
	let name = $state('');
	let summary = $state('');
	let sheet = $state<Sheet>({});
	let busy = $state(false);
	let retry = $state.raw<CharacterRequest>();
	let issue = $state('');
	let notice = $state('');
	const locked = $derived(busy || !!retry);

	export const canLeave = guardProse(
		() =>
			!!retry ||
			(editing &&
				(name !== (card?.name ?? '') ||
					summary !== (card?.summary ?? '') ||
					(card ? changed(sheet, card.sheet) : filled(sheet))))
	);

	export function isBusy() {
		return busy;
	}

	onDestroy(() => requests.abort());

	function reset(current?: Character) {
		card = current;
		archived = false;
		reopen = undefined;
		paused = false;
		renew = false;
		conflict = false;
		editing = false;
		removing = false;
		name = '';
		summary = '';
		sheet = {};
		retry = undefined;
		issue = '';
		notice = '';
		void tick().then(() => heading?.focus());
	}

	function edit(fields?: Sheet['fields']) {
		reset(card);
		editing = true;
		name = card?.name ?? '';
		summary = card?.summary ?? '';
		// An existing sheet keeps its own template when the World changes.
		sheet = fields ? { fields, answers: [] } : publicSheet(card?.sheet ?? {});
	}

	// Keep the writer's work in this component only. A matching browser account
	// alone is not enough to restore it: recheck private World membership too.
	export function suspend(): boolean {
		requests.abort();
		requests = new AbortController();
		busy = false;
		paused = true;
		issue = '';
		notice = '';

		if (!editing) {
			reopen = card?.id ?? reopen;
			card = undefined;
			removing = false;
		}

		return editing || !!retry;
	}

	function resume() {
		if (!paused || busy || document.hidden) return;

		if (editing || retry) void send({ action: 'list', world, actor });
		else if (reopen) void send({ action: 'get', world, actor, id: reopen });
		else reset();
	}

	async function send(input: CharacterRequest) {
		const { signal } = requests;

		if (busy || signal.aborted || document.hidden) return;

		if (input.action === 'get') reopen = input.id;
		const writing = input.action !== 'get' && input.action !== 'list';
		const resending = !!retry;

		// Hiding the tab can abort the wait after the World commits a change.
		if (writing) retry = input;
		busy = true;
		renew = false;
		issue = '';
		notice = '';

		try {
			const result = await memberCharacters(input, signal);

			if (signal.aborted) return;

			if (input.action === 'list') {
				archived = result.archived === true;
				paused = false;

				if (retry)
					issue = 'This change may already be saved. Retry it here or check the character list.';
				else if (conflict)
					issue = 'The sheet or World changed. Copy your edits before returning to the list.';
				else if (archived) issue = 'This World is archived. Copy your edits before leaving.';

				return;
			}

			if (input.action === 'delete') {
				if (result.entries.length) throw new Error('Unconfirmed deletion');
				reset();
				notice = 'Character removed.';

				return;
			}

			const [entry] = result.entries;

			if (
				result.entries.length !== 1 ||
				(input.id && entry.id !== input.id) ||
				(entry.sheet && !validDraftSheet(entry.sheet)) ||
				(writing && entry.author !== actor)
			)
				throw new Error('Unconfirmed sheet');

			// A replay returns the current version, not necessarily what was written.
			if (
				writing &&
				(entry.name !== input.name ||
					(entry.summary ?? '') !== summary ||
					changed(sheet, entry.sheet))
			) {
				conflict = true;
				retry = undefined;
				issue =
					'The saved sheet differs from this draft. Copy your edits before returning to the list.';

				return;
			}

			reset(entry);
			owner = result.owner === true;
			archived = result.archived === true;

			if (input.action !== 'get') notice = 'Character saved.';
		} catch (error) {
			if (signal.aborted) return;
			const fault = error instanceof XrpcError ? error : null;
			const code = fault?.error ?? '';
			const stale = fault?.status === 401 || code === 'AuthRequired';

			if (
				stale ||
				fault?.status === 403 ||
				fault?.status === 404 ||
				['Forbidden', 'NotFound', 'OAuthSessionRequired'].includes(code)
			) {
				suspend();

				if (stale) window.dispatchEvent(new Event('motet:stale-account'));
				renew = code === 'OAuthSessionRequired';
				issue = 'Character access could not be confirmed.';
			} else if (!writing) {
				issue = 'Couldn’t load characters. Check your World access and try again.';
			} else if (code === 'Conflict' && !resending) {
				retry = undefined;
				conflict = true;
				issue = editing
					? 'The sheet or World changed. Copy your edits before returning to the list.'
					: 'The sheet changed. Reopen it from the list.';
			} else if (code === 'InvalidRequest' && !resending) {
				retry = undefined;
				issue = 'Check the character details before saving.';
			} else {
				issue = 'We couldn’t confirm this change. Retry it here or check the character list.';
			}
		} finally {
			if (!signal.aborted) busy = false;
		}
	}

	function save(event: SubmitEvent) {
		event.preventDefault();

		if (locked || !editing || paused || archived || conflict) return;
		issue = checkText(name.trim(), summary, sheet);

		if (issue) return;
		void send({
			world,
			actor,
			action: card ? 'update' : 'create',
			id: card?.id,
			revision: card?.revision,
			op: crypto.randomUUID(),
			name: name.trim(),
			summary: summary || undefined,
			sheet: changed(sheet) ? publicSheet(sheet) : undefined
		});
	}
</script>

<svelte:document
	onvisibilitychange={() => {
		if (document.hidden) flushSync(suspend);
	}}
/>

<section aria-labelledby="member-characters" aria-busy={busy}>
	<button
		type="button"
		class="m-button m-button--variant_text"
		disabled={busy}
		onclick={() => {
			if (!canLeave()) return;
			if (editing || card || retry || reopen) reset();
			else onback();
		}}
	>
		<span class="m-icon" aria-hidden="true">arrow_back</span>{editing || card || retry || reopen
			? 'Back to characters'
			: 'Back to World'}
	</button>
	<h2 id="member-characters" bind:this={heading} tabindex="-1">
		{editing ? (card ? 'Edit character' : 'New character') : 'Characters'}
	</h2>
	<p class="m-meta">
		<span class="m-icon" aria-hidden="true">lock</span>Only members of this World can see these
		sheets.
	</p>
	{#if notice}<p role="status">{notice}</p>{/if}
	{#if paused}
		<button
			class="m-button m-button--variant_outline"
			type="button"
			disabled={busy}
			onclick={resume}>Check character access</button
		>
		{#if renew}<RenewSession {actor} disabled={busy} />{/if}
	{:else if editing}
		<form method="post" autocomplete="off" onsubmit={save}>
			<CardFields membersOnly bind:name bind:summary bind:sheet {player} {locked} />
			<div class="actions">
				<button
					class="m-button m-button--variant_filled"
					type="submit"
					disabled={locked || conflict || archived}>Save character</button
				>
				<button
					class="m-button m-button--variant_text"
					type="button"
					disabled={busy}
					onclick={() => {
						// A membership check does not revalidate the original sheet.
						if (canLeave()) reset();
					}}>Cancel</button
				>
			</div>
		</form>
	{:else if card}
		{@const current = card}
		<div class="sheet">
			<SheetBody
				membersOnly
				card={{ name: card.name, summary: card.summary, sheet: card.sheet }}
				player={actor === card.author ? accountLabel(player) : card.author}
				author={card.author}
			/>
		</div>
		{#if archived}
			<p>This World is archived.</p>
		{:else if conflict}
			<button
				type="button"
				class="m-button m-button--variant_outline"
				disabled={busy}
				onclick={() => send({ world, actor, action: 'get', id: current.id })}
				>Reload character</button
			>
		{:else if removing}
			<p>Remove <bdi>{card.name}</bdi> from this World? Existing scenes keep the name and posts.</p>
			<div class="actions">
				<button
					type="button"
					class="m-button m-button--variant_outline m-button--tone_danger"
					disabled={locked}
					onclick={() =>
						send({
							world,
							actor,
							action: 'delete',
							id: current.id,
							revision: current.revision,
							op: crypto.randomUUID()
						})}>Confirm removal</button
				>
				<button
					type="button"
					class="m-button m-button--variant_text"
					disabled={locked}
					onclick={() => reset(current)}>Keep character</button
				>
			</div>
		{:else}
			<div class="actions">
				{#if card.author === actor}
					<button
						type="button"
						class="m-button m-button--variant_filled"
						disabled={locked}
						onclick={() => edit()}>Edit character</button
					>
				{/if}
				{#if card.author === actor || owner}
					<button
						type="button"
						class="m-button m-button--variant_text m-button--tone_danger"
						disabled={locked}
						onclick={() => (removing = true)}>Remove character</button
					>
				{/if}
			</div>
		{/if}
	{:else if busy || retry}
		{#if busy}<p role="status">Checking sheet…</p>{/if}
	{:else}
		<CharacterList
			{actor}
			{world}
			disabled={busy}
			{start}
			oncreate={edit}
			onselect={({ id, cursor }) => {
				start = cursor;
				void send({ world, actor, action: 'get', id });
			}}
		/>
	{/if}
	{#if issue}<p role="alert">{issue}</p>{/if}
	{#if retry && !paused}
		{@const request = retry}
		<button
			class="m-button m-button--variant_outline"
			type="button"
			disabled={busy}
			onclick={() => send(request)}>Retry same change</button
		>
	{/if}
</section>

<style>
	section,
	form {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 16px;
		width: 100%;
	}
	section > button {
		justify-self: start;
	}
	h2 {
		font: 600 20px/28px var(--font-ui);
	}
	.sheet {
		min-width: 0;
	}
	.actions {
		display: flex;
		gap: 8px;
		flex-wrap: wrap;
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
</style>
