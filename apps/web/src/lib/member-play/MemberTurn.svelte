<script lang="ts">
	import { flushSync, untrack } from 'svelte';
	import { at_motet_pilot_memberturn as api } from '@motet/lexicons';
	import { procedure, XrpcError } from '#lib/api.js';
	import { playerDid, playerLabels } from '#lib/components/players.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import { clearOnLeave } from '#lib/moderation/api.js';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import { isString } from '#lib/text.js';
	import { nextTid } from '#lib/tid.js';
	import { isOpaqueMemberId } from './api.js';

	let {
		actor,
		id,
		archived = false,
		disabled = false,
		onDenied,
		onArchive
	}: {
		actor: string;
		id: string;
		archived?: boolean;
		disabled?: boolean;
		onDenied?: () => void;
		onArchive?: () => void;
	} = $props();

	const prefs = localPreferences();
	const viewer = untrack(() => actor);
	let turn = $state.raw<api.MemberTurnOutput>();
	let retry = $state.raw<api.MemberTurnInput>();
	let target = $state('');
	let issue = $state('');
	let renew = $state(false);
	let busy = $state(false);
	let handles = $state.raw<Map<string, string>>();
	let controller: AbortController | undefined;
	const readOnly = $derived(archived || turn?.archived === true);
	const session = clearOnLeave(clear);

	export function isBusy() {
		return busy;
	}

	function clear() {
		controller?.abort();
		turn = undefined;
		retry = undefined;
		handles = undefined;
		target = '';
		issue = '';
		renew = false;
		busy = false;
	}

	$effect(() => {
		if (actor !== viewer || !playerDid(actor) || !isOpaqueMemberId(id)) return;
		const input = { actor, id, action: 'status' };
		untrack(() => void request(input));

		return clear;
	});

	function change(action: 'pass' | 'assign') {
		if (!turn || turn.id !== id || actor !== viewer || disabled || busy || readOnly) return;

		if (action === 'pass' && (!turn.canPass || turn.current !== actor)) return;

		if (action === 'assign' && (!turn.canAssign || !turn.eligible?.includes(target))) return;

		void request({
			actor,
			id,
			action,
			swapRecord: turn.sceneCid,
			revision: turn.revision,
			op: nextTid(),
			target: action === 'assign' ? target : undefined
		});
	}

	function validPlayer(did: string) {
		return isString(did) && playerDid(did);
	}

	function matches(reply: api.MemberTurnOutput) {
		const { current, dueAt, eligible, days, revision, sceneCid, canAssign, canPass } = reply;

		if (
			reply.id !== id ||
			!isString(sceneCid) ||
			!sceneCid ||
			!isString(revision) ||
			!revision ||
			revision.length > 512 ||
			canPass !== (!reply.archived && current === actor) ||
			canAssign !== (eligible !== undefined) ||
			(reply.archived && canAssign) ||
			(reply.archived !== undefined && reply.archived !== true && reply.archived !== false)
		)
			return false;

		if (days === undefined) return !canAssign && current === undefined && dueAt === undefined;

		if (![3, 7, 14].includes(days)) return false;

		if (
			eligible !== undefined &&
			(!Array.isArray(eligible) ||
				eligible.length > 100 ||
				new Set(eligible).size !== eligible.length ||
				!eligible.every(validPlayer) ||
				(current === undefined ? eligible.length !== 0 : !eligible.includes(current)))
		)
			return false;

		return current === undefined
			? dueAt === undefined
			: validPlayer(current) && isString(dueAt) && Number.isFinite(Date.parse(dueAt));
	}

	async function request(input: api.MemberTurnInput) {
		if (busy || session.aborted || document.hidden || input.actor !== actor || input.id !== id)
			return;

		if (input.op && (disabled || readOnly)) return;
		clear();
		busy = true;
		controller = new AbortController();
		const { signal } = controller;

		const active = () =>
			!signal.aborted && !document.hidden && input.actor === actor && input.id === id;

		try {
			const reply = await procedure<api.MemberTurnInput, api.MemberTurnOutput>(
				api.MemberTurnNsid,
				input,
				AbortSignal.any([signal, AbortSignal.timeout(20_000)]),
				actor
			);

			if (!active()) return;

			if (!matches(reply)) {
				issue = 'Couldn’t verify this turn.';

				return;
			}

			if (reply.archived) onArchive?.();

			if (!reply.days) return;
			turn = reply;
			const dids = reply.eligible ?? (reply.current ? [reply.current] : []);
			void playerLabels(
				actor,
				dids.filter((did) => did !== actor),
				signal
			).then((labels) => {
				if (active()) handles = labels;
			});
		} catch (error) {
			if (!active()) return;

			// A scene refusal can show the writer's draft. An account change must conceal it.
			if (error instanceof XrpcError && (error.status === 401 || error.error === 'AuthRequired')) {
				window.dispatchEvent(new Event('motet:stale-account'));

				return;
			}

			if (error instanceof XrpcError && error.error === 'OAuthSessionRequired') renew = true;
			else if (
				error instanceof XrpcError &&
				error.status === 501 &&
				error.error === 'NotSupported'
			) {
				issue = 'Turns aren’t available here.';
			} else if (
				error instanceof XrpcError &&
				([403, 404].includes(error.status) || error.error === 'ConsentRequired')
			) {
				onDenied?.();
			} else if (error instanceof XrpcError && error.status === 409) {
				issue = 'The turn changed. Refresh before choosing again.';
			} else if (input.op) {
				retry = input;
				issue = 'Couldn’t confirm the turn change.';
			} else issue = 'Couldn’t check the turn.';
		} finally {
			if (!signal.aborted) busy = false;
		}
	}
