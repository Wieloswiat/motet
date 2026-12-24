<script lang="ts">
	import { onMount } from 'svelte';
	import {
		at_motet_pilot_admin_createinvite as create,
		at_motet_pilot_admin_listinvites as list,
		at_motet_pilot_admin_revokeinvite as revoke
	} from '@motet/lexicons';
	import { procedure, query } from '#lib/api.js';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';

	let { operator }: { operator: string } = $props();
	let page = $state.raw<list.ListInvitesOutput>();
	let busy = $state(false);
	let revealed = $state('');
	let useCount = $state<number | null>(1);
	let message = $state('');
	let copyNotice = $state('');
	let issue = $state('');
	let current = $state(true);
	const preferences = localPreferences();

	const validCount = $derived(
		useCount !== null && Number.isInteger(useCount) && useCount >= 1 && useCount <= 100
	);

	const invalidCount = $derived(useCount !== null && !validCount);
	const status = $derived(busy ? 'Updating…' : copyNotice || message);

	function conceal() {
		revealed = '';
		copyNotice = '';
	}

	function toggle(code: string) {
		revealed = revealed === code ? '' : code;
		copyNotice = '';
	}

	function clear() {
		current = false;
		page = undefined;
		conceal();
	}

	onMount(() => {
		window.addEventListener('motet:leaving-account', clear);
		window.addEventListener('motet:stale-account', clear);
		void update('refresh');

		return () => {
			clear();
			window.removeEventListener('motet:leaving-account', clear);
			window.removeEventListener('motet:stale-account', clear);
		};
	});

	async function copyInvite(code: string) {
		try {
			await navigator.clipboard.writeText(code);

			if (current && revealed === code) copyNotice = 'Code copied.';
		} catch {
			if (current && revealed === code) copyNotice = 'Select the text to copy it manually.';
		}
	}

	async function update(action: 'refresh' | 'create' | 'revoke') {
		if (busy || !current || (action === 'create' && !validCount)) return;

		if (
			action === 'revoke' &&
			(!revealed || !confirm('Revoke this invite? It will no longer work for signup.'))
		)
			return;
		busy = true;
		message = '';
		issue = '';
		const code = revealed;
		conceal();

		try {
			let created = '';

			if (action === 'create') {
				const result = await procedure<create.CreateInviteInput, create.CreateInviteOutput>(
					create.CreateInviteNsid,
					{ useCount: useCount ?? undefined },
					AbortSignal.timeout(15000)
				);

				created = result.code;
				useCount = 1;
			} else if (action === 'revoke') {
				await procedure<revoke.RevokeInviteInput, revoke.RevokeInviteOutput>(
					revoke.RevokeInviteNsid,
					{ code },
					AbortSignal.timeout(15000)
				);
			}

			const result = await query<list.ListInvitesOutput>(
				(url, options) =>
					fetch(url, {
						...options,
						headers: { accept: 'application/json', 'X-Motet-Account': operator },
						cache: 'no-store',
						redirect: 'error',
						signal: AbortSignal.timeout(15000)
					}),
				list.ListInvitesNsid
			);

			if (!current) return;
			page = result;

			if (action === 'create') {
				message = 'Invite created.';

				if (!document.hidden) revealed = created;
			} else if (action === 'revoke') {
				const row = result.invites.find((item) => item.code === code);

				if (!row?.disabled) throw new Error('Unconfirmed revocation');
				message = row.remaining === 0 ? 'Invite already used.' : 'Invite revoked.';
			}
		} catch {
			// Creation is not idempotent. Force a fresh listing before another attempt.
			page = undefined;
			issue =
				action === 'refresh'
					? 'Could not load invites. Check your account and refresh.'
					: 'Could not confirm the change. Refresh to check before trying again.';
		} finally {
			busy = false;
		}
	}
</script>

<svelte:document
	onvisibilitychange={() => {
		if (document.hidden) conceal();
	}}
/>

<p>One code can admit a whole group. World invitations are separate.</p>
<form
	onsubmit={(event) => {
		event.preventDefault();
		void update('create');
	}}
