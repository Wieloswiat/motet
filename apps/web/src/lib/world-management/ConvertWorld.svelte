<script lang="ts">
	import { resolve } from '$app/paths';
	import { at_motet_pilot_convertworld as api } from '@motet/lexicons';
	import { untrack } from 'svelte';
	import { procedure, XrpcError } from '#lib/api.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import { activeReader } from '#lib/inbox/resource.svelte.js';
	import { isString } from '#lib/text.js';
	import { nextTid } from '#lib/tid.js';

	// Without verified public settings the owner may only resume an existing change.
	let {
		actor,
		world,
		current
	}: {
		actor: string;
		world: string;
		current?: { name: string; revision: string };
	} = $props();

	const scope = untrack(() => ({ actor, world }));
	const sameScope = $derived(scope.actor === actor && scope.world === world);
	let request = $state.raw<AbortController>();
	let result = $state.raw<api.ConvertWorldOutput>();
	let pending = $state.raw<api.ConvertWorldInput>();
	let acknowledged = $state(false);
	let issue = $state('');
	let unavailable = $state(false);
	let renew = $state(false);
	const active = activeReader(() => actor, leave);

	export function isBusy() {
		return !!request || !!pending;
	}

	function conceal() {
		request?.abort();
		request = undefined;
		result = undefined;
		acknowledged = false;
		issue = '';
		renew = false;
		unavailable = false;
	}

	function leave() {
		conceal();
		pending = undefined;
	}

	function matches(reply: api.ConvertWorldOutput, input: api.ConvertWorldInput) {
		if (reply.actor !== actor || reply.world !== world) return false;

		if (reply.phase === 'public') {
			return (
				input.action === 'status' &&
				reply.op === undefined &&
				pending?.action !== 'resume' &&
				isString(reply.revision) &&
				/^[A-Za-z0-9_-]{43}$/.test(reply.revision)
			);
		}

		return (
			['closing', 'checking', 'membersOnly'].includes(reply.phase) &&
			reply.revision === undefined &&
			isString(reply.op) &&
			/^[234567abcdefghij][2-7a-z]{12}$/.test(reply.op) &&
			(!pending || pending.op === reply.op)
		);
	}

	function start() {
		if (
			!acknowledged ||
			!current ||
			result?.phase !== 'public' ||
			current.revision !== result.revision
		)
			return;

		if (pending && (pending.action !== 'convert' || pending.revision !== current.revision)) return;
		void send(
			pending ?? {
				...scope,
				action: 'convert',
				revision: current.revision,
				op: nextTid(),
				acknowledge: true
			}
		);
	}

	function resume() {
		if (result?.phase !== 'checking' && result?.phase !== 'closing') return;

		if (pending?.action === 'resume') void send(pending);
	}

	async function send(input: api.ConvertWorldInput) {
		if (request || !sameScope || document.hidden || !active()) return;

		// A lost reply can follow an irreversible change. Check status before offering any retry.
		if (input.action !== 'status') pending = input;
		conceal();
		request = new AbortController();
		const { signal } = request;
		const valid = () => !signal.aborted && sameScope && !document.hidden && active();

		try {
			const reply = await procedure<api.ConvertWorldInput, api.ConvertWorldOutput>(
				api.ConvertWorldNsid,
				input,
				AbortSignal.any([signal, AbortSignal.timeout(60_000)]),
				actor
			);

			if (!valid()) return;

			if (!matches(reply, input)) throw new Error('Unconfirmed change');

			if (reply.phase !== 'public') pending = { ...scope, action: 'resume', op: reply.op };
			result = reply;
		} catch (error) {
			if (!valid()) return;
			const code = error instanceof XrpcError ? error.error : '';

			if (error instanceof XrpcError && (error.status === 401 || code === 'AuthRequired')) {
				window.dispatchEvent(new Event('motet:stale-account'));
			} else if (code === 'OAuthSessionRequired') renew = true;
			else if (error instanceof XrpcError && [403, 404, 501].includes(error.status)) {
				unavailable = true;
				issue =
					code === 'Forbidden'
						? 'Only the owner of an eligible World can make this change. Check your account and access.'
						: 'Making this World members-only isn’t available here.';
			} else if (code === 'Conflict' && current && !pending) {
				issue =
					'Not ready yet. Check roster sharing and pending requests, then try again. Recent posts may still be publishing.';
			} else
				issue = pending
					? 'We couldn’t confirm the change. Check its status before continuing.'
					: 'We couldn’t verify eligibility. Try again later.';
		} finally {
			if (!signal.aborted) request = undefined;
		}
	}

	$effect.pre(() => {
		if (sameScope && active()) return conceal;
	});
