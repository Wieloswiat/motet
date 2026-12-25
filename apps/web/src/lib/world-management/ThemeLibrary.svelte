<script lang="ts">
	import type {
		at_motet_pilot_savetheme as saving,
		at_motet_pilot_worlddefs as defs
	} from '@motet/lexicons';
	import { onMount, tick, type Snippet } from 'svelte';
	import { XrpcError } from '#lib/api.js';
	import RenewSession from '#lib/components/RenewSession.svelte';
	import { sameTheme, themeName } from '#lib/motet/theme.js';
	import { listThemes, removeTheme, saveTheme, type SavedTheme } from '#lib/themes.js';
	import { nextTid } from '#lib/tid.js';

	let {
		actor,
		theme,
		choose,
		tile
	}: {
		actor: string;
		theme: defs.Theme | undefined;
		choose: (theme: defs.Theme) => void;
		tile: Snippet<[string, defs.Theme]>;
	} = $props();

	const id = $props.id();
	const controller = new AbortController();
	const { signal } = controller;
	let entries = $state.raw<SavedTheme[]>([]);
	let cursor = $state<string>();
	let failed = $state(false);
	let source = $state<string>();
	let busy = $state(false);
	let naming = $state(false);
	let name = $state('');
	let field = $state<HTMLInputElement>();
	let issue = $state('');
	let renew = $state(false);
	let attempt: saving.SaveThemeInput | undefined;
	const current = $derived(entries.find((entry) => sameTheme(entry.theme, theme)));
	const edited = $derived(!current && themeName(theme) === 'Custom');

	// Only edits that started from a saved theme may replace it.
	const origin = $derived(edited ? entries.find(({ uri }) => uri === source) : undefined);

	$effect(() => {
		if (!edited) source = current?.uri;
	});

	async function load() {
		failed = false;

		try {
			const page = await listThemes(actor, cursor, signal);

			if (signal.aborted) return;
			const known = new Set(entries.map(({ uri }) => uri));
			entries = [...entries, ...page.themes.filter(({ uri }) => !known.has(uri))];
			cursor = page.cursor;
		} catch {
			if (!signal.aborted) failed = true;
		}
	}

	async function run(action: () => Promise<void>) {
		if (busy) return;
		busy = true;
		issue = '';

		try {
			await action();
		} catch (error) {
			if (signal.aborted) return;
			const code = error instanceof XrpcError ? error.error : '';

			if (code === 'OAuthSessionRequired') renew = true;
			else if (code === 'RecordConflict')
				issue = 'This theme changed in another tab. Reload the page to see the latest version.';
			else if (code === 'InvalidRequest') issue = 'Check the name and colours, then try again.';
			else issue = 'We couldn’t confirm the change. Try again.';
		} finally {
			if (!signal.aborted) busy = false;
		}
	}

	function save(label: string, replaced?: SavedTheme) {
		const draft = $state.snapshot(theme);

		if (!label || !draft) return;

		return run(async () => {
			// Keep the key after a lost reply, or a retry would save a second copy.
			if (
				!attempt ||
				attempt.name !== label ||
				attempt.cid !== replaced?.cid ||
				!sameTheme(attempt.theme, draft)
			)
				attempt = {
					rkey: replaced?.uri.split('/').at(-1) ?? nextTid(),
					cid: replaced?.cid,
					name: label,
					theme: draft
				};
			const entry = await saveTheme(actor, attempt, signal);

			if (signal.aborted) return;
			attempt = undefined;
			naming = false;
			entries = [entry, ...entries.filter(({ uri }) => uri !== entry.uri)];
		});
	}

	function remove(entry: SavedTheme) {
		if (!window.confirm(`Delete “${entry.name}”? Worlds that use it keep their copy.`)) return;

		return run(async () => {
			await removeTheme(actor, entry, signal);

			if (!signal.aborted) entries = entries.filter(({ uri }) => uri !== entry.uri);
		});
	}

	async function startNaming() {
		naming = true;
		name = '';
		await tick();
		field?.focus();
	}

	onMount(() => {
		void load();

		return () => controller.abort();
	});
</script>

{#if entries.length || edited || failed}
	<fieldset aria-busy={busy}>
		<legend class="m-field__label">Your themes</legend>
		{#if entries.length}
			<div class="m-theme-tiles">
				{#each entries as entry (entry.uri)}
					<label>
						<input
							type="radio"
							name={id}
							checked={entry === current}
							onchange={() => choose(entry.theme)}
						/>
						{@render tile(entry.name, entry.theme)}
					</label>
				{/each}
			</div>
		{/if}
		{#if failed}<p role="status">Your themes couldn’t load.</p>{/if}
		{#if renew}
			<p role="alert">
				Saving themes needs your account provider’s permission. This leaves the page, so save your
				World first.
			</p>
			<div><RenewSession {actor} /></div>
		{:else if naming && edited}
			<div class="row">
				<label class="m-field__root">
					<span class="m-field__label">Theme name</span>
					<span class="m-input__root"
						><input
							class="m-input__control"
							maxlength="64"
							bind:this={field}
							bind:value={name}
							onkeydown={(event) => {
								if (event.key !== 'Enter') return;
								// This sits inside the World form. Enter must not publish the World.
								event.preventDefault();
								void save(name.trim());
							}}
						/></span
					>
				</label>
				<button
					class="m-button m-button--variant_filled"
					type="button"
					disabled={busy || !name.trim()}
					onclick={() => save(name.trim())}>Save theme</button
				>
				<button
					class="m-button m-button--variant_text"
					type="button"
					disabled={busy}
					onclick={() => (naming = false)}>Cancel</button
				>
			</div>
			<p class="m-field__help">Saved themes are public in your account.</p>
		{:else}
			<div class="row">
				{#if origin}<button
						class="m-button m-button--variant_tonal m-button--size_sm"
						type="button"
						disabled={busy}
						onclick={() => save(origin.name, origin)}>Update <bdi>{origin.name}</bdi></button
					>{/if}
				{#if edited}<button
						class="m-button m-button--variant_outline m-button--size_sm"
						type="button"
						disabled={busy}
						onclick={startNaming}>Save as new theme</button
					>{/if}
				{#if current}<button
						class="m-button m-button--variant_text m-button--tone_danger m-button--size_sm"
						type="button"
						disabled={busy}
						onclick={() => remove(current)}>Delete <bdi>{current.name}</bdi></button
					>{/if}
				{#if failed || cursor}<button
						class="m-button m-button--variant_text m-button--size_sm"
						type="button"
						onclick={load}>{failed ? 'Try again' : 'Show more'}</button
					>{/if}
			</div>
		{/if}
		{#if issue}<p role="alert">{issue}</p>{/if}
	</fieldset>
{/if}

<style>
	fieldset {
		display: grid;
		grid-template-columns: minmax(0, 1fr);
		gap: 8px;
		border: 0;
		margin: 0;
		padding: 0;
		min-width: 0;
		overflow-wrap: anywhere;
	}
	.row {
		display: flex;
		flex-wrap: wrap;
		align-items: end;
		gap: 8px;
	}
	p {
		margin: 0;
	}
	[role='alert'] {
		color: var(--danger-ink);
	}
</style>