>
	<label class="m-field__root">
		<span class="m-field__label">Signups per code</span>
		<span class="m-input__root">
			<input
				class="m-input__control"
				type="number"
				min="1"
				max="100"
				inputmode="numeric"
				required
				disabled={busy || !page}
				bind:value={useCount}
			/>
		</span>
	</label>
	<button
		type="submit"
		class="m-button m-button--variant_filled"
		disabled={busy || !page || !validCount}
	>
		<span class="m-icon" aria-hidden="true">add</span>Create invite
	</button>
</form>
{#if invalidCount}<p role="alert">Choose a whole number from 1 to 100.</p>{/if}
<div class="toolbar">
	<span role="status">{status}</span>
	<button
		type="button"
		class="m-button m-button--variant_text m-button--size_sm"
		disabled={busy || !current}
		onclick={() => update('refresh')}
	>
		<span class="m-icon" aria-hidden="true">refresh</span>Refresh
	</button>
</div>
{#if !current}
	<p role="alert">Reload to check your account.</p>
{:else if issue}
	<p role="alert">{issue}</p>
{:else if page}
	{#if page.truncated}<p>Showing only the latest 500 invites.</p>{/if}
	{#if page.invites.length}
		<ul aria-label="Signup codes" aria-busy={busy}>
			{#each page.invites as invite (invite.code)}
				{@const open = revealed === invite.code}
				{@const active = invite.remaining > 0 && !invite.disabled}
				<li>
					<div>
						<code>{open ? invite.code : '••••••' + invite.code.slice(-4)}</code>
						<time datetime={invite.createdAt}>{preferences.dateLabel(invite.createdAt)}</time>
					</div>
					<span class:active
						>{invite.remaining === 0
							? 'Used'
							: invite.disabled
								? 'Revoked'
								: invite.remaining === 1
									? '1 use left'
									: `${invite.remaining} uses left`}</span
					>
					<div class="actions">
						<button
							class="m-button m-button--variant_outline m-button--size_sm"
							type="button"
							aria-expanded={open}
							disabled={busy}
							onclick={() => toggle(invite.code)}>{open ? 'Hide' : 'Show code'}</button
						>
						{#if open}
							<button
								class="m-button m-button--variant_text m-button--size_sm"
								type="button"
								disabled={busy}
								onclick={() => copyInvite(invite.code)}
								><span class="m-icon" aria-hidden="true">content_copy</span>Copy code</button
							>
							{#if active}
								<button
									class="m-button m-button--variant_text m-button--size_sm revoke"
									type="button"
									disabled={busy}
									onclick={() => update('revoke')}>Revoke</button
								>
							{/if}
						{/if}
					</div>
				</li>
			{/each}
		</ul>
	{:else}
		<p>No invites yet.</p>
	{/if}
{/if}

<style>
	form,
	.toolbar,
	li,
	.actions {
		display: flex;
		align-items: center;
		justify-content: space-between;
		flex-wrap: wrap;
		gap: 12px;
	}
	form {
		justify-content: flex-start;
		align-items: end;
		margin-top: 16px;
	}
	form label {
		width: 8rem;
	}
	p,
	time,
	.toolbar,
	li {
		color: var(--ink-muted);
		font: 400 14px/20px var(--font-ui);
	}
	p {
		margin: 6px 0;
	}
	.toolbar {
		margin: 20px 0 6px;
	}
	ul {
		margin: 0;
		padding: 0;
		list-style: none;
	}
	li {
		padding: 16px 0;
		border-top: 1px solid var(--line);
	}
	li > div:first-child {
		flex: 1 1 184px;
	}
	.actions {
		justify-content: flex-end;
		flex: 1 1 190px;
	}
	code {
		display: block;
		font: 500 16px/24px var(--font-mono);
		color: var(--ink);
		user-select: all;
	}
	.active {
		color: var(--positive-ink);
		font-weight: 600;
	}
	.revoke,
	[role='alert'] {
		color: var(--danger-ink);
	}
</style>
