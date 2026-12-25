<script lang="ts">
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { at_motet_pilot_profile as record } from '@motet/lexicons';
	import AccountActions from '#lib/components/AccountActions.svelte';
	import type { Account } from '#lib/components/accounts.js';
	import ReaderMenu from '#lib/components/ReaderMenu.svelte';
	import { world } from '#lib/motet/world.js';
	import Invitations from '../admin/Invitations.svelte';
	import Worlds from '../admin/Worlds.svelte';
	import AccountDetails from './AccountDetails.svelte';
	import LanguageTime from './LanguageTime.svelte';
	import Moderation from './Moderation.svelte';
	import Notifications from './Notifications.svelte';
	import Privacy from './Privacy.svelte';
	import Profile from './Profile.svelte';
	import Writing from './Writing.svelte';
	import YourData from './YourData.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	const pageRef = { world: 'motet' };
	const account = { id: 'account', label: 'Account', icon: 'account_circle', hidden: false };

	const sections = $derived(
		[
			account,
			{ id: 'profile', label: 'Profile', icon: 'person', hidden: !data.session },
			{ id: 'time', label: 'Language and time', icon: 'language' },
			{ id: 'appearance', label: 'Reading and appearance', icon: 'format_size' },
			{ id: 'notifications', label: 'Notifications', icon: 'notifications', hidden: !data.session },
			{ id: 'writing', label: 'Writing', icon: 'edit_note' },
			{ id: 'privacy', label: 'Privacy', icon: 'lock' },
			{ id: 'moderation', label: 'Moderation and safety', icon: 'shield', hidden: !data.session },
			{ id: 'data', label: 'Your data', icon: 'folder_open', hidden: !data.session },
			{
				id: 'invites',
				label: 'Manage invites',
				icon: 'mail',
				hidden: !data.session || !data.canManageInvites
			},
			{
				id: 'worlds',
				label: 'Delete Worlds',
				icon: 'delete',
				hidden: !data.session || !data.canManageInvites
			}
		].filter((section) => !('hidden' in section && section.hidden))
	);

	let target = $state('');
	let profileFor = $state<string>();
	let profile = $state<Profile>();
	let removal = $state.raw<{ actor: string; request: Promise<void> }>();
	const deleting = $derived(!!removal && removal.actor === data.session?.did);
	const selected = $derived(sections.find(({ id }) => id === target));
	const section = $derived(selected ?? account);

	// The skip link changes the fragment without changing the open section.
	// Keep an edited profile mounted: fragment links bypass beforeNavigate.
	$effect.pre(() => {
		const { hash } = page.url;

		if (hash !== '#main-content') target = hash.slice(1);

		if (target === 'profile' && !deleting) profileFor = data.session?.did;
	});

	// Keep the request alive across fragment changes. A lost reply can still follow a commit.
	async function trackRemoval(uri: string, request: Promise<void>) {
		const actor = data.session?.did;

		if (!actor || uri !== `at://${actor}/${record.ProfileNsid}/self`) return;
		removal = { actor, request };

		const confirmed = await request.then(
			() => true,
			() => false
		);

		if (removal?.request !== request) return;
		removal = undefined;

		if (actor === data.session?.did) profile?.removed(confirmed);
	}
</script>

<svelte:head><title>Settings · Motet</title></svelte:head>

<div {@attach world(pageRef)} class="m-page__root">
	<main class="m-page__main" id="main-content" tabindex="-1">
		{#if page.url.searchParams.get('revocation') === 'failed'}
			<p role="alert">
				Could not confirm sign-out with your account host. Check your sessions there.
			</p>
		{/if}
		<div class="m-drill" data-pane={selected ? 'content' : 'nav'}>
			<nav class="m-page__panel m-drill__nav" aria-labelledby="settings">
				<h1 id="settings" tabindex="-1">Settings</h1>
				{#each sections as item (item.id)}
					<a
						class="m-page__navItem"
						href={`#${item.id}`}
						aria-current={section.id === item.id ? 'page' : undefined}
					>
						<span class="m-icon" aria-hidden="true">{item.icon}</span>
						{item.label}
						<span class="m-icon m-icon--sm next" aria-hidden="true">chevron_right</span>
					</a>
				{/each}
			</nav>
			<section class="m-drill__content" aria-labelledby={section.id}>
				<a class="m-button m-button--variant_text m-button--size_sm m-drill__back" href="#settings">
					<span class="m-icon" aria-hidden="true">arrow_back</span> Settings
				</a>
				<h2 id={section.id} tabindex="-1">{section.label}</h2>
				{#key data.session?.did}
					{#if deleting && section.id === 'profile'}
						<p role="status">Checking your profile…</p>
					{/if}
					{#if data.session && profileFor === data.session.did}
						<div hidden={section.id !== 'profile' || deleting}>
							<Profile bind:this={profile} author={data.session.did} />
						</div>
					{/if}
					{#if section.id === 'account'}
						{#if data.session}
							<AccountActions session={data.session}>
								{#snippet details(active: Account)}
									<AccountDetails account={active} />
								{/snippet}
							</AccountActions>
						{:else if !data.sessionUnavailable}
							<a
								class="m-button m-button--variant_tonal sign-in"
								href={resolve('/sign-in?returnTo=/settings')}
							>
								<span class="m-icon" aria-hidden="true">account_circle</span> Sign in
							</a>
						{/if}
					{:else if section.id === 'time'}
						<LanguageTime />
					{:else if section.id === 'appearance'}
						<ReaderMenu />
					{:else if section.id === 'notifications' && data.session}
						<Notifications did={data.session.did} />
					{:else if section.id === 'moderation' && data.session}
						<Moderation actor={data.session.did} />
					{:else if section.id === 'writing'}
						<Writing />
					{:else if section.id === 'privacy'}
						<Privacy />
					{:else if section.id === 'invites' && data.session && data.canManageInvites}
						<Invitations operator={data.session.did} />
					{:else if section.id === 'worlds' && data.session && data.canManageInvites}
						<Worlds operator={data.session.did} />
					{/if}
					{#if data.session && (section.id === 'data' || deleting)}
						<div class="records" hidden={section.id !== 'data'}>
							<YourData did={data.session.did} onremoving={trackRemoval} />
						</div>
					{/if}
				{/key}
			</section>
		</div>
	</main>
</div>

<style>
	main.m-page__main {
		padding-top: 16px;
	}
	.m-drill {
		display: flex;
		align-items: flex-start;
		gap: 40px;
	}
	nav {
		flex: 1 1 220px;
	}
	section {
		flex: 999 1 560px;
		min-width: 0;
		max-width: 760px;
		display: flex;
		flex-direction: column;
		gap: 24px;
	}
	h1 {
		margin: 2px 10px 8px;
		font: 600 20px/28px var(--font-ui);
		scroll-margin-top: calc(var(--chrome-offset, 72px) + 32px);
	}
	h2 {
		margin: 0;
		font: 600 22px/28px var(--font-ui);
		scroll-margin-top: calc(var(--chrome-offset, 72px) + 64px);
	}
	.records:not([hidden]) {
		display: contents;
	}
	.sign-in {
		align-self: flex-start;
	}
	.next {
		margin-inline-start: auto;
	}
	@media (min-width: 900px) {
		nav {
			flex: 1 0 270px;
			max-width: 280px;
			position: sticky;
			top: calc(var(--chrome-offset, 72px) + 16px);
			max-height: calc(100dvh - var(--chrome-offset, 72px) - 32px);
			overflow: auto;
		}
		.next {
			display: none;
		}
	}
</style>
