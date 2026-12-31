<script lang="ts">
	import { at_motet_pilot_rosterconsent as api } from '@motet/lexicons';
	import { procedure, XrpcError } from '#lib/api.js';
	import { activeReader } from '#lib/inbox/resource.svelte.js';
	import { isString } from '#lib/text.js';
	import { nextTid } from '#lib/tid.js';

	let {
		actor,
		world,
		disabled = false,
		archived = false,
		retry = $bindable()
	}: {
		actor: string;
		world: string;
		disabled?: boolean;
		archived?: boolean;
		retry?: api.RosterConsentInput;
	} = $props();

	const id = $props.id();
	const active = activeReader(() => actor, clear);
	const visit = $derived({ actor, world, disabled, archived });
	let check = $state<HTMLButtonElement>();
	let request = $state.raw<AbortController>();
	let choice = $state.raw<api.RosterConsentOutput>();
	let issue = $state('');
	let checked = $state(false);

	function clear() {
		request?.abort();
		request = undefined;
		choice = undefined;
		checked = false;
		issue = '';
	}

	$effect.pre(() => {
		if (active() && !visit.disabled) return clear;
	});

	function tid(value: string) {
		return isString(value) && /^[234567abcdefghij][2-7a-z]{12}$/.test(value);
	}

	function matches(input: api.RosterConsentInput, reply: api.RosterConsentOutput) {
		if (
			reply.actor !== input.actor ||
			reply.world !== input.world ||
			Object.keys(reply).length !== 5 ||
			!tid(reply.rosterRevision) ||
			(reply.consented !== true && reply.consented !== false)
		)
			return false;

		if (input.action === 'status')
			return (reply.revision === 'none' && !reply.consented) || tid(reply.revision);

		return (
			reply.consented === (input.action === 'accept') &&
			input.rosterRevision === reply.rosterRevision &&
			tid(reply.revision) &&
			(input.revision === 'none' ||
				(input.revision !== undefined && input.revision < reply.revision))
		);
	}

	function change() {
		if (!checked) return;

		if (retry) return void send(retry);

		if (!choice) return;
		const { actor, world, revision, rosterRevision, consented } = choice;
		void send({
			actor,
			world,
			action: consented ? 'revoke' : 'accept',
			revision,
			rosterRevision,
			op: nextTid()
		});
	}

	async function send(input: api.RosterConsentInput) {
		if (request || disabled || !active() || document.hidden) return;

		if (input.actor !== actor || input.world !== world || (archived && input.action === 'accept'))
			return;

		const started = visit;
		request = new AbortController();
		const { signal } = request;
		const current = () => !signal.aborted && started === visit && active() && !document.hidden;
		choice = undefined;
		issue = '';

		// The action disappears while saving. Keep keyboard focus on a non-writing control.
		if (input.op) {
			retry = input;
			check?.focus();
		}

		try {
			const reply = await procedure<api.RosterConsentInput, api.RosterConsentOutput>(
				api.RosterConsentNsid,
				input,
				AbortSignal.any([signal, AbortSignal.timeout(60_000)]),
				actor
			);

			if (!current()) return;

			if (!matches(input, reply)) throw new Error('Unconfirmed choice');

			// Checking after a lost response must not issue a second operation against the same revisions.
			if (
				retry &&
				(retry.actor !== reply.actor ||
					retry.world !== reply.world ||
					retry.revision !== reply.revision ||
					retry.rosterRevision !== reply.rosterRevision)
			)
				retry = undefined;
			checked = true;
			choice = reply;
		} catch (error) {
			if (!current()) return;

			// A failed status check settles nothing. Keep the operation, but require
			// a successful check of both revisions before offering it again.
			if (!input.op) checked = false;
			const code = error instanceof XrpcError ? error.error : '';

			if (error instanceof XrpcError && (error.status === 401 || code === 'AuthRequired')) {
				window.dispatchEvent(new Event('motet:stale-account'));
			} else if (code === 'OAuthSessionRequired') {
				issue = 'Sign in again to update permissions for roster sharing.';
			} else if (code === 'Conflict' || code === 'InvalidRequest') {
				issue = 'Membership or your choice may have changed. Check roster sharing again.';
			} else if (error instanceof XrpcError && [403, 404, 501].includes(error.status)) {
				issue = 'Roster sharing isn’t available for this account and World.';
			} else if (input.op) {
				issue = 'We couldn’t confirm your choice. Check roster sharing or retry the same choice.';

				return;
			} else issue = 'We couldn’t check roster sharing. Try again later.';

			if (input.op) retry = undefined;
		} finally {
			if (!signal.aborted) request = undefined;
		}
	}
</script>

{#if active()}
	<section aria-label="Roster sharing" aria-busy={!!request}>
		<button
			bind:this={check}
			type="button"
			class="m-button m-button--variant_outline"
			{disabled}
			aria-disabled={disabled || !!request}
			onclick={() => send({ actor, world, action: 'status' })}>Check roster sharing</button
		>
		{#if issue}<p role="alert">{issue}</p>{/if}
		{#if request}
			<p role="status">Checking roster sharing…</p>
		{:else if choice || (retry && checked)}
			<div {id}>
				<p>
					If you allow sharing and the owner makes this World members-only, you’ll stay a member.
					All current and future members will see your account ID (DID) on the roster.
				</p>
				<p>
					You can keep playing publicly without this permission. You can withdraw permission until
					the owner starts the change. Anyone can still download earlier public posts.
				</p>
			</div>
			{#if choice}
				<p role="status">
					{choice.consented
						? 'You’ve allowed roster sharing.'
						: 'You haven’t allowed roster sharing.'}
				</p>
			{/if}
			{#if !archived || choice?.consented || retry?.action === 'revoke'}
				<button
					type="button"
					class="m-button m-button--variant_outline"
					aria-describedby={id}
					onclick={change}
				>
					{#if retry}
						{retry.action === 'accept'
							? 'Retry allowing roster sharing'
							: 'Retry withdrawing permission'}
					{:else}
						{choice?.consented ? 'Withdraw permission' : 'Allow roster sharing'}
					{/if}
				</button>
			{:else}
				<p>You can allow sharing when this World reopens.</p>
			{/if}
		{/if}
	</section>
{/if}

<style>
	section,
	div {
		display: grid;
		gap: 12px;
		justify-items: start;
		max-width: 62ch;
		overflow-wrap: anywhere;
	}
	button {
		max-width: 100%;
		height: auto;
		min-height: 44px;
		white-space: normal;
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
</style>
