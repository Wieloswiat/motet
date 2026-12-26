<script lang="ts">
	import { resolve } from '$app/paths';
	import { languages } from '#lib/components/motet/LanguagePicker.svelte';
	import Inline from '#lib/links/Inline.svelte';
	import { plainText } from '#lib/links/inline.js';
	import SafePost from '#lib/moderation/SafePost.svelte';
	import SafetyReader from '#lib/moderation/SafetyReader.svelte';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import { world } from '#lib/motet/world.js';
	import CharacterMark from '../../characters/CharacterMark.svelte';
	import { portraitUrl } from '../../characters/portrait.js';
	import CopyCardLink from '../../characters/public/CopyCardLink.svelte';
	import ProfileActions from './ProfileActions.svelte';
	import type { PageData } from './$types';

	let { data }: { data: Pick<PageData, 'profile' | 'characters' | 'handle' | 'session'> } =
		$props();

	const pageRef = { world: 'motet' };
	const preferences = localPreferences();
	const profile = $derived(data.profile);
	const author = $derived(encodeURIComponent(profile.author));
	const own = $derived(data.session?.did === profile.author);
	const name = $derived(profile.displayName?.trim() || data.handle || 'Player');

	const bio = $derived(profile.description && plainText(profile.description, false));

	const spoken = $derived(
		profile.languages
			?.map((code) => languages.find((lang) => lang.code === code)?.name ?? code)
			.join(', ')
	);
</script>

<svelte:head><title>{name} · Profile · Motet</title></svelte:head>

