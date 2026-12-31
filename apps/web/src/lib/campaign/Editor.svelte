<script lang="ts">
	import FormatPages from '#lib/lore/FormatPages.svelte';
	import { byteLength } from '#lib/text.js';
	import type { Content, Entry } from './api.js';
	import { blockedLinks, prepare, problem, scheduled, type Draft } from './draft.js';
	import { deviceZone } from './schedule.js';

	let {
		draft = $bindable(),
		entries,
		locked,
		dirty,
		onsave,
		oncancel
	}: {
		draft: Draft;
		entries: Entry[];
		locked: boolean;
		dirty: boolean;
		onsave: (content: Content) => void;
		oncancel: () => void;
	} = $props();

	const kind = $derived(draft.value.kind);
	const id = $props.id();

	const titles = $derived(
		new Map(entries.map(({ id, content }) => [id, `${content.title} · ${content.kind}`]))
	);

	const blocked = $derived(blockedLinks(draft, entries));

	const available = $derived(
		kind === 'announcement'
			? []
			: entries.flatMap(({ id, content }) =>
					content.kind === 'announcement' || blocked.has(id) || draft.value.links.includes(id)
						? []
						: [id]
				)
	);

	const start = $derived(scheduled(draft.time, draft.value.startsAt));
	const bytes = $derived(byteLength(draft.value.body));
	let issue = $state('');

	function save(event: SubmitEvent) {
		event.preventDefault();

		if (locked || !dirty) return;
		const content = prepare(draft);
		issue = content.links.some((link) => blocked.has(link))
			? 'Remove links to journals that link back to this entry.'
			: problem(content, titles);

		if (!issue) onsave(content);
	}
</script>

<form
	method="post"
	autocomplete="off"
	spellcheck="false"
	onsubmit={save}
	oninput={() => (issue = '')}
>
	<h2>{draft.id ? 'Edit' : 'New'} {kind === 'note' ? 'GM note' : kind}</h2>
	{#if kind === 'note'}
		<p>The owner and all current and future Lore editors can read this note.</p>
	{:else}
		<p>
			All World members can read this {kind}.{kind === 'announcement'
				? ' It won’t appear publicly or send email.'
				: ''}
		</p>
	{/if}
	<fieldset>
		<label class="m-field__root"
			><span class="m-field__label">Title</span>
			<span class="m-input__root"
				><input
					class="m-input__control"
					maxlength="240"
					required
					readonly={locked}
					bind:value={draft.value.title}
				/></span
			>
		</label>
		{#if kind === 'relationship'}
			<div class="line">
				<label class="m-field__root"
					><span class="m-field__label">From</span>
					<span class="m-input__root"
						><input
							class="m-input__control"
							maxlength="120"
							required
							readonly={locked}
							bind:value={draft.value.fromName}
						/></span
					></label
				>
				<label class="m-field__root"
					><span class="m-field__label">To</span>
					<span class="m-input__root"
						><input
							class="m-input__control"
							maxlength="120"
							required
							readonly={locked}
							bind:value={draft.value.toName}
						/></span
					></label
				>
			</div>
		{/if}
		{#if kind === 'session'}
			<label class="m-field__root"
				><span class="m-field__label">Starts at (device time)</span>
				<span class="m-input__root"
					><input
						class="m-input__control"
						type="datetime-local"
						aria-describedby="{id}-zone"
						max="9999-12-31T23:59"
						required
						readonly={locked}
						bind:value={draft.time}
					/></span
				>
			</label>
			<p id="{id}-zone" class="m-field__help">Device time zone: {deviceZone()}</p>
			{#if start}<p>Shared start: <time datetime={start}>{start.replace('T', ' ')}</time></p>{/if}
			{#if draft.id && start !== draft.value.startsAt}<p role="status">
					Changing the start clears everyone’s RSVP.
				</p>{/if}
		{:else if kind === 'announcement'}
			<label class="m-checkbox__root">
				<input
					class="m-checkbox__control"
					type="checkbox"
					bind:checked={draft.value.pinned}
					disabled={locked}
				/>
				<span class="m-checkbox__text">
					<span class="m-checkbox__label">Pin announcement</span>
					<span class="m-field__help"
						>Members can check the three most recently updated pins on Overview. Older pins stay in
						Campaign and can reappear when you unpin a newer one.</span
					>
				</span>
			</label>
		{:else}
			<label class="m-field__root"
				><span class="m-field__label">Date{kind === 'event' ? '' : ' (optional)'}</span>
				<span class="m-input__root"
					><input
						class="m-input__control"
						type="date"
						max="9999-12-31"
						required={kind === 'event'}
						readonly={locked}
						bind:value={draft.value.date}
					/></span
				>
			</label>
		{/if}
		<label class="m-field__root"
			><span class="m-field__label">Text</span>
			<span class="m-textarea__root"
				><textarea
					class="m-textarea__control m-textarea__control--face_reading"
					rows="8"
					style="--rows:8"
					maxlength="8192"
					readonly={locked}
					bind:value={draft.value.body}></textarea></span
			></label
		>
		<span class="m-meta">{bytes} / 8,192 bytes</span>
		{#if kind === 'announcement'}<p class="m-field__help">
				Plain text only. Links and images won’t open.
			</p>{/if}
		{#if !locked && available.length && draft.value.links.length < 8}
			<FormatPages
				label="Related entries"
				empty="Add link"
				choices={available}
				{titles}
				onpick={(id) => {
					if (id) draft.value.links.push(id);
				}}
			/>
		{/if}
		{#if draft.value.links.length}
			<div class="line">
				{#each draft.value.links as id (id)}
					{@const title = titles.get(id) ?? 'Unavailable'}
					<button
						class="m-chip m-chip--kind_fact"
						type="button"
						disabled={locked}
						aria-label={`Remove link to ${title}`}
						onclick={() => (draft.value.links = draft.value.links.filter((item) => item !== id))}
						><bdi>{title}</bdi><span class="m-icon" aria-hidden="true">close</span></button
					>
				{/each}
			</div>
		{/if}
	</fieldset>
	{#if issue}<p role="alert">{issue}</p>{/if}
	<div class="line">
		<button class="m-button m-button--variant_outline" type="button" onclick={oncancel}
			>Cancel</button
		>
		{#if !locked}<button class="m-button m-button--variant_filled" type="submit" disabled={!dirty}
				>Save {kind}</button
			>{/if}
	</div>
</form>

<style>
	form,
	fieldset {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 12px;
		min-width: 0;
		padding: 0;
		border: 0;
		margin: 0;
	}
	form {
		max-width: 680px;
	}
	h2 {
		font: 600 22px/28px var(--font-ui);
	}
	input[type='datetime-local']::-webkit-calendar-picker-indicator {
		display: block;
		cursor: pointer;
	}
	.line {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
	}
	.line label {
		flex: 1 1 200px;
		min-width: 0;
	}
	.m-chip {
		height: auto;
		max-width: 100%;
		white-space: normal;
	}
</style>
