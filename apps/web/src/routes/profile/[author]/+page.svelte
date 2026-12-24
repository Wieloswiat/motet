<script lang="ts">
	import ReportDialog from '#lib/moderation/ReportDialog.svelte';
	import AccountSafety from '#lib/moderation/AccountSafety.svelte';
	import { resolve } from '$app/paths';
	import { at_motet_pilot_profile as record } from '@motet/lexicons';
	import { world } from '#lib/motet/world.js';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import { languages } from '#lib/components/motet/LanguagePicker.svelte';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();
	const pageRef = { world: 'motet' };
	const preferences = localPreferences();
	const profile = $derived(data.profile);
	const own = $derived(data.session?.did === profile.author);
	const name = $derived(profile.displayName?.trim() || data.handle || 'Player');

	const spoken = $derived(
		profile.languages
			?.map((code) => languages.find((lang) => lang.code === code)?.name ?? code)
			.join(', ')
	);

	let notice = $state('');

	async function copy(value: string) {
		try {
			await navigator.clipboard.writeText(value);
			notice = data.handle ? 'Handle copied.' : 'Account ID copied.';
		} catch {
			notice = 'Select the text to copy it manually.';
		}
	}
</script>

<svelte:head><title>{name} · Profile · Motet</title></svelte:head>

<div {@attach world(pageRef)} class="m-page__root">
	<main class="m-page__main" id="main-content" tabindex="-1">
		<header>
			<span class="m-avatar m-avatar--kind_account m-avatar--size_xl" aria-hidden="true"
				>{[...name][0]?.toUpperCase()}</span
			>
			<div class="identity">
				<div class="heading">
					<div>
						<h1 dir="auto">{name}</h1>
						<span class="handle">{data.handle ? `@${data.handle}` : profile.author}</span>
					</div>
					<div class="actions">
						{#if own}
							<a class="m-button m-button--variant_tonal" href={resolve('/settings#profile')}
								><span class="m-icon" aria-hidden="true">edit</span>Edit profile</a
							>
						{/if}
						<button
							class="m-button m-button--variant_text"
							type="button"
							onclick={() => copy(data.handle ?? profile.author)}
							><span class="m-icon" aria-hidden="true">content_copy</span>{data.handle
								? 'Copy handle'
								: 'Copy ID'}</button
						>
						{#if !own && data.session}
							<ReportDialog
								actor={data.session.did}
								subject={profile.author}
								handle={data.handle}
							/>
							<AccountSafety actor={data.session.did} subject={profile.author} />
						{/if}
					</div>
				</div>
				{#if notice}<p role="status">{notice}</p>{/if}
				<div class="facts">
					{#if profile.pronouns}<span class="m-meta"
							><span class="m-icon m-icon--sm" aria-hidden="true">person</span><bdi
								>{profile.pronouns}</bdi
							></span
						>{/if}
					{#if spoken}<span class="m-meta"
							><span class="m-icon m-icon--sm" aria-hidden="true">translate</span><span
								>{spoken}</span
							></span
						>{/if}
					{#if profile.createdAt}<span class="m-meta"
							><span class="m-icon m-icon--sm" aria-hidden="true">calendar_month</span><time
								datetime={profile.createdAt}
								>Profile created {preferences.dateLabel(profile.createdAt)}</time
							></span
						>{/if}
				</div>
				{#if profile.description}<p class="bio" dir="auto">{profile.description}</p>{/if}
				<details>
					<summary>Record details</summary>
					<dl>
						<dt>Address</dt>
						<dd>at://{profile.author}/{record.ProfileNsid}/self</dd>
						<dt>Version</dt>
						<dd>{profile.cid}</dd>
					</dl>
				</details>
			</div>
		</header>
		<section aria-labelledby="characters">
			<div class="heading">
				<h2 id="characters">Public characters</h2>
				{#if own}<a
						class="m-button m-button--variant_text m-button--size_sm"
						href={resolve('/characters')}>Manage characters</a
					>{/if}
			</div>
			{#if data.characters.length === 20}<p>Showing the 20 most recent characters.</p>{/if}
			<div class="cards">
				{#each data.characters as card (card.uri)}
					<a
						class="card"
						href={resolve('/characters/public/[author]/[rkey]', {
							author: encodeURIComponent(profile.author),
							rkey: card.rkey
						})}
					>
						<span class="m-avatar m-avatar--kind_character m-avatar--size_lg" aria-hidden="true"
							>{[...card.name][0]?.toUpperCase()}</span
						>
						<div>
							<h3 dir="auto">{card.name}</h3>
							{#if card.summary}<p dir="auto">{card.summary}</p>{/if}
						</div>
						<span class="m-icon" aria-hidden="true">chevron_right</span>
					</a>
				{:else}
					<p>No public characters yet.</p>
				{/each}
			</div>
		</section>
	</main>
</div>

<style>
	main.m-page__main {
		--page-max: 1040px;
		padding-top: clamp(24px, 5vw, 56px);
		overflow-wrap: anywhere;
	}
	header,
	.heading,
	.actions,
	.facts {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px;
	}
	header {
		align-items: flex-start;
		gap: 20px 28px;
		margin-bottom: 28px;
	}
	.identity {
		flex: 1 1 340px;
		min-width: 0;
		display: grid;
		gap: 10px;
	}
	.heading {
		justify-content: space-between;
		column-gap: 16px;
	}
	h1,
	h2,
	h3,
	p {
		margin: 0;
	}
	h1 {
		font: 600 28px/34px var(--font-ui);
	}
	h2 {
		font: 600 20px/26px var(--font-ui);
	}
	h3 {
		font: 600 17px/22px var(--font-ui);
	}
	.handle,
	.facts,
	details,
	.card p {
		font: 400 14px/20px var(--font-ui);
		color: var(--ink-muted);
	}
	.facts {
		gap: 6px 18px;
	}
	.bio {
		white-space: pre-wrap;
		font: 400 15px/23px var(--font-ui);
		max-width: 64ch;
	}
	summary {
		cursor: pointer;
	}
	dd {
		font-family: var(--font-mono);
		margin: 0 0 8px;
	}
	section {
		border-top: 1px solid var(--line);
		padding-top: 20px;
	}
	.cards {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(min(300px, 100%), 1fr));
		gap: 16px;
		margin-top: 16px;
	}
	.card {
		display: grid;
		grid-template-columns: auto minmax(0, 1fr) auto;
		align-items: center;
		gap: 12px;
		padding: 16px;
		border: 1px solid var(--line);
		border-radius: var(--radius-lg);
		background: var(--surface-raised);
		color: var(--ink);
		text-decoration: none;
	}
	.card:hover {
		border-color: var(--accent);
	}
	.card p {
		display: -webkit-box;
		-webkit-line-clamp: 3;
		-webkit-box-orient: vertical;
		line-clamp: 3;
		overflow: hidden;
	}
</style>
