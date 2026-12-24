<script lang="ts">
	import { resolve } from '$app/paths';
	import { worldLabel } from '#lib/motet/world-name.js';
	import WorldAppearance from '#lib/motet/WorldAppearance.svelte';
	import WorldNotifications from '#lib/inbox/WorldNotifications.svelte';
	import Away from '#lib/away/Away.svelte';
	import Membership from '#lib/components/Membership.svelte';
	import WorldNav from '../WorldNav.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	const title = $derived(`Your settings in ${worldLabel(data.world)}`);
	let selected = $state('');
	let blocked = $state('');
	let archivedFor = $state('');
</script>

<svelte:head><title>{title} · Motet</title></svelte:head>

<div class="m-world__root">
	<main class="m-world__page" id="main-content" tabindex="-1">
		<WorldNav world={data.world} current="Your settings" />
		<div class="preferences">
			<h1>{title}</h1>
			{#if data.session}
				{@const key = `${data.world.did}/${data.session.did}`}
				{#key key}
					{#if blocked !== key}
						<Away
							world={data.world.did}
							actor={data.session.did}
							archived={data.world.config?.archived || archivedFor === key}
						/>
					{/if}
					<WorldNotifications world={data.world.did} did={data.session.did} />
				{/key}
			{/if}
			<WorldAppearance />
			{#if data.session}
				{@const key = `${data.world.did}/${data.session.did}`}
				{#key key}
					<section>
						<h2>Your characters</h2>
						{#if data.cards}
							{#each data.cards as card (card.rkey)}
								<div class="card">
									<span
										class="m-avatar m-avatar--kind_character m-avatar--size_lg"
										aria-hidden="true"><span class="m-icon">person</span></span
									>
									<div class="character">
										<strong dir="auto">{card.name}</strong>
										<span class="m-field__help"
											>{card.posts}
											{card.posts === 1 ? 'post' : 'posts'} in {card.sceneCount} public {card.sceneCount ===
											1
												? 'scene'
												: 'scenes'}</span
										>
									</div>
									<a
										class="m-button m-button--variant_outline m-button--size_sm"
										href={resolve('/characters/[rkey]', { rkey: card.rkey })}
									>
										<span class="m-icon" aria-hidden="true">edit</span>Manage card
									</a>
								</div>
							{:else}
								<p class="m-field__help">
									None of your characters appear in public scenes here yet.
								</p>
							{/each}
						{:else}<p class="m-field__help">Couldn’t load your characters in this World.</p>
						{/if}
						<div class="card-links">
							<a
								class="m-button m-button--variant_text m-button--size_sm"
								href={resolve('/w/[world]/characters?show=mine', {
									world: encodeURIComponent(data.world.did)
								})}>Your characters here</a
							>
							<a
								class="m-button m-button--variant_text m-button--size_sm"
								href={resolve('/characters')}
								><span class="m-icon" aria-hidden="true">person_add</span>All your characters</a
							>
						</div>
					</section>
					<section>
						<h2>Membership</h2>
						{#if selected === key}
							<Membership
								archived={data.world.config?.archived}
								world={data.world.did}
								actor={data.session.did}
								onstatus={(status, membersOnly, archived) => {
									archivedFor = archived ? key : '';
									const member = status === 'owner' || status === 'member';
									blocked = member && membersOnly === false ? '' : key;
								}}
							/>
						{:else}
							<button
								class="m-button m-button--variant_outline"
								type="button"
								onclick={() => (selected = key)}>Check invitations or leave World</button
							>
						{/if}
					</section>
				{/key}
			{:else if !data.sessionUnavailable}
				<a
					class="m-button m-button--variant_filled"
					href={resolve(`/sign-in?returnTo=${encodeURIComponent(data.returnTo)}`)}
					>Sign in to check membership</a
				>
			{/if}
		</div>
	</main>
</div>

<style>
	main,
	.preferences,
	section {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 16px;
		overflow-wrap: anywhere;
	}
	main {
		padding-top: 8px;
		gap: 28px;
	}
	.preferences {
		max-width: 760px;
		gap: 36px;
	}
	h1,
	.preferences :global(h2) {
		margin: 0;
		font: var(--display-weight) calc(24px * var(--display-adjust, 1))/1.15 var(--font-display);
		text-transform: var(--display-case);
		letter-spacing: var(--display-tracking);
	}
	h1 {
		font-size: calc(32px * var(--display-adjust, 1));
	}
	.card-links,
	.card {
		display: flex;
		flex-wrap: wrap;
		gap: 14px;
		align-items: center;
	}
	.card {
		padding: 12px;
		border: 1px solid var(--line);
		border-radius: var(--radius-lg);
	}
	.character {
		display: grid;
		min-width: 0;
		flex: 1 1 200px;
	}
	.character strong {
		font: var(--text-character-name);
	}
	.preferences > a,
	button {
		justify-self: start;
	}
</style>
