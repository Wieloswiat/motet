<script lang="ts">
	import {
		at_motet_pilot_getrecordversion as version,
		at_motet_pilot_post as post
	} from '@motet/lexicons';
	import { recordObject } from './reading.js';
	import { query } from '#lib/api.js';
	import { isString } from '#lib/text.js';
	import { clearOnLeave } from './api.js';

	let { uri, cid }: { uri: string; cid: string } = $props();
	let body = $state<string>();
	let busy = $state(false);
	let failed = $state(false);
	const signal = clearOnLeave(() => (body = undefined));

	async function show() {
		if (busy || signal.aborted) return;
		busy = true;
		failed = false;

		try {
			const exact = await query<version.GetRecordVersionOutput>(
				(url, init) =>
					fetch(url, {
						...init,
						cache: 'no-store',
						mode: 'same-origin',
						redirect: 'error',
						signal: AbortSignal.any([signal, AbortSignal.timeout(15000)])
					}),
				version.GetRecordVersionNsid,
				{ uri, cid }
			);

			if (signal.aborted) return;
			const { value } = exact;

			if (
				exact.uri !== uri ||
				exact.cid !== cid ||
				!recordObject(value) ||
				!('$type' in value) ||
				value.$type !== post.PostNsid ||
				!('body' in value) ||
				!isString(value.body)
			)
				throw new Error('Wrong version');
			body = value.body;
		} catch {
			failed = true;
		} finally {
			busy = false;
		}
	}
</script>

{#if body !== undefined}
	<p dir="auto">{body}</p>
	<button
		class="m-button m-button--variant_text m-button--size_sm"
		type="button"
		onclick={() => (body = undefined)}>Hide post text</button
	>
{:else}
	<button
		class="m-button m-button--variant_outline m-button--size_sm"
		type="button"
		disabled={busy}
		onclick={show}
		><span class="m-icon" aria-hidden="true">history</span>{busy
			? 'Checking…'
			: 'Read reported version'}</button
	>
	{#if failed}<span role="alert">Couldn’t load that public version.</span>{/if}
{/if}

<style>
	p {
		white-space: pre-wrap;
		overflow-wrap: anywhere;
		font: 16px/1.5 var(--font-reading);
		margin: 0;
	}
</style>
