<script lang="ts">
	import SafePost from '#lib/moderation/SafePost.svelte';
	import SafetyReader from '#lib/moderation/SafetyReader.svelte';
	import CharacterSheet from '../../../CharacterSheet.svelte';
	import { ownerSheet } from '../../../context.js';
	import { sheetText } from '../../../safety.js';
	import SheetBody from '../../../SheetBody.svelte';
	import CopyCardLink from '../../CopyCardLink.svelte';
	import type { PageData } from './$types';

	let { data }: { data: Pick<PageData, 'author' | 'card' | 'session'> } = $props();
	const actor = $derived(data.session?.did);
</script>

<CharacterSheet>
	{#key JSON.stringify([actor, data.card.uri])}
		<SafetyReader {actor} page={data.card}>
			<SafePost author={data.author} text={actor ? sheetText(data.card) : ''}>
				<SheetBody card={data.card} player={data.author} author={data.author} {actor}>
					{#if actor === data.author}
						<a
							class="m-button m-button--variant_tonal"
							data-sveltekit-preload-data="false"
							href={ownerSheet(data.author, data.card.rkey)}
						>
							<span aria-hidden="true" class="m-icon">edit</span>Manage card
						</a>
					{/if}
					<CopyCardLink author={data.author} card={data.card} />
				</SheetBody>
			</SafePost>
		</SafetyReader>
	{/key}
</CharacterSheet>
