<script lang="ts">
	import ReportForm from './ReportForm.svelte';

	let {
		actor,
		subject,
		post,
		handle
	}: {
		actor: string;
		subject: string;
		post?: { uri: string; cid: string; excerpt?: string };
		handle?: string;
	} = $props();

	const target = $derived(JSON.stringify([actor, subject, post?.uri, post?.cid]));
	let open = $state('');
</script>

{#if actor && subject && actor !== subject}
	<button
		class="m-button m-button--variant_text m-button--size_sm"
		type="button"
		aria-haspopup="dialog"
		onclick={() => (open = target)}
	>
		<span class="m-icon" aria-hidden="true">report</span>{post ? 'Report post' : 'Report account'}
	</button>
	{#if open === target}
		<ReportForm {actor} {subject} {post} {handle} close={() => (open = '')} />
	{/if}
{/if}
