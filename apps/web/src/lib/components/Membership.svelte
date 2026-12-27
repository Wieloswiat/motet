<script lang="ts">
	import { at_motet_pilot_membership as membership } from '@motet/lexicons';
	import { flushSync, untrack } from 'svelte';
	import { clearOnLeave } from '#lib/moderation/api.js';
	import { procedure, XrpcError } from '#lib/api.js';
	import AccountPicker from './AccountPicker.svelte';
	import RenewSession from './RenewSession.svelte';
	import { playerLabels } from './players.js';
	import Reviewers from '#lib/world-management/Reviewers.svelte';

	let {
		world,
		actor,
		onstatus,
		privatePortal = false,
		archived = false,
		disabled = false
	}: {
		world: string;
		actor: string;
		onstatus?: (status: string, membersOnly?: boolean, archived?: boolean) => void;
		privatePortal?: boolean;
		archived?: boolean;
		disabled?: boolean;
	} = $props();

	type Change =
		| { action: 'invite'; member: string }
		| { action: 'accept' | 'decline' | 'leave'; revision: string }
		| { action: 'remove' | 'cancel'; member: string; revision: string };

	let result = $state.raw<membership.MembershipOutput | null>(null);
	let retry = $state.raw<membership.MembershipInput | null>(null);
	let target = $state('');
	let input = $state('');
	let labels = $state.raw<Map<string, string>>(new Map());
	let removing = $state('');
	let busy = $state(false);
	const locked = $derived(busy || disabled);

	// A live read supersedes an old archive notice, not one that arrives during the request.
	const pageStatus = $derived({ archived });
	let checkedPage = $state.raw<typeof pageStatus>();

	const intakeClosed = $derived(
		(pageStatus.archived && checkedPage !== pageStatus) || result?.archived === true
	);

	let issue = $state('');
	let renew = $state(false);
	let closed = $state(false);
	let left = $state(false);
	let leaveDialog = $state<HTMLDialogElement>();
	const id = $props.id();
	let visit: { actor: string; world: string; privatePortal: boolean } | undefined;
	let access = $state<'hidden' | 'waiting' | 'unverified' | 'ready'>('hidden');
	let request: AbortController | undefined;

	const unconfirmed =
		'We couldn’t confirm the change. Retry the same request or refresh membership.';

	const session = clearOnLeave(() => {
		closed = true;
		retry = null;
		suspend();

		if (!privatePortal) onstatus?.('');
	});

	$effect(() => {
		labels = new Map();

		if (result?.status !== 'owner' || !result.invitations || !result.members) return;
		const dids = [...result.invitations, ...result.members].map(({ member }) => member);
		const controller = new AbortController();
		void playerLabels(actor, dids, controller.signal).then((entries) => {
			if (!controller.signal.aborted) labels = entries;
		});

		return () => controller.abort();
	});

	$effect.pre(() => {
		if (visit?.actor === actor && visit.world === world && visit.privatePortal === privatePortal)
			return;
		visit = { actor, world, privatePortal };
		retry = null;
		untrack(suspend);

		if (!privatePortal || !document.hidden) access = 'waiting';
	});

	// A failed check can close the parent's scene editor. Wait until setup ends.
	$effect(() => {
		if (closed) return;

		if (privatePortal && disabled && busy) {
			suspend();
			access = 'waiting';
		}

		if (access === 'waiting' && !disabled) untrack(() => void refresh());
	});

	function suspend() {
		request?.abort();
		access = 'hidden';
		busy = false;
		result = null;
		clearTarget();
		removing = '';
		leaveDialog?.close();
		issue = '';
		renew = false;
	}

	function visibilityChanged() {
		if (!privatePortal || closed) return;

		if (document.hidden) flushSync(suspend);
		else if (access === 'hidden') access = 'waiting';
	}

	export function isBusy(): boolean {
		return busy;
	}

	function refresh() {
		return send({ world, actor, action: 'status' });
	}

	function change(input: Change) {
		if (intakeClosed && (input.action === 'invite' || input.action === 'accept')) return;

		return send({ world, actor, ...input, op: crypto.randomUUID() });
	}

	async function send(input: membership.MembershipInput): Promise<void> {
		if (locked || session.aborted || (privatePortal && document.hidden)) return;

		if (input.actor !== actor || input.world !== world || (input.op && access !== 'ready')) return;
		const pageAtStart = pageStatus;
		const started = visit;
		request = new AbortController();
		const signal = AbortSignal.any([session, request.signal]);

		const current = () =>
			!signal.aborted && started === visit && (!privatePortal || (!disabled && !document.hidden));

		// Hiding a tab may interrupt a write after it commits. Only an explicit
		// refresh, not the status check on return, abandons the original request.
		if (input.op) retry = input;
		else if (access === 'ready') retry = null;
		else access = 'unverified';

		busy = true;
		renew = false;
		issue = '';
		removing = '';

		try {
			const reply = await procedure<membership.MembershipInput, membership.MembershipOutput>(
				membership.MembershipNsid,
				input,
				signal,
				input.actor
			);

			if (!current()) return;
			access = 'ready';
			checkedPage = pageAtStart;
			left = retry?.action === 'leave' && reply.status === 'outside';

			if (input.op || left) retry = null;

			if (retry) issue = unconfirmed;
			result = retry ? null : reply;
			onstatus?.(reply.status, reply.membersOnly, reply.archived);

			if (input.action === 'invite' || reply.status !== 'owner') clearTarget();
		} catch (error) {
			if (!current()) return;

			if (input.op) retry = null;

			// A failed refresh or conflict must not leave the previous roster actionable.
			result = null;
			clearTarget();
			onstatus?.('');
			const code = error instanceof XrpcError ? error.error : '';

			if (code === 'OAuthSessionRequired') {
				renew = true;
			} else if (code === 'AuthRequired') {
				issue = 'Reload this page to check which account is signed in.';
			} else if (code === 'Conflict') {
				issue =
					input.action === 'invite'
						? 'Refresh membership and check for a free seat. Pending invitations reserve seats.'
						: 'Membership may have changed. Refresh before trying again.';
			} else if (code === 'InvalidRequest') {
				issue = 'Check the DID and refresh membership.';
			} else if (code === 'Forbidden' && input.action === 'invite') {
				issue =
					'We couldn’t invite this player. For members-only play, choose an active Motet account.';
			} else if (code === 'Forbidden') {
				issue = 'This account doesn’t have permission to do that in this World.';
			} else if (code === 'NotFound') {
				issue = 'We couldn’t find membership for this World. Check the World ID.';
			} else if (input.action === 'status') {
				issue = 'We couldn’t check membership. Try again later.';
			} else {
				issue = unconfirmed;
				retry = input;
			}
		} finally {
			if (!signal.aborted) busy = false;
		}
	}

	function clearTarget() {
		input = '';
		target = '';
	}

	function invite(event: SubmitEvent): void {
		event.preventDefault();
		const member = target.trim();

		if (!member.startsWith('did:') || member === actor || member === world) {
			issue = 'Choose another player.';

			return;
		}

		void change({ action: 'invite', member });
	}
