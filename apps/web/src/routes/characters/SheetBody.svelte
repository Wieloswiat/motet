<script lang="ts">
	import { resolve } from '$app/paths';
	import type { Snippet } from 'svelte';
	import type {
		at_motet_pilot_listcharacters as list,
		at_motet_pilot_listworldcharacters as directory
	} from '@motet/lexicons';
	import Inline from '#lib/links/Inline.svelte';
	import type { Portrait } from '#lib/member-play/characters.js';
	import MemberPortrait from '#lib/member-play/MemberPortrait.svelte';
	import AccountSafety from '#lib/moderation/AccountSafety.svelte';
	import ReportDialog from '#lib/moderation/ReportDialog.svelte';
	import { portraitUrl } from './portrait.js';
	import CharacterMark from './CharacterMark.svelte';

	let {
		card,
		portrait,
		player,
		author,
		actor,
		children,
		entry,
		scenes,
		showScenes = false,
		onScenes,
		publicReferences = false,
		membersOnly = false
	}: {
		card: list.Card | (Pick<list.Card, 'name' | 'summary' | 'sheet'> & { portrait?: Portrait });
		portrait?: string;
		player: string;
		author: string;
		actor?: string;
		children?: Snippet;
		entry?: directory.Entry;
		scenes?: Snippet;
		showScenes?: boolean;
		onScenes?: (open: boolean) => void;
		publicReferences?: boolean;
		membersOnly?: boolean;
	} = $props();

	const sheet = $derived(card.sheet);
	const record = $derived(!membersOnly && 'cid' in card ? card : undefined);
	const privatePortrait = $derived(membersOnly && !('cid' in card) ? card.portrait : undefined);

	const answers = $derived(
		sheet?.fields?.flatMap(({ id, label, kind }) => {
			const value = sheet?.answers?.find((answer) => answer.id === id)?.value.join('\n');

			return value ? [{ id, label, kind, value }] : [];
		})
	);

	const story = $derived(answers?.filter(({ kind }) => kind === 'long') ?? []);
	const facts = $derived(answers?.filter(({ kind }) => kind !== 'long') ?? []);

	const tabs = [
		['Biography', 'history_edu'],
		['Relationships', 'diversity_3'],
		['Scenes', 'forum']
	] as const;

	let selected = $state<string>();
	const tab = $derived(selected ?? (showScenes ? 'Scenes' : 'Biography'));
	let details = $state(false);

	$effect(() => onScenes?.(tab === 'Scenes'));
</script>

