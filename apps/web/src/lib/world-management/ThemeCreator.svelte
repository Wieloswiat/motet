<script lang="ts">
	import type { at_motet_pilot_worlddefs as defs } from '@motet/lexicons';
	import { onMount } from 'svelte';
	import { fields } from '#lib/motet/theme-advanced.js';
	import { recordTheme, themeRecord } from '#lib/motet/theme.js';
	import { isString } from '#lib/text.js';

	let {
		theme,
		title,
		draft,
		dirty = $bindable(false),
		finish
	}: {
		theme?: defs.Theme;
		title?: string;
		draft?: defs.Theme;
		dirty?: boolean;
		finish: (edited?: defs.Theme) => void;
	} = $props();

	const channel = 'motet-theme-v2';
	let dialog: HTMLDialogElement;
	let frame: HTMLIFrameElement;
	let loading = $state(true);
	let issue = $state('');

	function cancel() {
		if (!dirty || window.confirm('Discard your changes in Theme Creator?')) finish();
	}

	const id = crypto.randomUUID();

	interface PauseRequest {
		id: string;
		draft?: unknown;
	}

	export function pause() {
		const detail: PauseRequest = { id };

		if (frame.contentDocument)
			frame.contentWindow?.dispatchEvent(new CustomEvent('motet:pause-theme', { detail }));

		// Clone into this realm and apply the same allowlist as Apply. Never keep a frame reference.
		const saved = structuredClone(detail.draft);

		if (!fields(saved)) return { draft, incomplete: dirty && !loading };

		const edited =
			saved.changed && isString(saved.basedOn)
				? recordTheme(saved.record, saved.basedOn)
				: undefined;

		return {
			draft: edited,
			incomplete: saved.incomplete === true || (saved.changed === true && !edited)
		};
	}

	onMount(() => {
		const controller = new AbortController();
		const { signal } = controller;

		const timeout = window.setTimeout(() => {
			if (loading) issue = 'Theme Creator hasn’t loaded. Close it and try again.';
		}, 15000);

		let initialized = false;

		function receive(event: MessageEvent<unknown>) {
			const target = frame.contentWindow;

			if (!target || event.source !== target || event.origin !== location.origin) return;
			const data = event.data;

			if (!fields(data) || data.channel !== channel) return;

			if (data.type === 'ready' && !initialized) {
				initialized = true;
				target.postMessage(
					{
						channel,
						type: 'init',
						id,
						title: title ?? '',
						canPause: title === undefined,
						draft: draft && { record: $state.snapshot(themeRecord(draft)), basedOn: draft.preset },
						record: $state.snapshot(themeRecord(theme)),
						basedOn: theme?.preset ?? 'motet'
					},
					location.origin
				);

				return;
			}

			if (!initialized || data.id !== id) return;

			if (data.type === 'error') {
				issue = 'Could not open this theme. The draft is unchanged.';
			} else if (data.type === 'dirty' && (data.dirty === true || data.dirty === false)) {
				dirty = data.dirty;
				loading = false;
				issue = '';
			} else if (data.type === 'cancel') cancel();
			else if (!loading && data.type === 'apply') {
				const edited = recordTheme(
					data.record,
					isString(data.basedOn) ? data.basedOn : theme?.preset
				);

				if (edited) finish(edited);
				else issue = 'Could not apply these settings. Check the theme and try again.';
			}
		}

		// Stop sharing even the preview title when the account leaves this page.
		function leave() {
			controller.abort();
			finish();
		}

		window.addEventListener('message', receive, { signal });
		window.addEventListener('motet:stale-account', leave, { signal });
		window.addEventListener('motet:leaving-account', leave, { signal });
		window.addEventListener('pagehide', leave, { signal });
		dialog.showModal();
		frame.src = '/theme-creator/index.html?motet=world';

		return () => {
			controller.abort();
			window.clearTimeout(timeout);
			dialog.close();
		};
	});
</script>

<dialog
	bind:this={dialog}
	aria-label="Theme Creator"
	oncancel={(event) => {
		event.preventDefault();
		cancel();
	}}
>
	{#if loading || issue}
		<div class="status">
			{#if issue}<span role="alert">{issue}</span>{:else}<span role="status"
					>Opening Theme Creator…</span
				>{/if}
			<button class="m-button m-button--variant_text" type="button" onclick={cancel}>Close</button>
		</div>
	{/if}
	<iframe title="Theme Creator" bind:this={frame} referrerpolicy="no-referrer"></iframe>
</dialog>

<style>
	dialog {
		position: fixed;
		inset: 0;
		margin: 0;
		max-width: none;
		max-height: none;
		width: 100%;
		height: 100dvh;
		border: 0;
		padding: 0;
		color: var(--ink);
		background: var(--canvas);
	}
	dialog[open] {
		display: flex;
		flex-direction: column;
	}
	.status {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 16px;
		padding: 4px 16px;
	}
	iframe {
		width: 100%;
		flex: 1;
		min-height: 0;
		border: 0;
	}
</style>
