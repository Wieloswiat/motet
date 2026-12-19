<script lang="ts">
	import { at_motet_pilot_membership as membership } from '@motet/lexicons';
	import { flushSync, onMount } from 'svelte';
	import { procedure, XrpcError } from '#lib/api.js';

	let { world, actor }: { world: string; actor: string } = $props();

	type Change =
		| { action: 'invite'; member: string }
		| { action: 'accept' | 'decline'; revision: string }
		| { action: 'remove' | 'cancel'; member: string; revision: string };

	let result = $state.raw<membership.MembershipOutput | null>(null);
	let retry = $state.raw<membership.MembershipInput | null>(null);
	let target = $state('');
	let removing = $state('');
	let busy = $state(false);
	let issue = $state('');
	let hidden = $state(false);

	onMount(() => {
		void refresh();
	});

	function hide(): void {
		flushSync(() => {
			hidden = true;
			result = null;
			retry = null;
			target = '';
			removing = '';
		});
	}

	function refresh() {
		return send({ world, actor, action: 'status' });
	}

	function change(input: Change) {
		return send({ world, actor, ...input, op: crypto.randomUUID() });
	}

	async function send(input: membership.MembershipInput): Promise<void> {
		if (busy || hidden) return;

		busy = true;
		issue = '';
		removing = '';
		retry = null;

		try {
			const reply = await procedure<membership.MembershipInput, membership.MembershipOutput>(
				membership.MembershipNsid,
				input
			);

			if (hidden) return;
			result = reply;

			if (input.action === 'invite' || reply.status !== 'owner') target = '';
		} catch (error) {
			if (hidden) return;

			// A failed refresh or conflict must not leave the previous roster actionable.
			result = null;
			const code = error instanceof XrpcError ? error.error : '';

			if (code === 'AuthRequired' || code === 'OAuthSessionRequired') {
				issue = 'Sign in again to check membership.';
			} else if (code === 'Conflict') {
				issue = 'Membership may have changed. Refresh before trying again.';
			} else if (code === 'InvalidRequest') {
				issue = 'Check the DID and refresh membership.';
			} else if (code === 'Forbidden' || code === 'NotFound' || input.action === 'status') {
				issue = 'We couldn’t confirm membership. Check the World DID and your account.';
			} else {
				issue = 'We couldn’t confirm the change. Retry the same request or refresh membership.';
				retry = input;
			}
		} finally {
			busy = false;
		}
	}

	function invite(event: SubmitEvent): void {
		event.preventDefault();
		const member = target.trim();

		if (!member.startsWith('did:') || member === actor || member === world) {
			issue = 'Enter another player’s DID.';

			return;
		}

		void change({ action: 'invite', member });
	}
</script>

<svelte:window
	onpagehide={hide}
	onpageshow={(event) => {
		if (event.persisted) location.reload();
	}}
/>

{#if !hidden}
	<section class="membership" aria-label="World membership" aria-busy={busy}>
		<div class="identity">
			<p>World DID: <strong>{world}</strong></p>
			<p>Your player DID: <strong>{actor}</strong></p>
		</div>
		{#if result?.status === 'owner' && result.invitations && result.members}
			<form method="post" onsubmit={invite}>
				<div class="m-field__root">
					<label class="m-field__label" for="invite-player">Player DID</label>
					<div class="m-input__root">
						<input
							id="invite-player"
							class="m-input__control"
							bind:value={target}
							autocomplete="off"
							autocapitalize="none"
							spellcheck="false"
							maxlength="512"
							required
							disabled={busy}
							aria-describedby="invite-help"
						/>
					</div>
				</div>
				<button class="m-button m-button--variant_filled" type="submit" disabled={busy}
					>Invite player</button
				>
			</form>
			<p class="m-field__help" id="invite-help">
				Check the player’s DID before inviting them. Share the World DID with them privately so they
				can accept.
			</p>
			<h3>Pending invitations · {result.invitations.length}</h3>
			{#if result.invitations.length}
				<ul>
					{#each result.invitations as { member, revision } (member)}
						<li>
							<span>{member}</span>
							<button
								class="m-button m-button--variant_text m-button--size_sm"
								type="button"
								disabled={busy}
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
							<span>{member}</span>
							{#if removing === member}
								<p>Remove this player from the World? Their posts will remain.</p>
								<button
									class="m-button m-button--variant_outline m-button--size_sm"
									type="button"
									disabled={busy}
									onclick={() => change({ action: 'remove', member, revision })}
									>Confirm removal</button
								>
								<button
									class="m-button m-button--variant_text m-button--size_sm"
									type="button"
									disabled={busy}
									onclick={() => (removing = '')}>Keep member</button
								>
							{:else}
								<button
									class="m-button m-button--variant_text m-button--size_sm"
									type="button"
									disabled={busy}
									onclick={() => (removing = member)}>Remove member</button
								>
							{/if}
						</li>
					{/each}
				</ul>
			{/if}
		{:else if result?.status === 'invited' && result.revision}
			{@const revision = result.revision}
			<p>The owner has invited you to join this World. Check the World DID before accepting.</p>
			<div class="choices">
				<button
					class="m-button m-button--variant_filled"
					type="button"
					disabled={busy}
					onclick={() => change({ action: 'accept', revision })}>Accept invitation</button
				>
				<button
					class="m-button m-button--variant_text"
					type="button"
					disabled={busy}
					onclick={() => change({ action: 'decline', revision })}>Decline invitation</button
				>
			</div>
		{:else if result?.status === 'member'}
			<p role="status">You’re a member of this World.</p>
		{:else if result?.status === 'outside'}
			<p role="status">
				No invitation is pending. Share your player DID with the owner to request one.
			</p>
		{:else if result}
			<p role="alert">We couldn’t confirm membership.</p>
		{/if}
		{#if busy}<p role="status">Checking membership…</p>{/if}
		{#if issue}<p role="alert">{issue}</p>{/if}
		<div class="choices">
			{#if retry}
				{@const pending = retry}
				<button
					class="m-button m-button--variant_outline"
					type="button"
					onclick={() => send(pending)}>Retry change</button
				>
			{/if}
			<button
				class="m-button m-button--variant_text m-button--size_sm"
				type="button"
				onclick={refresh}
				disabled={busy}
			>
				<span class="m-icon" aria-hidden="true">refresh</span>Refresh membership
			</button>
		</div>
	</section>
{/if}

<style>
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
	form,
	.choices {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px;
	}
	form {
		align-items: flex-end;
	}
	.m-field__root {
		flex: 1 1 18rem;
		min-width: 0;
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
