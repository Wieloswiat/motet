<script lang="ts">
	let { body, language }: { body: string; language: string } = $props();
	const words = $derived(new Intl.Segmenter(language || undefined, { granularity: 'word' }));

	const count = $derived.by(() => {
		let total = 0;

		for (const part of words.segment(body)) {
			if (part.isWordLike) total++;
		}

		return total;
	});
</script>

<span class="m-field__help">{count} {count === 1 ? 'word' : 'words'}</span>
