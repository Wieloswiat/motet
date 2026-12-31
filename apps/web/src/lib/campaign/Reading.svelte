<script lang="ts">
	import Article from '#lib/lore/Article.svelte';
	import { article } from '#lib/lore/article.js';
	import { localPreferences } from '#lib/motet/local-preferences.svelte.js';
	import { writable, type Book, type Entry } from './api.js';
	import { answers, deviceZone } from './schedule.js';

	let {
		book,
		entry,
		onopen,
		onback,
		onedit,
		ondelete,
		onanswer
	}: {
		book: Book;
		entry: Entry;
		onopen: (id: string) => void;
		onback: () => void;
		onedit: () => void;
		ondelete: () => void;
		onanswer: (answer: string) => void;
	} = $props();

	const prefs = localPreferences();
	const item = $derived(entry.content);
	const incoming = $derived(book.entries.filter((other) => other.content.links.includes(entry.id)));

	const mine = $derived(entry.attendance.find((rsvp) => rsvp.member === book.actor)?.answer);
</script>

{#snippet related(label: string, entries: Entry[])}
	{#if entries.length}
		<section aria-label={label}>
			<h3>{label}</h3>
			<div class="line">
				{#each entries as other (other.id)}
					<button class="m-chip m-chip--kind_fact" type="button" onclick={() => onopen(other.id)}
						><bdi>{other.content.title}</bdi></button
					>
				{/each}
			</div>
		</section>
	{/if}
{/snippet}

<article>
	<div class="line">
		<button class="m-button m-button--variant_text m-button--size_sm" type="button" onclick={onback}
			><span class="m-icon" aria-hidden="true">arrow_back</span>Back</button
		>
		<span class="m-meta"
			>{item.pinned ? 'Pinned announcement' : item.kind}{item.date ? ` · ${item.date}` : ''}</span
		>
	</div>
	<h2 class="m-flanked" dir="auto">{item.title}</h2>
	{#if item.fromName}<p><bdi>{item.fromName}</bdi> → <bdi>{item.toName}</bdi></p>{/if}
	<div class="line">
		<span class="m-meta">By {entry.author === book.actor ? 'you' : entry.author}</span>
		{#if writable(book, item.kind, entry.author)}
			<button
				type="button"
				class="m-button m-button--variant_text m-button--size_sm"
				onclick={onedit}>Edit {item.kind}</button
			>
		{/if}
		{#if writable(book, item.kind, entry.author, true)}
			<button
				type="button"
				class="m-button m-button--variant_text m-button--size_sm"
				onclick={ondelete}
				disabled={!!incoming.length}>Delete {item.kind}</button
			>
		{/if}
	</div>
	{#if incoming.length && writable(book, item.kind, entry.author, true)}<p class="m-field__help">
			Remove links from the entries under “Mentioned in” before deleting this {item.kind}.
		</p>{/if}
	{#if item.startsAt}
		<time datetime={item.startsAt}
			><strong>{prefs.dateLabel(item.startsAt)}</strong> ({prefs.current.zone || deviceZone()})<br
			/>Scheduled for {item.startsAt.replace('T', ' ')}</time
		>
		<section aria-label="Attendance">
			<h3>RSVP</h3>
			<p>World members can see your answer.</p>
			{#if !book.archived}
				<div class="line">
					{#each answers as [answer, label] (answer)}
						<button
							type="button"
							class="m-button m-button--size_sm"
							class:m-button--variant_filled={mine === answer}
							class:m-button--variant_outline={mine !== answer}
							aria-pressed={mine === answer}
							onclick={() => {
								if (mine !== answer) onanswer(answer);
							}}>{label}</button
						>
					{/each}
					{#if mine}<button
							type="button"
							class="m-button m-button--variant_text m-button--size_sm"
							onclick={() => onanswer('clear')}>Clear RSVP</button
						>{/if}
				</div>
			{/if}
			{#each answers as [answer, label] (answer)}
				{@const group = entry.attendance.filter((rsvp) => rsvp.answer === answer)}
				{#if group.length}<p>
						<strong>{label} ({group.length}):</strong>
						{group.map(({ member }) => (member === book.actor ? 'You' : member)).join(', ')}
					</p>{/if}
			{/each}
			{#if !entry.attendance.length}<p>No replies yet.</p>{/if}
		</section>
	{/if}
	{#if item.kind === 'announcement'}
		<p class="announcement" dir="auto" translate="no">{item.body}</p>
	{:else if item.body}<Article blocks={article(item.body)} links={false} />{/if}
	{@render related(
		'Related entries',
		book.entries.filter((other) => item.links.includes(other.id))
	)}
	{@render related('Mentioned in', incoming)}
</article>

<style>
	article,
	section {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 14px;
	}
	.announcement {
		white-space: pre-wrap;
		font: var(--text-read-small);
	}
	article {
		max-width: 760px;
	}
	section {
		gap: 8px;
	}
	h2 {
		font: var(--display-weight) calc(34px * var(--display-adjust, 1))/1.15 var(--font-display);
		letter-spacing: var(--display-tracking);
		text-transform: var(--display-case);
		text-wrap: balance;
	}
	h3 {
		font: var(--text-ui-label);
		color: var(--ink-muted);
	}
	.line {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 8px;
	}
	.m-meta,
	.m-chip {
		white-space: normal;
		max-width: 100%;
		height: auto;
	}
</style>