</script>

<svelte:document onvisibilitychange={visibilityChanged} />
<svelte:window
	onpageshow={(event) => {
		if (event.persisted) location.reload();
	}}
/>

{#snippet player(member: string)}
	<span>
		{#if labels.has(member)}<strong>@{labels.get(member)}</strong>{/if}
		<bdi class="m-field__help">{member}</bdi>
	</span>
{/snippet}

{#if !closed && (!privatePortal || access === 'unverified' || access === 'ready')}
	<section class="membership" aria-label="World membership" aria-busy={busy}>
		{#if result?.status === 'owner' && result.invitations && result.members}
			{#if !intakeClosed}
				<form method="post" onsubmit={invite}>
					<AccountPicker
						{actor}
						label="Player handle or DID"
						bind:input
						bind:did={target}
						disabled={locked}
					/>
					<button
						class="m-button m-button--variant_filled"
						type="submit"
						disabled={locked || !target}>Invite player</button
					>
				</form>
			{/if}
			<h3>Pending invitations · {result.invitations.length}</h3>
			{#if result.invitations.length}
				<ul>
					{#each result.invitations as { member, revision } (member)}
						<li>
							{@render player(member)}
							<button
								class="m-button m-button--variant_text m-button--size_sm"
								type="button"
								disabled={locked}
								onclick={() => change({ action: 'cancel', member, revision })}
								>Cancel invitation</button
							>
						</li>
					{/each}
				</ul>
			{/if}
			<h3>Players · {result.members.length}</h3>
			{#if result.members.length}
				<ul>
					{#each result.members as { member, revision } (member)}
						<li>
							{@render player(member)}
							{#if removing === member}
								<p>Remove this player from the World? Their posts will remain.</p>
								<button
									class="m-button m-button--variant_outline m-button--size_sm"
									type="button"
									disabled={locked}
									onclick={() => change({ action: 'remove', member, revision })}
									>Confirm removal</button
								>
								<button
									class="m-button m-button--variant_text m-button--size_sm"
									type="button"
									disabled={locked}
									onclick={() => (removing = '')}>Keep member</button
								>
							{:else}
								<button
									class="m-button m-button--variant_text m-button--size_sm"
									type="button"
									disabled={locked}
									onclick={() => (removing = member)}>Remove member</button
								>
							{/if}
						</li>
					{/each}
				</ul>
			{/if}
			{#if result.membersOnly === false && result.members.length}
				{#key result}
					<Reviewers
						{actor}
						{world}
						archived={intakeClosed}
						members={result.members}
						{labels}
						disabled={locked}
					/>
				{/key}
			{/if}
		{:else if result?.status === 'invited' && result.revision}
			{@const revision = result.revision}
			{#if intakeClosed}<p>This World is archived. You can join when it reopens.</p>
			{:else}<p>The owner invited you to join this World.</p>{/if}
			<div class="choices">
				{#if !intakeClosed}<button
						class="m-button m-button--variant_filled"
						type="button"
						disabled={locked}
						onclick={() => change({ action: 'accept', revision })}>Accept invitation</button
					>{/if}
				<button
					class="m-button m-button--variant_text"
					type="button"
					disabled={locked}
					onclick={() => change({ action: 'decline', revision })}>Decline invitation</button
				>
			</div>
		{:else if result?.status === 'member'}
			<p role="status">You’re a member of this World.</p>
			{#if result.revision}
				{@const revision = result.revision}
				<div class="choices">
					<button
						class="m-button m-button--variant_text m-button--tone_danger"
						type="button"
						disabled={locked}
						onclick={() => leaveDialog?.showModal()}>Leave World</button
					>
				</div>
				<dialog
					class="m-dialog__root"
					bind:this={leaveDialog}
					aria-labelledby="{id}-leave"
					aria-describedby="{id}-consequences"
				>
					<h2 class="m-dialog__title" id="{id}-leave">Leave this World?</h2>
					<p class="m-dialog__body" id="{id}-consequences">
						Your posts will remain. You’ll lose member access until you rejoin.
						{#if !result.membersOnly}You’ll also lose any private character draft from your
							application.{/if}
					</p>
					<div class="m-dialog__actions">
						<button
							class="m-button m-button--variant_text"
							type="button"
							onclick={() => leaveDialog?.close()}>Stay in World</button
						>
						<button
							class="m-button m-button--variant_filled m-button--tone_danger"
							type="button"
							disabled={locked}
							onclick={() => {
								leaveDialog?.close();
								void change({ action: 'leave', revision });
							}}>Confirm leaving</button
						>
					</div>
				</dialog>
			{/if}
		{:else if result?.status === 'outside'}
			<p role="status">
				{left ? 'You left this World.' : 'No invitation is pending for this account.'}
			</p>
		{:else if result}
			<p role="alert">We couldn’t confirm membership.</p>
		{/if}
		{#if busy}<p role="status">Checking membership…</p>{/if}
		{#if renew}
			<p role="status">Motet needs permission from your account provider to check membership.</p>
		{/if}
		{#if issue}<p role="alert">{issue}</p>{/if}
		<div class="choices">
			{#if renew}<RenewSession {actor} {disabled} />{/if}
			{#if retry && !busy && access === 'ready'}
				{@const pending = retry}
				<button
					class="m-button m-button--variant_outline"
					type="button"
					disabled={locked}
					onclick={() => send(pending)}>Retry change</button
				>
			{/if}
			<button
				class="m-button m-button--variant_text m-button--size_sm"
				type="button"
				onclick={refresh}
				disabled={locked}
			>
				<span class="m-icon" aria-hidden="true">refresh</span>Refresh membership
			</button>
		</div>
		{#if !privatePortal || result}
			<details class="identity">
				<summary>World and player IDs</summary>
				<p>World DID: <strong>{world}</strong></p>
				<p>Your player DID: <strong>{actor}</strong></p>
			</details>
		{/if}
	</section>
{/if}

<style>
	dialog {
		margin: auto;
	}
	dialog p {
		margin-top: 8px;
	}
	.membership {
		display: grid;
		width: 100%;
		min-width: 0;
		gap: 12px;
		overflow-wrap: anywhere;
	}
	.identity,
	li {
		font: 14px/1.6 var(--font-ui);
	}
	.identity {
		color: var(--ink-muted);
	}
	.identity strong {
		color: var(--ink);
		user-select: all;
	}
	h3 {
		margin-top: 8px;
		font: 600 16px/24px var(--font-ui);
	}
	ul {
		border-top: 1px solid var(--line);
	}
	li,
	.choices {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px;
	}
	form {
		display: grid;
		gap: 8px;
		min-width: 0;
	}
	form > button {
		justify-self: start;
	}
	summary {
		cursor: pointer;
	}
	li bdi {
		display: block;
	}
	li {
		padding-block: 8px;
		border-bottom: 1px solid var(--line);
	}
	li > span {
		flex: 1 1 18rem;
	}
	li p {
		width: 100%;
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
</style>