{#snippet identity(blocked: boolean, mutedWords: boolean)}
	<header>
		<span class="m-avatar m-avatar--kind_account m-avatar--size_xl" aria-hidden="true"
			>{[...name][0]?.toUpperCase()}</span
		>
		<div class="identity">
			<div class="heading">
				<div class="player">
					<h1 dir="auto">{name}</h1>
					<span class="handle">{data.handle ? `@${data.handle}` : profile.author}</span>
				</div>
				<div class="actions">
					{#if own}
						<a class="m-button m-button--variant_tonal" href={resolve('/settings#profile')}>
							<span class="m-icon" aria-hidden="true">edit</span>Edit profile
						</a>
					{/if}
					<ProfileActions {profile} {name} handle={data.handle} actor={data.session?.did} />
				</div>
			</div>
			{#if blocked}
				<span class="m-flag m-flag--kind_draft"
					><span class="m-icon m-icon--sm" aria-hidden="true">block</span>Blocked</span
				>
			{:else}
				<SafePost
					author={profile.author}
					text={[
						profile.pronouns,
						spoken,
						profile.description,
						mutedWords && bio !== profile.description ? bio : undefined
					].join(' ')}
				>
					<div class="facts">
						{#if profile.pronouns}<span class="m-meta"
								><span class="m-icon m-icon--sm" aria-hidden="true">person</span><bdi
									>{profile.pronouns}</bdi
								></span
							>{/if}
						{#if spoken}<span class="m-meta"
								><span class="m-icon m-icon--sm" aria-hidden="true">translate</span><bdi
									>{spoken}</bdi
								></span
							>{/if}
						{#if profile.createdAt}<span class="m-meta"
								><span class="m-icon m-icon--sm" aria-hidden="true">calendar_month</span><time
									datetime={profile.createdAt}
									>Profile created {preferences.dateLabel(profile.createdAt)}</time
								></span
							>{/if}
					</div>
					{#if profile.description}<p class="bio" dir="auto">
							<Inline text={profile.description} />
						</p>{/if}
				</SafePost>
			{/if}
		</div>
	</header>
{/snippet}

{#snippet shelf(cards: PageData['characters'])}
	<nav class="m-tabs__root" aria-label="Profile">
		<a class="m-tabs__tab" aria-current="page" href="#characters">
			<span class="m-icon" aria-hidden="true">theater_comedy</span>Characters
			<span class="count">{cards.length}</span>
		</a>
		<a class="m-tabs__tab" href={resolve(`/search?kind=posts&by=${author}&sort=newest`)}>
			<span class="m-icon" aria-hidden="true">forum</span>Public posts
		</a>
		{#if own}<a
				class="m-button m-button--variant_text m-button--size_sm"
				href={resolve('/characters')}>Manage characters</a
			>{/if}
	</nav>
	<section id="characters" aria-label="Public characters" tabindex="-1">
		<SafePost author={profile.author} text="">
			<div class="cards">
				{#each cards as card (card.uri)}
					{@const subtitle = card.sheet?.epithet || card.sheet?.affiliation}
					{@const summary = card.summary && plainText(card.summary, false)}
					<div class="entry">
						<SafePost
							text={[
								card.name,
								subtitle,
								card.summary,
								summary !== card.summary ? summary : undefined
							].join(' ')}
						>
							<div class="preview">
								<a
									class="card"
									aria-labelledby="card-{card.rkey}"
									href={resolve('/characters/public/[author]/[rkey]', { author, rkey: card.rkey })}
								>
									<span
										class="m-avatar m-avatar--kind_character m-avatar--size_lg"
										aria-hidden="true"
									>
										<CharacterMark name={card.name} src={portraitUrl(profile.author, card)} />
									</span>
									<div id="card-{card.rkey}">
										<h2 dir="auto">{card.name}</h2>
										{#if subtitle}<p dir="auto">{subtitle}</p>{/if}
									</div>
									{#if summary}<p class="summary" dir="auto">{summary}</p>{/if}
								</a>
								<CopyCardLink author={profile.author} {card} compact />
							</div>
						</SafePost>
					</div>
				{:else}
					<p>No public characters yet.</p>
				{/each}
			</div>
			{#if cards.length === 20}
				<p class="more">
					Showing the 20 most recent characters. <a
						href={resolve(`/search?kind=characters&by=${author}&sort=newest`)}>Search characters</a
					>
				</p>
			{/if}
		</SafePost>
	</section>
{/snippet}

<div {@attach world(pageRef)} class="m-page__root">
	<main class="m-page__main" id="main-content" tabindex="-1" data-sveltekit-preload-data="false">
		{#key JSON.stringify([data.session?.did, profile.author])}
			<SafetyReader actor={data.session?.did} page={profile} items={data.characters}>
				{#snippet children(cards, filters)}
					{@const blocked = filters?.blocked.includes(profile.author) ?? false}
					{@render identity(blocked, !!filters?.words.length)}
					{#if cards && !blocked}{@render shelf(cards)}{/if}
				{/snippet}
			</SafetyReader>
		{/key}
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
		display: flex;
		flex-direction: column;
		gap: 10px;
	}
	.heading {
		justify-content: space-between;
		align-items: flex-start;
		column-gap: 16px;
	}
	.player {
		min-width: 0;
	}
	h1,
	h2,
	p {
		margin: 0;
	}
	h1 {
		font: 600 28px/34px var(--font-ui);
	}
	h2 {
		font: 600 17px/22px var(--font-ui);
	}
	.handle,
	.facts,
	.card p,
	.more {
		font: 400 14px/20px var(--font-ui);
		color: var(--ink-muted);
	}
	.handle {
		font-size: 15px;
	}
	.facts {
		gap: 6px 18px;
	}
	.m-flag {
		align-self: flex-start;
	}
	.bio {
		white-space: pre-wrap;
		font: 400 15px/23px var(--font-ui);
		max-width: 64ch;
	}
	nav {
		align-items: center;
		flex-wrap: wrap;
	}
	nav .m-button {
		margin-inline-start: auto;
	}
	:global([data-hide-counts='on']) .count {
		display: none;
	}
	.count {
		font-weight: 500;
		color: var(--ink-muted);
	}
	section {
		margin-top: 28px;
		scroll-margin-top: 96px;
	}
	.cards {
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(min(300px, 100%), 1fr));
		gap: 16px;
	}
	.entry,
	.preview {
		display: flex;
		flex-direction: column;
	}
	.preview {
		position: relative;
		flex: 1;
	}
	.card {
		flex: 1;
		display: grid;
		grid-template-columns: auto minmax(0, 1fr) 32px;
		align-items: center;
		align-content: start;
		gap: 12px;
		padding: 16px;
		border: 1px solid var(--line);
		border-radius: var(--radius-lg);
		corner-shape: var(--corner-shape);
		background: var(--surface-raised);
		color: var(--ink);
		text-decoration: none;
	}
	.card .m-avatar {
		position: relative;
		overflow: hidden;
	}
	.card:hover {
		border-color: var(--accent);
	}
	.card:focus-visible {
		outline: 2px solid var(--focus);
		outline-offset: 2px;
	}
	.card p {
		display: -webkit-box;
		-webkit-line-clamp: 3;
		-webkit-box-orient: vertical;
		line-clamp: 3;
		overflow: hidden;
	}
	.card .summary {
		grid-column: 1 / -1;
		border-top: 1px solid var(--line);
		padding-top: 12px;
		font: 400 16px/1.5 var(--font-reading);
		color: var(--ink);
	}
	.more {
		margin-top: 16px;
	}
	@media (max-width: 520px) {
		header {
			display: grid;
			grid-template-columns: auto minmax(0, 1fr);
			gap: 12px;
			margin-bottom: 16px;
		}
		.identity {
			display: contents;
		}
		.identity > :global(:not(.heading)) {
			grid-column: 1 / -1;
		}
		.m-avatar--kind_account {
			--avatar-size: 60px;
		}
		nav .m-button {
			margin-inline-start: 0;
		}
		section {
			margin-top: 16px;
		}
	}
	@media (max-width: 360px) {
		.m-tabs__tab {
			padding-inline: 8px;
			gap: 4px;
		}
	}
</style>
