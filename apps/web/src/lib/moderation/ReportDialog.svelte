<script lang="ts">
	import type { ReportTarget } from './api.js';
	import ReportForm from './ReportForm.svelte';

	let {
		actor,
		subject,
		post,
		handle,
		privateRevision,
		onreport
	}: ReportTarget & {
		privateRevision?: string;
		onreport?: (target: ReportTarget) => void;
	} = $props();

	const target = $derived(JSON.stringify([actor, subject, post?.uri, post?.cid, privateRevision]));
	let open = $state('');
</script>

{#if actor && subject && actor !== subject && !(privateRevision && post)}
	<button
		class="m-button m-button--variant_text m-button--size_sm"
		type="button"
		aria-haspopup="dialog"
		onclick={(event) => {
			if (!event.currentTarget.isConnected || document.hidden) return;
			if (onreport) onreport({ actor, subject, post, handle });
			else open = target;
		}}
	>
		<span class="m-icon" aria-hidden="true">report</span>{post ? 'Report post' : 'Report account'}
	</button>
	{#if open === target}
		<ReportForm {actor} {subject} {post} {handle} {privateRevision} close={() => (open = '')} />
	{/if}
{/if}