<svelte:head
	>{#if record}<title>{card.name} · Characters · Motet</title>{/if}</svelte:head
>

{#snippet prose(text: string)}
	<p dir="auto">
		{#if !membersOnly && (record || publicReferences)}<Inline {text} />{:else}{text}{/if}
	</p>
{/snippet}

{#snippet fact(label: string, value?: string)}
	{#if value}
		<div class="m-datalist__item m-datalist__item--variant_stacked">
			<dt dir="auto" class="m-datalist__label m-datalist__label--variant_stacked">{label}</dt>
			<dd class="m-datalist__value m-datalist__value--variant_stacked" dir="auto">{value}</dd>
		</div>
	{/if}
{/snippet}

<div class="m-world__layout">
	<article>
		<header>
			{#if !membersOnly || privatePortrait}
				<div class="portrait m-ornamented">
					<div>
						{#if privatePortrait}
							<MemberPortrait portrait={privatePortrait} />
						{:else if !membersOnly}
							<CharacterMark name={card.name} src={portrait ?? portraitUrl(author, record)} />
						{/if}
					</div>
				</div>
			{/if}
			<div class="headline">
				<div class="identity">
					<svelte:element this={record ? 'h1' : 'h4'} dir="auto" class="title"
						>{card.name}</svelte:element
					>
					{#if sheet?.epithet}<p dir="auto">{sheet.epithet}</p>{/if}
					<div class="buttons">
						{#if sheet?.affiliation}
							<span class="m-chip m-chip--kind_fact"
								><span class="m-icon" aria-hidden="true">flag</span><bdi>{sheet.affiliation}</bdi
								></span
							>
						{/if}
						<span class="m-chip m-chip--kind_fact"
							><span class="m-icon" aria-hidden="true">{membersOnly ? 'lock' : 'public'}</span
							>{membersOnly ? 'Members only' : 'Public'}</span
						>
					</div>
				</div>
				{#if record}<div class="buttons tools">
						{@render children?.()}
						<button
							class="m-button m-button--variant_text"
							type="button"
							aria-expanded={details}
							aria-controls="character-pin"
							onclick={() => (details = !details)}
						>
							<span aria-hidden="true" class="m-icon">data_object</span>{details
								? 'Hide record'
								: 'View record'}
						</button>
					</div>{/if}
			</div>
		</header>
		{#if record}<div hidden={!details} id="character-pin">
				<dl class="m-datalist__root m-datalist__root--variant_stacked">
					{@render fact('Address', record.uri)}
					{@render fact('Version', record.cid)}
					{@render fact('Created', record.createdAt)}
				</dl>
			</div>{/if}
		{#if !sheet?.fields || scenes}
			<nav class="m-tabs__root" aria-label="Character">
				{#each tabs as [label, icon] (label)}
					{#if (label !== 'Scenes' || scenes) && (label !== 'Relationships' || !sheet?.fields)}
						<button
							class="m-tabs__tab"
							type="button"
							aria-current={tab === label ? 'page' : undefined}
							onclick={() => (selected = label)}
						>
							<span class="m-icon" aria-hidden="true">{icon}</span>{label}
						</button>
					{/if}
				{/each}
			</nav>
		{/if}
		{#if tab === 'Scenes' && scenes}
			{@render scenes()}
		{:else if tab === 'Relationships' && !sheet?.fields}
			{#if sheet?.relationships}
				<div class="m-prose">{@render prose(sheet.relationships)}</div>
			{:else}<p class="empty">No relationships listed.</p>{/if}
		{:else if card.summary || sheet?.appearance || sheet?.motive || story.length}
			<div class="m-prose m-prose--lead">
				{#if card.summary}{@render prose(card.summary)}{/if}
				{#if sheet?.appearance}<h2>Appearance</h2>
					{@render prose(sheet.appearance)}{/if}
				{#if sheet?.motive}<h2>Motivation</h2>
					{@render prose(sheet.motive)}{/if}
				{#each story as { id, label, value } (id)}
					<h2 dir="auto">{label}</h2>
					{@render prose(value)}
				{/each}
			</div>
		{:else if !facts.length}
			<p class="empty">No biography yet.</p>
		{/if}
	</article>
	<aside class="m-world__rail" aria-label="Facts">
		<dl class="m-datalist__root m-datalist__root--variant_stacked">
			{@render fact('From', sheet?.homeland)}
			{@render fact('Age', sheet?.age)}
			{@render fact('Traits', sheet?.traits)}
			{#each facts as { id, label, value } (id)}
				{@render fact(label, value)}
			{/each}
			{#if entry}
				{@render fact('In play since', entry.firstAt?.slice(0, 10))}
				{@render fact(
					'Posts',
					entry.lastAt ? `${entry.posts}, last ${entry.lastAt.slice(0, 10)}` : String(entry.posts)
				)}
			{:else if record}
				{@render fact('Created', record.createdAt.slice(0, 10))}
			{/if}
		</dl>
		<div class="credit">
			<h2>Played by</h2>
			<div class="account">
				<span class="m-avatar m-avatar--kind_account m-avatar--size_sm" aria-hidden="true"
					>{Array.from(
						(entry?.displayName || player).replace(/^@/, '').trim()
					)[0]?.toUpperCase()}</span
				>
				<div>
					{#if record}
						<a href={resolve('/profile/[author]', { author: encodeURIComponent(author) })}
							><bdi>{entry?.displayName || player}</bdi></a
						>
						{#if entry?.displayName}<bdi>{player}</bdi>{/if}
					{:else}<bdi>{player}</bdi>{/if}
				</div>
			</div>
			{#if actor && actor !== author}
				<div class="buttons">
					<ReportDialog {actor} subject={author} handle={entry?.handle} />
					<AccountSafety {actor} subject={author} />
				</div>
			{/if}
		</div>
	</aside>
</div>

<style>
	.m-world__layout {
		row-gap: 24px;
		overflow-wrap: anywhere;
	}
	article,
	aside.m-world__rail,
	.headline,
	.identity,
	.credit {
		display: flex;
		flex-direction: column;
		min-width: 0;
		gap: 24px;
	}
	header,
	.buttons,
	.account {
		display: flex;
		gap: 24px;
		align-items: flex-end;
		flex-wrap: wrap;
	}
	.portrait {
		flex: 0 0 200px;
		aspect-ratio: 3/4;
		max-width: 100%;
		padding: 8px;
		background: var(--surface-raised);
		border: var(--border-width, 1px) solid var(--frame-line, var(--line));
		border-radius: var(--frame-radius, var(--radius-lg));
		corner-shape: var(--frame-shape, var(--corner-shape));
		box-shadow: var(--elevation-2), var(--edge-light);
	}
	.portrait div {
		position: relative;
		width: 100%;
		height: 100%;
		overflow: hidden;
		border-radius: var(--radius-md);
	}
	.headline {
		flex: 1 1 300px;
		gap: 12px;
	}
	.identity {
		gap: 10px;
	}
	.title {
		margin: 0;
		font: var(--display-weight, 600) calc(40px * var(--display-adjust, 1))/1.05
			var(--font-name, var(--font-display));
		text-transform: var(--display-case);
		letter-spacing: var(--display-tracking);
		text-wrap: balance;
	}
	.headline p,
	.empty {
		margin: 0;
		font-size: 16px;
		color: var(--ink-muted);
	}
	.buttons {
		gap: 8px;
		align-items: center;
	}
	.m-chip {
		min-width: 0;
		max-width: 100%;
		white-space: normal;
	}
	#character-pin {
		background: var(--surface-quiet);
		padding: 16px;
		border-radius: var(--radius-md);
		user-select: all;
	}
	nav {
		margin-inline: -12px;
	}
	nav button {
		cursor: pointer;
		background: none;
		border: 0;
	}
	dd,
	.m-prose p {
		white-space: pre-wrap;
	}
	.m-prose h2 {
		margin: 1.2em 0 0.3em;
		font: var(--display-weight, 600) calc(21px * var(--display-adjust, 1))/1.2 var(--font-display);
		text-transform: var(--display-case);
		letter-spacing: var(--display-tracking);
	}
	.m-prose h2:first-child {
		margin-top: 0;
	}
	aside.m-world__rail {
		gap: 20px;
	}
	dl {
		margin: 0;
	}
	.credit {
		gap: 8px;
	}
	.credit h2 {
		margin: 0;
		font: 600 13px/18px var(--font-ui);
		color: var(--ink-muted);
	}
	.account {
		gap: 10px;
		align-items: center;
		flex-wrap: nowrap;
	}
	.account div {
		display: grid;
		min-width: 0;
		font: var(--text-ui-body);
	}
	.account a {
		font-weight: 600;
	}
	.account a + bdi {
		font-size: 12.5px;
		color: var(--ink-muted);
	}
	@container (max-width: 820px) {
		.m-world__layout {
			grid-template-columns: minmax(0, 1fr);
		}
	}
	@container (max-width: 540px) {
		header {
			align-items: center;
			gap: 16px;
		}
		.headline {
			display: contents;
		}
		.identity {
			flex: 1 1 150px;
		}
		.tools {
			flex-basis: 100%;
		}
		.title {
			font-size: calc(28px * var(--name-adjust, 1));
		}
		nav {
			overflow-x: auto;
			margin-inline: 0;
		}
		.buttons {
			gap: 4px;
		}
		.portrait {
			flex-basis: min(32%, 132px);
		}
		nav button {
			padding-inline: 8px;
		}
	}
</style>
