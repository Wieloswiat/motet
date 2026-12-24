<script lang="ts">
	let { label, values = $bindable() }: { label: string; values: string[] | undefined } = $props();
	const id = $props.id();
	let input = $state('');
	let editor: HTMLInputElement;
	const matching = new Intl.Collator(undefined, { sensitivity: 'base' });

	// A partly entered tag is part of the draft, even if the player switches panels without blurring.
	const tags = $derived(input ? (values?.slice(0, -1) ?? []) : (values ?? []));

	function update(value: string) {
		const next = [...tags];
		const parts = value.split(',');
		input = parts.pop() ?? '';

		for (const part of parts) {
			const item = part.trim();

			if (item && !next.some((existing) => matching.compare(existing, item) === 0)) next.push(item);
		}

		if (input) next.push(input);
		values = next.length ? next : undefined;
	}

	function finish() {
		if (input) update(`${input},`);
	}
</script>

<div class="m-field__root">
	<label class="m-field__label" for={id}>{label}</label>
	<div class="m-tags__root" aria-live="polite" aria-relevant="additions removals">
		{#each tags as tag, i (tag)}
			<span class="m-tags__tag"
				><bdi>{tag}</bdi><button
					type="button"
					class="m-tags__remove"
					aria-label="Remove {tag}"
					onclick={() => {
						const remaining = values?.filter((_, index) => index !== i);
						values = remaining?.length ? remaining : undefined;
						editor.focus();
					}}><span class="m-icon" aria-hidden="true">close</span></button
				></span
			>
		{/each}
		<input
			{id}
			bind:this={editor}
			class="m-tags__control"
			value={input}
			placeholder="Add with Enter or comma"
			maxlength="1152"
			autocomplete="off"
			oninput={(event) => update(event.currentTarget.value)}
			onblur={finish}
			onkeydown={(event) => {
				if (event.isComposing) return;
				if (event.key === 'Enter') {
					event.preventDefault();
					finish();
				}
				if (!input && (event.key === 'Backspace' || event.key === 'ArrowLeft')) {
					event.preventDefault();
					editor.previousElementSibling?.querySelector('button')?.focus();
				}
			}}
		/>
	</div>
</div>

<style>
	.m-tags__tag {
		max-width: 100%;
		height: auto;
		white-space: normal;
		overflow-wrap: anywhere;
	}
	.m-tags__control {
		min-width: 8ch;
	}
</style>
