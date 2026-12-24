<script module lang="ts">
	import { at_motet_pilot_applications as api } from '@motet/lexicons';

	export type Action = Pick<
		api.ApplicationsInput,
		'action' | 'version' | 'revision' | 'member' | 'answers' | 'note' | 'cursor'
	>;
</script>

<script lang="ts">
	import { resolve } from '$app/paths';
	import { flushSync } from 'svelte';
	import { procedure, XrpcError } from '#lib/api.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import Application from './Application.svelte';
	import ApplicationReview from './ApplicationReview.svelte';

	let { world, actor, player }: { world: string; actor: string; player?: string } = $props();
	let result = $state.raw<api.ApplicationsOutput>();
	let retry = $state.raw<api.ApplicationsInput>();
	let busy = $state(false);
	let issue = $state('');
	let decision = $state('');
	let conflict = $state(false);
	let renew = $state(false);
	let stale = $state(false);
	let pending: AbortController;
	let review = $state<{ canLeave: () => boolean }>();

	export function canLeave(): boolean {
		return review?.canLeave() ?? true;
	}

	function clear() {
		pending.abort();
		result = undefined;
		retry = undefined;
		busy = false;
		decision = '';
	}

	function lock() {
		flushSync(() => {
			stale = true;
			issue = 'Reload to check the signed-in account.';
		});
	}

	$effect(() => {
		if (stale) return;
		const action = player === undefined ? 'list' : 'status';
		pending = new AbortController();
		const { signal } = pending;
		window.addEventListener('motet:stale-account', lock, { signal });
		window.addEventListener('motet:leaving-account', lock, { signal });
		void request({ actor, world, action }, signal);

		return clear;
	});

	function send(input: Action) {
		if (busy || pending.signal.aborted) return;

		const op =
			input.action === 'list' || input.action === 'status' ? undefined : crypto.randomUUID();

		void request({ ...input, actor, world, op }, pending.signal);
	}

	async function request(input: api.ApplicationsInput, signal: AbortSignal) {
		busy = true;
		issue = '';
		decision = '';
		conflict = false;
		renew = false;
		retry = undefined;

		try {
			const reply = await procedure<api.ApplicationsInput, api.ApplicationsOutput>(
				api.ApplicationsNsid,
				input,
				signal
			);

			if (signal.aborted) return;

			if (
				reply.world !== input.world ||
				(player !== undefined && reply.applications.some((app) => app.member !== input.actor))
			) {
				result = undefined;
				issue = 'We couldn’t verify these applications.';

				return;
			}

			if (input.member) {
				result = undefined;
				// A retried decision can return a newer application or no application at all.
				const current = reply.applications.find((app) => app.member === input.member);

				if (input.action === 'accept' && current?.status === 'accepted')
					decision = 'Player admitted.';
				else if (input.action === 'decline' && current?.status === 'declined')
					decision = 'Application declined.';
				else if (input.action === 'revise' && current?.status === 'revise')
					decision = 'Changes requested.';
				else decision = 'The application changed. Refresh applications to see the latest decision.';
			} else result = reply;
		} catch (error) {
			if (signal.aborted) return;
			const code = error instanceof XrpcError ? error.error : '';

			if (code === 'Conflict') {
				conflict = true;
				issue = 'The World, invitation or application changed. Refresh before trying again.';
			} else if (code === 'InvalidRequest') {
				issue = 'Check your answers and try again.';
			} else if (error instanceof XrpcError && [401, 403, 404].includes(error.status)) {
				result = undefined;
				renew = code === 'OAuthSessionRequired';

				if (!renew)
					issue =
						'This account can’t access these applications. Check that you’re signed in with the right account.';
			} else if (input.op) {
				issue = 'We couldn’t confirm the change. Retry the same request or refresh to check.';
				retry = input;
			} else {
				result = undefined;
				issue = 'We couldn’t load applications. Please try again.';
			}
		} finally {
			if (!signal.aborted) busy = false;
		}
	}
</script>

<svelte:window
	onpagehide={lock}
	onpageshow={(event) => {
		if (event.persisted) location.reload();
	}}
/>

<section aria-label={player === undefined ? 'Applications' : 'Your application'} aria-busy={busy}>
	{#if player === undefined}<h2>Applications</h2>{/if}
	{#if result}
		{#key result}
			<fieldset disabled={busy || !!retry || conflict}>
				{#if player === undefined}
					<ApplicationReview bind:this={review} {result} {send} />
				{:else}
					<Application {result} {player} {actor} {send} />
				{/if}
			</fieldset>
		{/key}
	{/if}
	{#if decision}<p role="status">{decision}</p>{/if}
	{#if busy}<p role="status">Checking applications…</p>{/if}
	{#if issue}<p role="alert">{issue}</p>{/if}
	{#if stale}
		<div>
			<button
				class="m-button m-button--variant_outline"
				type="button"
				onclick={() => location.reload()}>Reload</button
			>
		</div>
	{:else if renew}
		<p>Update permissions to check applications.</p>
		<RenewSession {actor} />
	{:else if !result || conflict || retry}
		<div>
			{#if retry}
				{@const input = retry}
				<button
					class="m-button m-button--variant_outline"
					type="button"
					disabled={busy}
					onclick={() => request(input, pending.signal)}>Retry change</button
				>
			{/if}
			{#if conflict && player !== undefined}<a
					class="m-button m-button--variant_text"
					href={resolve('/w/[world]/members', { world: encodeURIComponent(world) })}
					>Check invitations</a
				>{/if}
			<button
				class="m-button m-button--variant_text"
				type="button"
				disabled={busy}
				onclick={() => {
					if (!result || window.confirm('Refresh and discard any unsent changes?'))
						send({ action: player === undefined ? 'list' : 'status' });
				}}><span class="m-icon" aria-hidden="true">refresh</span>Refresh applications</button
			>
		</div>
	{/if}
</section>

<style>
	section,
	fieldset {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 22px;
		min-width: 0;
		overflow-wrap: anywhere;
	}
	h2 {
		font: var(--display-weight) calc(26px * var(--display-adjust, 1))/1.15 var(--font-display);
	}
	div {
		display: flex;
		gap: 8px;
		align-items: center;
		flex-wrap: wrap;
	}
</style>