</script>

{#snippet blockers()}
	<p>
		Each member must have an active Motet player account and agree to share the roster. They can
		check or withdraw permission under Members until the change starts.
	</p>
	<p>
		Resolve unanswered invitations and pending applications first. Players must finish or discard
		any character drafts saved from applications.
	</p>
{/snippet}

{#if sameScope && active()}
	<div class="conversion" aria-busy={!!request} data-sveltekit-preload-data="false">
		{#if issue}<p role="alert">{issue}</p>{/if}
		{#if request}
			<p role="status">Checking the World…</p>
		{:else if renew}
			<p>Update permissions to check whether you can make this World members-only.</p>
			<RenewSession {actor} />
		{:else if unavailable}
			{#if pending}<p>We couldn’t confirm the change. Return to Manage later to check.</p>{/if}
		{:else if !result}
			{#if pending}
				{#if !issue}<p>Your change may already be underway. Check before continuing.</p>{/if}
			{:else if current}
				<p>
					Make <bdi>{current.name}</bdi> members-only permanently. Checking eligibility won’t change the
					World.
				</p>
				{@render blockers()}
			{:else}
				<p>Already making this World members-only? The owner can check its status here.</p>
			{/if}
			<button
				class="m-button m-button--variant_outline"
				type="button"
				onclick={() => send({ ...scope, action: 'status' })}
			>
				{pending || !current ? 'Check status' : 'Check eligibility'}
			</button>
		{:else if result.phase === 'membersOnly'}
			<p role="status">This World is now members-only. Open it from your list of Worlds.</p>
			<a class="m-button m-button--variant_filled" href={resolve('/play/continue')}
				>Continue to private play</a
			>
		{:else if result.phase === 'closing' || result.phase === 'checking'}
			<p role="status">
				{result.phase === 'closing'
					? 'Motet is closing public play. Old scenes may still be public while earlier posts finish publishing.'
					: 'Motet is checking the old scenes and posts. Private play isn’t ready yet.'}
			</p>
			<p>Continue the same change to finish. If it’s not ready, return here later.</p>
			<button class="m-button m-button--variant_filled" type="button" onclick={resume}
				>Continue change</button
			>
		{:else if !current || current.revision !== result.revision}
			<p role="alert">Reload the latest public settings before making a change.</p>
			<button
				class="m-button m-button--variant_outline"
				type="button"
				onclick={() => location.reload()}>Reload page</button
			>
		{:else}
			<p>
				<strong>Make <bdi>{current.name}</bdi> members-only for good?</strong> Unlike archiving, you can’t
				undo this change.
			</p>
			<p>
				Motet will hide old scenes and posts from nonmembers. Members keep a read-only history of
				admitted posts. Scenes may stay public while earlier posts finish publishing.
			</p>
			<p>
				Current and future members can see everyone’s account ID (DID), including yours. Only
				current members carry over. New players must accept an invitation to join.
			</p>
			<p>
				Co-GM duties, application reviewer roles, Away status, character approvals and session RSVPs
				reset.
			</p>
			{@render blockers()}
			<p>Start new private scenes. Old casts, posting permissions and drafts won’t carry over.</p>
			<p>
				The old profile and settings stay public. Future changes use separate members-only settings.
			</p>
			<p class="warning">
				Anyone can still download records you and your players have already made public from ATProto
				endpoints, including those Motet operates. Copies cannot be recalled. Public posts already
				sent may still appear.
			</p>
			<label class="m-checkbox__root">
				<input
					class="m-checkbox__control"
					type="checkbox"
					autocomplete="off"
					bind:checked={acknowledged}
				/>
				<span class="m-checkbox__text"
					><span class="m-checkbox__label"
						>I understand this is permanent, members will see my account ID and public records
						remain downloadable.</span
					></span
				>
			</label>
			<button
				class="m-button m-button--variant_filled m-button--tone_danger"
				type="button"
				disabled={!acknowledged}
				onclick={start}
				>{pending ? 'Retry the same change' : 'Make permanently members-only'}</button
			>
		{/if}
	</div>
{/if}

<style>
	.conversion {
		display: grid;
		justify-items: start;
		gap: 16px;
		max-width: 64ch;
		overflow-wrap: anywhere;
	}
	button,
	a {
		max-width: 100%;
		height: auto;
		min-height: 44px;
		white-space: normal;
	}
	p {
		margin: 0;
	}
	.warning {
		border-inline-start: 3px solid var(--danger-ink);
		padding-inline-start: 12px;
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
</style>
