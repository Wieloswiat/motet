<script lang="ts">
	import { onMount } from 'svelte';
	import { at_motet_pilot_worldmoderation as api } from '@motet/lexicons';
	import { procedure, XrpcError } from '#lib/api.js';
	import { playerLabels } from '#lib/components/players.js';
	import RenewSession from '#lib/components/RenewSession.svelte';

	type Entry = api.WorldModerationOutput['members'][number];

	let {
		scope,
		owner,
		archived,
		pending = $bindable(),
		onDenied
	}: {
		scope: { actor: string; world: string; membersOnly: boolean };
		owner: boolean;
		archived: boolean;
		pending?: api.WorldModerationInput;
		onDenied: (http: number, code: string) => void;
	} = $props();

	let status = $state.raw<api.WorldModerationOutput>();
	let busy = $state(false);
	let renew = $state(false);
	let issue = $state('');
	let notice = $state('');
	let selected = $state.raw<Entry>();
	let labels = $state.raw<Map<string, string>>();
	let controller = new AbortController();
	const locked = $derived(archived || status?.archived);

	export function isBusy() {
		return busy;
	}

	// The GM desk unmounts this panel on hide, switch or duty loss. Only the
	// exact unconfirmed request can survive a pause, not the list or selection.
	onMount(() => {
		refresh();

		return () => controller.abort();
	});

	function refresh() {
		void send({ ...scope, action: 'status' });
	}

	function change({ member, revision, suspended }: Entry) {
		if (pending) return;
		void send({
			...scope,
			action: suspended ? 'reinstate' : 'suspend',
			member,
			revision,
			op: crypto.randomUUID()
		});
	}

	function matches(input: api.WorldModerationInput | api.WorldModerationOutput) {
		return (
			input.actor === scope.actor &&
			input.world === scope.world &&
			input.membersOnly === scope.membersOnly
		);
	}

	async function send(input: api.WorldModerationInput) {
		if (busy || document.hidden || !matches(input)) return;

		if (input.op) {
			if (locked || !status?.members.some(({ member }) => member === input.member)) return;
			pending = input;
		}

		controller.abort();
		controller = new AbortController();
		const { signal } = controller;
		busy = true;
		renew = false;
		status = undefined;
		selected = undefined;
		labels = undefined;
		issue = '';
		notice = '';

		try {
			const result = await procedure<api.WorldModerationInput, api.WorldModerationOutput>(
				api.WorldModerationNsid,
				input,
				AbortSignal.any([signal, AbortSignal.timeout(45_000)]),
				scope.actor
			);

			if (signal.aborted || document.hidden) return;

			if (!matches(result) || result.owner !== owner || !Array.isArray(result.members)) {
				onDenied(403, 'Forbidden');

				return;
			}

			status = result;

			if (pending) {
				const current = result.members.find(({ member }) => member === pending?.member);

				if (!current || !matches(pending)) {
					pending = undefined;
					issue = 'This player is no longer available to moderate.';
				} else if (input.op) {
					pending = undefined;
					notice =
						current.suspended !== (input.action === 'suspend')
							? 'The status changed again. Showing the current list.'
							: current.suspended
								? 'Play suspended.'
								: 'Play reinstated.';
				} else if (locked) {
					pending = undefined;
					issue = 'The World is archived. Check the current status below.';
				}
			}

			void playerLabels(
				scope.actor,
				result.members.map(({ member }) => member),
				signal
			).then((hints) => {
				if (!signal.aborted) labels = hints;
			});
		} catch (error) {
			if (signal.aborted) return;
			const code = error instanceof XrpcError ? error.error : '';

			if (code === 'OAuthSessionRequired') renew = true;
			else if (error instanceof XrpcError && [401, 403, 404].includes(error.status))
				onDenied(error.status, code);
			else if (input.op && (code === 'Conflict' || code === 'InvalidRequest')) {
				pending = undefined;
				issue = 'Membership or play status may have changed. Check again before deciding.';
			} else
				issue = pending
					? 'Couldn’t confirm the change. Check the current status before retrying.'
					: 'Couldn’t check play status.';
		} finally {
			if (!signal.aborted) busy = false;
		}
	}
</script>

<section aria-label="World moderation" aria-busy={busy}>
	<h3>World moderation</h3>
	<p class="m-field__help">
		Suspension stops new posts, edits, rolls and turns here, even if the player leaves and rejoins.
		They can still read. Existing posts and separate duties stay in place.
		{#if !scope.membersOnly}Players can still publish outside this World.{/if}
	</p>
	{#if issue}<p role="alert">{issue}</p>{/if}
	{#if notice}<p role="status">{notice}</p>{/if}
	{#if busy}
		<p role="status">Checking play status…</p>
	{:else if renew}
		<p>Update your permissions to moderate this World.</p>
		<RenewSession actor={scope.actor} />
	{:else}
		{#if status}
			{#if locked}<p>Archived · Play status is read-only.</p>{/if}
			{#if pending}
				{@const retry = pending}
				{@const current = status.members.find(({ member }) => member === retry.member)}
				{#if current}
					<p role="alert">The change may already be saved. Check before retrying.</p>
					<bdi>{current.member}</bdi>
					<p>Requested: {retry.action === 'suspend' ? 'Suspend play' : 'Reinstate play'}</p>
					<p>Current status: {current.suspended ? 'Suspended' : 'Not suspended'}</p>
					<div class="actions">
						<button
							class="m-button m-button--variant_filled"
							type="button"
							onclick={() => send(retry)}>Retry same change</button
						>
						<button
							class="m-button m-button--variant_text"
							type="button"
							onclick={() => (pending = undefined)}>Keep current list</button
						>
					</div>
				{/if}
			{:else}
				{#each status.members as player (player.member)}
					{@const action = player.suspended ? 'Reinstate play' : 'Suspend play'}
					<div class="row">
						<div class="player">
							{#if labels?.has(player.member)}<strong>@{labels.get(player.member)}</strong>{/if}
							<bdi>{player.member}</bdi>
							<p class="m-field__help">{player.suspended ? 'Suspended' : 'Not suspended'}</p>
						</div>
						{#if !locked}
							{#if selected === player}
								<p>{action} in this World for <bdi>{player.member}</bdi>?</p>
								<div class="actions">
									<button
										class="m-button m-button--variant_filled"
										type="button"
										onclick={() => change(player)}
										>{player.suspended ? 'Confirm reinstatement' : 'Confirm suspension'}</button
									>
									<button
										class="m-button m-button--variant_text"
										type="button"
										onclick={() => (selected = undefined)}>Cancel</button
									>
								</div>
							{:else}
								<button
									class="m-button m-button--variant_outline"
									type="button"
									onclick={() => (selected = player)}>{action}</button
								>
							{/if}
						{/if}
					</div>
				{:else}
					<p>No players available to moderate.</p>
				{/each}
			{/if}
		{/if}
		<button class="m-button m-button--variant_text" type="button" onclick={refresh}
			>Check play status</button
		>
	{/if}
</section>

<style>
	section {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 14px;
	}
	section > button {
		justify-self: start;
	}
	.row,
	.actions {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 10px;
	}
	.row {
		padding-bottom: 12px;
		border-bottom: 1px solid var(--line);
	}
	.player {
		min-width: 0;
		flex: 1 1 17rem;
	}
	.player strong {
		display: block;
	}
	p {
		margin: 0;
	}
</style>
