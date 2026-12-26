<script lang="ts">
	import { onMount } from 'svelte';
	import { at_motet_pilot_sceneturn as api } from '@motet/lexicons';
	import { procedure, XrpcError } from '#lib/api.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import { isString } from '#lib/text.js';
	import { nextTid } from '#lib/tid.js';

	let {
		actor,
		world,
		scene,
		cid,
		days,
		cast,
		playerName,
		dateLabel,
		archived,
		onarchive,
		disabled
	}: {
		actor: string;
		world: string;
		scene: string;
		cid: string;
		days: number;
		cast: string[];
		playerName: (did: string) => string;
		dateLabel: (date: string) => string;
		archived: boolean;
		onarchive: () => void;
		disabled: boolean;
	} = $props();

	let turn = $state.raw<api.SceneTurnOutput>();
	let retry = $state.raw<api.SceneTurnInput>();
	let busy = $state(false);
	let target = $state('');
	let issue = $state('');
	let renew = $state(false);
	let reload = $state(false);
	let now = $state(Date.now());
	let checkAgain = false;
	const controller = new AbortController();
	const { signal } = controller;

	onMount(() => {
		refresh();

		return () => controller.abort();
	});

	$effect(() => {
		if (archived || !turn?.dueAt) return;
		const timer = window.setInterval(() => (now = Date.now()), 60_000);

		return () => window.clearInterval(timer);
	});

	export function current() {
		return turn?.current;
	}

	// Admission can complete while a turn request is already in flight.
	export function refresh() {
		if (busy) checkAgain = true;
		else void request({ actor, world, scene, action: 'status' });
	}

	function change(action: 'pass' | 'assign') {
		if (!turn || busy || disabled || archived) return;

		if (action === 'pass' && (!turn.canPass || turn.current !== actor)) return;

		if (action === 'assign' && (!turn.canAssign || !turn.eligible?.includes(target))) return;

		void request({
			actor,
			world,
			scene,
			action,
			swapRecord: cid,
			revision: turn.revision,
			op: nextTid(),
			target: action === 'assign' ? target : undefined
		});
	}

	function matches(reply: api.SceneTurnOutput) {
		if (reply.days !== days || !isString(reply.revision) || !reply.revision) return false;

		if (
			reply.eligible !== undefined &&
			(reply.canAssign !== true ||
				!Array.isArray(reply.eligible) ||
				reply.eligible.length > cast.length ||
				new Set(reply.eligible).size !== reply.eligible.length ||
				!reply.eligible.every((did) => cast.includes(did)))
		)
			return false;

		return reply.current === undefined
			? reply.dueAt === undefined
			: cast.includes(reply.current) &&
					isString(reply.dueAt) &&
					Number.isFinite(Date.parse(reply.dueAt));
	}

	async function request(input: api.SceneTurnInput) {
		if (signal.aborted || busy) return;
		busy = true;
		checkAgain = false;
		turn = undefined;
		retry = undefined;
		issue = '';
		target = '';
		renew = false;
		reload = false;

		try {
			const reply = await procedure<api.SceneTurnInput, api.SceneTurnOutput>(
				api.SceneTurnNsid,
				input,
				AbortSignal.any([signal, AbortSignal.timeout(20_000)])
			);

			if (signal.aborted) return;

			// Archive applies to the whole World, but the queue belongs to one cast version.
			const sameScene = reply.world === world && reply.scene === scene;

			if (sameScene && reply.archived === true) onarchive();

			if (sameScene && reply.sceneCid !== cid) {
				reload = true;
				issue = 'The scene changed. Reload to see the new cast.';
			} else if (sameScene && matches(reply)) {
				now = Date.now();
				turn = reply;
			} else issue = 'Couldn’t verify this turn.';
		} catch (error) {
			if (signal.aborted) return;

			if (error instanceof XrpcError && error.status === 409) {
				issue = 'The turn changed. Refresh before choosing again.';
			} else if (error instanceof XrpcError && [401, 403, 404].includes(error.status)) {
				renew = error.error === 'OAuthSessionRequired';

				if (input.op && !renew) issue = 'You can’t change this turn.';
			} else if (input.op) {
				retry = input;
				issue = 'Couldn’t confirm the turn change.';
			} else issue = 'Couldn’t check the turn.';
		} finally {
			busy = false;

			if (checkAgain && !retry && !signal.aborted) refresh();
		}
	}
</script>

{#if turn || issue || renew || busy}
	<div class="turn" aria-busy={busy}>
		{#if busy}
			<span class="m-field__help" role="status">Checking turn…</span>
		{:else if renew}
			<span class="m-field__help">Update permissions to see turns.</span>
			<RenewSession {actor} {disabled} />
		{:else}
			{#if turn}
				<p role="status" class="m-field__help">
					{#if archived && turn.current && turn.dueAt}
						Turn · <bdi>{playerName(turn.current)}</bdi> ·
						<time datetime={turn.dueAt}>{dateLabel(turn.dueAt)}</time>
					{:else if turn.current && turn.dueAt}
						Suggested turn · <time datetime={turn.dueAt}
							>{Date.parse(turn.dueAt) <= now ? 'Overdue' : 'Due'} {dateLabel(turn.dueAt)}</time
						>
					{:else}Turns paused{/if}
				</p>
				{#if !archived && turn.canAssign === true && turn.eligible?.length}
					<div class="assign">
						<select
							class="m-field__control"
							aria-label="Assign turn to"
							bind:value={target}
							{disabled}
						>
							<option value="">Choose a player</option>
							{#each turn.eligible as member (member)}
								<option value={member}>{playerName(member)} · {member}</option>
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
			{#if issue}<p role="alert" class="m-field__help">{issue}</p>{/if}
			<div class="actions">
				{#if !archived && turn?.canPass === true && turn.current === actor}
					<button
						class="m-button m-button--variant_text m-button--size_sm"
						type="button"
						{disabled}
						onclick={() => change('pass')}
						><span class="m-icon" aria-hidden="true">skip_next</span>Pass this turn</button
					>
				{/if}
				{#if retry}
					{@const input = retry}
					<button
						class="m-button m-button--variant_outline m-button--size_sm"
						type="button"
						{disabled}
						onclick={() => request(input)}>Retry turn change</button
					>
				{/if}
				{#if reload}
					<button
						class="m-button m-button--variant_text m-button--size_sm"
						type="button"
						{disabled}
						onclick={() => location.reload()}>Reload scene</button
					>
				{:else}
					<button
						class="m-icon-button m-icon-button--variant_standard m-icon-button--size_sm"
						type="button"
						aria-label="Refresh turn"
						title="Refresh turn"
						onclick={refresh}><span class="m-icon" aria-hidden="true">refresh</span></button
					>
				{/if}
			</div>
		{/if}
	</div>
{/if}

<style>
	.turn {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 8px;
	}
	p {
		overflow-wrap: anywhere;
		margin: 0;
	}
	.assign,
	.actions {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 8px;
	}
	select {
		flex: 1 1 9rem;
		min-width: 0;
		max-width: 100%;
	}
</style>
