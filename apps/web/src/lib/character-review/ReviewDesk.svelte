<script lang="ts">
	import { flushSync, onDestroy, onMount } from 'svelte';
	import { XrpcError } from '#lib/api.js';
	import { subscribeAccounts } from '#lib/components/accounts.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import { guardProse } from '#lib/member-play/leave.js';
	import {
		inspect,
		labels,
		review,
		sameVersion,
		type Entry,
		type Pin,
		type Preview,
		type Result,
		type ReviewRequest
	} from './api.js';
	import ReviewQueue from './ReviewQueue.svelte';

	let {
		actor,
		world,
		members,
		card,
		pending = $bindable(),
		onDenied
	}: {
		actor: string;
		world: string;
		members: boolean;
		card?: Pin;
		pending?: ReviewRequest;
		onDenied?: (status: number, code: string) => void;
	} = $props();

	const scope = $derived(
		JSON.stringify([actor, world, members, card?.author, card?.id, card?.revision, card?.cid])
	);

	const list = $derived({ actor, world, membersOnly: members, action: 'list' });
	let requests = new AbortController();
	let busy = $state(false);
	let issue = $state('');
	let renew = $state(false);
	let result = $state.raw<Result>();
	let preview = $state.raw<Preview>();

	const current = $derived(
		result?.entries.find((entry) => entry.author === actor && entry.id === card?.id)
	);

	const retry = $derived(
		pending?.actor === actor &&
			pending.world === world &&
			pending.membersOnly === members &&
			(!card || (pending.id === card.id && pending.author === actor))
			? pending
			: undefined
	);

	// The members-only sheet has its own leave guard, including while suspended.
	export const canLeave = guardProse(() => !!retry && !(members && card));

	export function isBusy() {
		return busy;
	}

	function clear() {
		requests.abort();
		requests = new AbortController();
		busy = false;
		issue = '';
		renew = false;
		result = undefined;
		preview = undefined;
	}

	$effect(() => {
		// Route components may be reused for a different card or account.
		void scope;
		clear();
	});

	onDestroy(() => requests.abort());

	onMount(() => {
		const events = new AbortController();
		const conceal = () => flushSync(clear);

		for (const event of [
			'motet:changing-account',
			'motet:stale-account',
			'motet:leaving-account',
			'pagehide'
		])
			window.addEventListener(event, conceal, { signal: events.signal });

		const unsubscribe = subscribeAccounts(([active]) => {
			if (active?.did !== actor) conceal();
		});

		return () => {
			events.abort();
			unsubscribe();
		};
	});

	function denied(status: number, code: string) {
		renew = code === 'OAuthSessionRequired';
		issue = renew
			? 'Update your permissions to check approval.'
			: 'Couldn’t confirm your access to character approvals.';
		onDenied?.(status, code);

		if (status === 401 || code === 'AuthRequired')
			window.dispatchEvent(new Event('motet:stale-account'));
	}

	async function send(input: ReviewRequest, selected?: Entry) {
		if (busy || document.hidden) return;
		const { signal } = requests;
		const original = scope;
		const previous = result;
		const resending = !!retry;
		const writing = input.action !== 'list';

		if (writing) pending = input;
		busy = true;
		renew = false;
		issue = '';
		preview = undefined;
		result = undefined;

		try {
			const sheet =
				selected && previous
					? await inspect(
							previous,
							selected,
							AbortSignal.any([signal, AbortSignal.timeout(50_000)])
						)
					: undefined;

			if (signal.aborted || original !== scope || document.hidden) return;
			// Inspecting a sheet can take time. Recheck the reviewer and the
			// selected request after that read, before revealing any text.
			const fresh = await review(input, signal);

			if (signal.aborted || original !== scope || document.hidden) return;

			if (writing) pending = undefined;

			if (!card && !fresh.reviewer) {
				denied(403, 'Forbidden');

				return;
			}

			result = fresh;

			if (selected) {
				if (
					fresh.version === previous?.version &&
					fresh.entries.some((e) => sameVersion(e, selected) && e.status === selected.status)
				)
					preview = { entry: selected, sheet };
				else issue = 'The requests changed. Choose a character again.';
			}
		} catch (error) {
			if (signal.aborted || original !== scope) return;
			const fault = error instanceof XrpcError ? error : undefined;
			const status = fault?.status ?? 0;
			const code = fault?.error ?? '';

			if (
				[401, 403, 404].includes(status) ||
				['AuthRequired', 'Forbidden', 'NotFound', 'OAuthSessionRequired'].includes(code)
			) {
				if (!resending) pending = undefined;
				denied(status, code);
			} else if (writing && !resending && (code === 'Conflict' || code === 'InvalidRequest')) {
				pending = undefined;
				issue = 'The sheet or review changed. Refresh before deciding again.';
			} else
				issue = writing
					? 'Couldn’t confirm the change. It may already be saved.'
					: 'Couldn’t check approvals. Try again.';
		} finally {
			if (!signal.aborted) busy = false;
		}
	}

	function change(action: string, entry?: Pin) {
		if (!result || busy || retry || (result.archived && action !== 'withdraw')) return;

		if (
			action === 'disable' &&
			!window.confirm(
				'Turn off approval and clear all requests and decisions? Existing casts stay as they are.'
			)
		)
			return;

		if (
			action === 'withdraw' &&
			!window.confirm('Remove this request and any decision? Existing casts stay as they are.')
		)
			return;

		const target = entry && {
			author: entry.author,
			id: entry.id,
			cid: entry.cid,
			revision: entry.revision
		};

		void send({ ...list, ...target, action, version: result.version, op: crypto.randomUUID() });
	}
