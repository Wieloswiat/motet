<script lang="ts">
	import { Popover } from '@ark-ui/svelte/popover';
	import { resolve } from '$app/paths';
	import AccountActions from './AccountActions.svelte';
	import ReaderMenu from './ReaderMenu.svelte';
	import { accountLabel, type Account } from './accounts.js';

	let {
		session,
		showSignInLink = true,
		canManageInvites = false
	}: {
		session: Account | null;
		showSignInLink?: boolean;
		canManageInvites?: boolean;
	} = $props();

	let open = $state(false);
	let panelTitle = $derived(session ? 'Account' : 'Reading and appearance');

	function close() {
		open = false;
	}
</script>

<div class="account-controls">
	{#if !session && showSignInLink}
		<a class="m-button m-button--variant_text m-button--size_sm" href={resolve('/sign-in')}>
			Sign in
		</a>
	{/if}

	<Popover.Root
		{open}
		onOpenChange={(details) => (open = details.open)}
		lazyMount
		unmountOnExit
		positioning={{ placement: 'bottom-end', gutter: 8 }}
	>
		<Popover.Trigger
			class="m-icon-button m-icon-button--variant_standard account-trigger"
			aria-label={session ? 'Account menu' : 'Appearance'}
			title={session ? accountLabel(session) : 'Appearance'}
		>
			{#if session}
				<span class="m-avatar m-avatar--kind_account m-avatar--size_sm" aria-hidden="true"
					>{accountLabel(session)[0]?.toUpperCase()}</span
				>
			{:else}
				<span class="m-icon" aria-hidden="true">tune</span>
			{/if}
		</Popover.Trigger>
		<Popover.Positioner class="account-anchor">
			<Popover.Content class="m-popover__root account-panel" aria-label={panelTitle}>
				<div class="m-popover__header">
					<Popover.Title class="m-popover__title">{panelTitle}</Popover.Title>
					<Popover.CloseTrigger
						class="m-icon-button m-icon-button--variant_standard"
						aria-label={session ? 'Close account menu' : 'Close appearance settings'}
					>
						<span class="m-icon" aria-hidden="true">close</span>
					</Popover.CloseTrigger>
				</div>
				<div class="m-popover__body">
					{#if session}
						{#key session.did}
							<AccountActions {session} onadd={close}>
								<div class="links">
									<a class="m-page__navItem" href={resolve('/characters')} onclick={close}>
										<span class="m-icon" aria-hidden="true">person</span> Characters
									</a>
									<a class="m-page__navItem" href={resolve('/settings')} onclick={close}>
										<span class="m-icon" aria-hidden="true">settings</span> Settings
									</a>
									{#if canManageInvites}
										<a class="m-page__navItem" href={resolve('/admin')} onclick={close}>
											<span class="m-icon" aria-hidden="true">admin_panel_settings</span> Manage invites
										</a>
									{/if}
								</div>
								<ReaderMenu compact />
							</AccountActions>
						{/key}
					{:else}
						<ReaderMenu />
					{/if}
				</div>
			</Popover.Content>
		</Popover.Positioner>
	</Popover.Root>
</div>

<style>
	.account-controls {
		display: flex;
		align-items: center;
		gap: 8px;
	}
	:global(.account-trigger) {
		width: 44px;
		height: 44px;
	}
	:global(.account-anchor) {
		z-index: 65;
	}
	:global(.account-panel) {
		--popover-w: 336px;
		max-height: calc(100dvh - var(--chrome-offset, 72px) - 16px);
		overscroll-behavior: contain;
		background-color: var(--chrome-bg-solid);
	}
	.links {
		border-top: 1px solid var(--line);
		margin-block: 4px 12px;
		padding-top: 4px;
	}
</style>
