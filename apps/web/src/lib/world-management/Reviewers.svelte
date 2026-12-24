<script lang="ts">
	import {
		at_motet_pilot_applications as api,
		type at_motet_pilot_membership as membership
	} from '@motet/lexicons';
	import { onDestroy } from 'svelte';
	import { procedure, XrpcError } from '#lib/api.js';
	import RenewSession from '#lib/components/RenewSession.svelte';

	let {
		actor,
		world,
		members,
		labels,
		archived,
		disabled
	}: {
		actor: string;
		world: string;
		members: membership.Entry[];
		labels: Map<string, string>;
		archived: boolean;
		disabled: boolean;
	} = $props();

	const controller = new AbortController();

	onDestroy(() => controller.abort());

	let reviewers = $state.raw<api.ApplicationsOutput['reviewers']>();
	let retry = $state.raw<api.ApplicationsInput>();
	let busy = $state(false);
	let issue = $state('');
	let renew = $state(false);
	let selected = $state('');
	let revoking = $state('');
	let intakeClosed = $state(false);

	const appointed = $derived(new Set(reviewers?.map(({ member }) => member)));

	const candidates = $derived(
		members.filter(({ member }) => member !== actor && !appointed.has(member))
	);

	const candidate = $derived(candidates.find(({ member }) => member === selected));

	async function request(input: api.ApplicationsInput) {
		const { signal } = controller;

		if (signal.aborted || busy || disabled) return;
		busy = true;
		issue = '';
		renew = false;
		reviewers = undefined;
		selected = '';
		revoking = '';

		try {
			const reply = await procedure<api.ApplicationsInput, api.ApplicationsOutput>(
				api.ApplicationsNsid,
				input,
				signal
			);

			if (signal.aborted) return;
			retry = undefined;

			if (reply.world !== world || !reply.member || reply.reviewer || !reply.reviewers) {
				issue = 'Only the World owner can manage reviewers.';

				return;
			}

			const revisions = new Map(members.map(({ member, revision }) => [member, revision]));

			if (reply.reviewers.some(({ member, revision }) => revisions.get(member) !== revision)) {
				issue = 'Players have changed. Refresh membership to see current reviewers.';

				return;
			}

			// A retry can return a newer appointment than the one the owner revoked.
			reviewers = reply.reviewers;
			intakeClosed = reply.details?.config?.archived === true;
		} catch (error) {
			if (signal.aborted) return;
			const code = error instanceof XrpcError ? error.error : '';

			if (code === 'Conflict' || code === 'InvalidRequest') {
				retry = undefined;
				issue = 'Players or reviewers may have changed. Refresh membership before trying again.';
			} else if (error instanceof XrpcError && [401, 403, 404].includes(error.status)) {
				retry = undefined;
				renew = code === 'OAuthSessionRequired';

				if (!renew) issue = 'This account can’t manage reviewers. Check your membership.';
			} else if (input.op) {
				retry = input;
				issue = 'We couldn’t confirm the change. Retry the same request.';
			} else issue = 'We couldn’t load reviewers. Please try again.';
		} finally {
			if (!signal.aborted) busy = false;
		}
	}
</script>

{#snippet player(member: string)}
	{#if labels.has(member)}<strong>@{labels.get(member)}</strong>{/if}
	<bdi>{member}</bdi>
{/snippet}

<section aria-label="Application reviewers" aria-busy={busy}>
	<h3>Application reviewers{reviewers ? ` · ${reviewers.length}` : ''}</h3>
	{#if reviewers}
		{#each reviewers as { member, revision, version } (version)}
			<div class="row">
				<span>{@render player(member)}</span>
				{#if revoking === member}
					<p>Stop this player from reviewing applications? They’ll stay a member.</p>
					<button
						class="m-button m-button--variant_outline m-button--tone_danger"
						type="button"
						{disabled}
						onclick={() =>
							request({
								actor,
								world,
								action: 'revoke',
								member,
								revision,
								version,
								op: crypto.randomUUID()
							})}>Confirm revocation</button
					>
					<button
						class="m-button m-button--variant_text"
						type="button"
						{disabled}
						onclick={() => (revoking = '')}>Cancel</button
					>
				{:else}
					<button
						class="m-button m-button--variant_text m-button--size_sm"
						type="button"
						{disabled}
						onclick={() => {
							revoking = member;
							selected = '';
						}}>Revoke review access</button
					>
				{/if}
			</div>
		{/each}
		{#if !archived && !intakeClosed && candidates.length && !revoking}
			<label class="m-field__root"
				><span class="m-field__label">Appoint a reviewer</span>
				<select bind:value={selected} {disabled}>
					<option value="">Choose a player</option>
					{#each candidates as { member } (member)}
						<option value={member}
							>{labels.has(member) ? `@${labels.get(member)} · ` : ''}{member}</option
						>
					{/each}
				</select>
			</label>
			{#if candidate}
				{@const { member, revision } = candidate}
				<p>
					Let {@render player(member)} review applications that players share with them? They can approve,
					decline or ask for changes, but get no other GM permissions.
				</p>
				<button
					class="m-button m-button--variant_filled"
					type="button"
					{disabled}
					onclick={() =>
						request({ actor, world, action: 'appoint', member, revision, op: crypto.randomUUID() })}
					>Confirm appointment</button
				>
			{/if}
		{/if}
	{/if}
	{#if issue}<p role="alert">{issue}</p>{/if}
	{#if busy}
		<p role="status">Checking reviewers…</p>
	{:else if renew}
		<p>Update permissions to manage reviewers.</p>
		<RenewSession {actor} />
	{:else if retry}
		{@const input = retry}
		{#if input.member}
			<p>
				{input.action === 'appoint' ? 'Give review access to' : 'Revoke review access for'}
				{@render player(input.member)}?
			</p>
		{/if}
		<button
			class="m-button m-button--variant_outline"
			type="button"
			{disabled}
			onclick={() => request(input)}>Retry change</button
		>
	{:else}
		<button
			class="m-button m-button--variant_text m-button--size_sm"
			type="button"
			{disabled}
			onclick={() => request({ actor, world, action: 'status' })}
		>
			{reviewers ? 'Refresh reviewers' : 'Manage reviewers'}
		</button>
	{/if}
</section>

<style>
	section {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 12px;
	}
	h3 {
		margin-top: 8px;
		font: 600 16px/24px var(--font-ui);
	}
	button {
		justify-self: start;
	}
	.row {
		display: flex;
		align-items: center;
		flex-wrap: wrap;
		gap: 8px;
		padding-bottom: 8px;
		border-bottom: 1px solid var(--line);
	}
	.row span {
		flex: 1 1 18rem;
	}
	.row p {
		width: 100%;
	}
	select {
		width: 100%;
		min-width: 0;
		font: inherit;
		border: 1px solid var(--line-strong);
		color: var(--ink);
		background: var(--surface-raised);
		padding: 8px;
		min-height: var(--control-h);
		border-radius: var(--radius-control);
	}
</style>