</script>

<svelte:document
	onvisibilitychange={() => {
		if (document.hidden) flushSync(clear);
	}}
/>

<div class="approval" aria-busy={busy}>
	{#if busy}
		<p role="status">Checking approval…</p>
	{:else if retry && result}
		{@const attempt = retry}
		<p role="status">
			A change is unconfirmed. Retry it exactly or check the current status instead.
		</p>
		<div class="actions">
			<button type="button" class="m-button m-button--variant_outline" onclick={() => send(attempt)}
				>Retry same change</button
			>
			<button
				type="button"
				class="m-button m-button--variant_text"
				onclick={() => {
					pending = undefined;
					void send(list);
				}}>Check status instead</button
			>
		</div>
	{:else if result}
		{@const state = result}
		<strong>{result.enabled ? 'Approval required for new assignments' : 'Approval is off'}</strong>
		<p class="m-field__help">
			Approval covers one version of a character. Existing casts don’t change. {members
				? 'Sheets stay visible to World members.'
				: 'Public cards stay public.'}
		</p>
		{#if result.archived}<p>This World is archived.</p>{/if}
		{#if card}
			{#if state.enabled}
				{@const exact = current && sameVersion(current, card)}
				<p role="status">
					{current
						? `${labels.get(current.status)}${exact ? '' : ' · Previous version'}`
						: 'Not submitted'}
				</p>
				<div class="actions">
					{#if !state.archived && (!exact || current?.status === 'declined')}
						<p class="m-field__help">
							Ask the World owner and character reviewers to review this version{current
								? ' instead of the previous submission'
								: ''}.
						</p>
						<button
							class="m-button m-button--variant_filled"
							type="button"
							onclick={() => change('request', card)}>Request approval</button
						>
					{/if}
					{#if current}
						{#if exact && !state.archived && current.status === 'approved'}
							<button
								class="m-button m-button--variant_outline"
								type="button"
								onclick={() => change('retire', current)}>Retire character</button
							>
						{/if}
						<button
							class="m-button m-button--variant_text"
							type="button"
							onclick={() => change('withdraw', current)}>Withdraw request</button
						>
					{/if}
				</div>
			{/if}
		{:else}
			<ReviewQueue result={state} {preview} {change} open={(entry) => send(list, entry)} />
		{/if}
		<button
			class="m-button m-button--size_sm m-button--variant_text"
			type="button"
			onclick={() => send(list)}>Refresh approvals</button
		>
	{:else}
		<button class="m-button m-button--variant_outline" type="button" onclick={() => send(list)}>
			<span class="m-icon" aria-hidden="true">fact_check</span>{card
				? 'Check character approval'
				: 'Review characters'}
		</button>
	{/if}
	{#if issue}<p role="alert">{issue}</p>{/if}
	{#if renew}<RenewSession {actor} />{/if}
</div>

<style>
	.approval {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 10px;
		justify-items: start;
		width: 100%;
		overflow-wrap: anywhere;
		margin-block: 12px;
	}
	.actions {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
		align-items: center;
	}
	p {
		margin: 0;
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
</style>