</script>

<svelte:document
	onvisibilitychange={() => {
		if (document.hidden) flushSync(clear);
	}}
/>

{#if turn || issue || renew || busy}
	<div class="turn" aria-busy={busy}>
		{#if busy}
			<span class="m-field__help" role="status">Checking turn…</span>
		{:else if renew}
			<span class="m-field__help">Update permissions to see turns.</span>
			<RenewSession {actor} {disabled} />
		{:else}
			<div class="row">
				{#if turn}
					<p role="status" class="m-field__help">
						{#if turn.current && turn.dueAt}
							{@const handle = handles?.get(turn.current)}
							{#if !readOnly && turn.current === actor}
								<span class="m-flag m-flag--kind_turn"
									><span class="m-icon m-icon--sm" aria-hidden="true">front_hand</span>Your turn</span
								>
							{:else}
								{readOnly ? 'Last turn' : 'Up next'} ·
								<bdi>{turn.current === actor ? 'You' : handle ? `@${handle}` : turn.current}</bdi>
							{/if}
							·
							<time datetime={turn.dueAt}
								>{readOnly ? '' : 'Due '}{prefs.dateLabel(turn.dueAt)}</time
							>
						{:else}Turns paused{/if}
					</p>
				{/if}
				{#if issue}<p role="alert" class="m-field__help">{issue}</p>{/if}
				{#if !readOnly && turn?.canPass && turn.current === actor}
					<button
						class="m-button m-button--variant_text m-button--size_sm"
						type="button"
						{disabled}
						onclick={() => change('pass')}
						><span class="m-icon" aria-hidden="true">skip_next</span>Pass this turn</button
					>
				{/if}
				{#if retry && !readOnly}
					{@const input = retry}
					<button
						class="m-button m-button--variant_outline m-button--size_sm"
						type="button"
						{disabled}
						onclick={() => request(input)}>Retry turn change</button
					>
				{/if}
				<button
					class="m-icon-button m-icon-button--variant_standard m-icon-button--size_sm"
					type="button"
					aria-label="Refresh turn"
					title="Refresh turn"
					{disabled}
					onclick={() => request({ actor, id, action: 'status' })}
					><span class="m-icon" aria-hidden="true">refresh</span></button
				>
			</div>
			{#if !readOnly && turn?.canAssign && turn.eligible?.length}
				<div class="row">
					<select
						class="m-field__control"
						aria-label="Assign turn to"
						autocomplete="off"
						bind:value={target}
						{disabled}
					>
						<option value="">Choose a player</option>
						{#each turn.eligible as member (member)}
							{@const handle = handles?.get(member)}
							<option value={member}
								>{member === actor ? 'You' : handle ? `@${handle} · ${member}` : member}</option
							>
						{/each}
					</select>
					<button
						class="m-button m-button--variant_outline m-button--size_sm"
						type="button"
						disabled={disabled || !target}
						onclick={() => change('assign')}>Assign turn</button
					>
				</div>
			{/if}
		{/if}
	</div>
{/if}

<style>
	.turn {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 8px;
	}
	.row {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 8px;
	}
	p {
		margin: 0;
		overflow-wrap: anywhere;
	}
	select {
		flex: 1 1 9rem;
		min-width: 0;
		max-width: 100%;
	}
</style>
