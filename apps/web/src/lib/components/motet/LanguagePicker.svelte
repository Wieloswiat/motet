<!--
	Picks one language, or several as tags, with diacritic-insensitive matching.
-->
<script lang="ts" module>
	export const languages = [
		{ code: 'en', name: 'English', english: '' },
		{ code: 'pl', name: 'Polski', english: 'Polish' },
		{ code: 'de', name: 'Deutsch', english: 'German' },
		{ code: 'fr', name: 'Français', english: 'French' },
		{ code: 'es', name: 'Español', english: 'Spanish' },
		{ code: 'it', name: 'Italiano', english: 'Italian' },
		{ code: 'pt', name: 'Português', english: 'Portuguese' },
		{ code: 'cs', name: 'Čeština', english: 'Czech' },
		{ code: 'sk', name: 'Slovenčina', english: 'Slovak' },
		{ code: 'uk', name: 'Українська', english: 'Ukrainian' },
		{ code: 'lt', name: 'Lietuvių', english: 'Lithuanian' },
		{ code: 'nl', name: 'Nederlands', english: 'Dutch' },
		{ code: 'sv', name: 'Svenska', english: 'Swedish' },
		{ code: 'ja', name: '日本語', english: 'Japanese' }
	];

	function fold(text: string): string {
		return text
			.toLowerCase()
			.replace(/ł/g, 'l')
			.normalize('NFD')
			.replace(/[\u0300-\u036f]/g, '');
	}
</script>

<script lang="ts">
	let {
		label,
		value = $bindable([]),
		pid,
		multiple = true,
		hideLabel = false,
		placeholder,
		help = '',
		leading = 'translate'
	}: {
		label: string;
		/** Language codes; a single picker shows the first. */
		value: readonly string[];
		/** Prefix for the element ids, unique on the page. */
		pid: string;
		multiple?: boolean;
		hideLabel?: boolean;
		placeholder?: string;
		help?: string;
		/** The icon before a single picker's text. */
		leading?: string;
	} = $props();

	const nameOf = (code: string): string =>
		languages.find((language) => language.code === code)?.name ?? code;

	let open = $state(false);
	let queryText = $state('');
	let rootEl = $state<HTMLElement | null>(null);

	const filtered = $derived.by(() => {
		const q = fold(queryText.trim());

		return languages.filter((lang) => {
			if (multiple && value.includes(lang.code)) return false;

			if (!q) return true;

			return (
				fold(lang.name).includes(q) || fold(lang.english).includes(q) || fold(lang.code).includes(q)
			);
		});
	});

	const helpId = $derived(help ? `${pid}-help` : undefined);

	function pick(code: string): void {
		if (multiple) {
			if (!value.includes(code)) value = [...value, code];
			queryText = '';
		} else {
			value = [code];
			queryText = '';
			open = false;
		}
	}

	function remove(code: string): void {
		value = value.filter((item) => item !== code);
	}

	function handlePointerDown(event: PointerEvent): void {
		if (open && rootEl && event.target instanceof Node && !rootEl.contains(event.target)) {
			open = false;
		}
	}

	function handleKeydown(event: KeyboardEvent): void {
		if (event.key === 'Escape' && open) {
			event.preventDefault();
			open = false;
		}
	}
</script>

<svelte:window onpointerdown={handlePointerDown} />

<div class="m-field__root" bind:this={rootEl} style="position: relative; min-width: 0">
	<label class={['m-field__label', hideLabel && 'm-visually-hidden']} for="{pid}-input"
		>{label}</label
	>
	{#if multiple}
		<div class="m-tags__root">
			{#each value as code (code)}
				<span class="m-tags__tag"
					><span>{nameOf(code)}</span><button
						class="m-tags__remove"
						type="button"
						aria-label="Remove {nameOf(code)}"
						onclick={() => remove(code)}
						><span class="m-icon" aria-hidden="true">close</span></button
					></span
				>
			{/each}
			<input
				class="m-tags__control"
				id="{pid}-input"
				type="text"
				role="combobox"
				aria-autocomplete="list"
				aria-expanded={open}
				aria-controls={open ? `${pid}-list` : undefined}
				aria-describedby={helpId}
				placeholder={value.length ? '' : (placeholder ?? 'Add a language')}
				autocomplete="off"
				spellcheck="false"
				bind:value={queryText}
				onfocus={() => (open = true)}
				oninput={() => (open = true)}
				onkeydown={handleKeydown}
				style={value.length ? 'min-width: 6ch; flex-basis: 6ch' : ''}
			/>
		</div>
	{:else}
		<div class="m-input__root">
			<span class="m-input__addon" data-side="start" aria-hidden="true"
				><span class="m-icon" aria-hidden="true">{leading}</span></span
			>
			<input
				class="m-input__control"
				id="{pid}-input"
				type="text"
				role="combobox"
				aria-autocomplete="list"
				aria-expanded={open}
				aria-controls={open ? `${pid}-list` : undefined}
				aria-describedby={helpId}
				value={open ? queryText : value[0] === undefined ? '' : nameOf(value[0])}
				placeholder={placeholder ?? 'Pick a language'}
				autocomplete="off"
				spellcheck="false"
				onfocus={() => {
					queryText = '';
					open = true;
				}}
				oninput={(event) => {
					queryText = event.currentTarget.value;
					open = true;
				}}
				onkeydown={handleKeydown}
			/>
			<span class="m-input__action"
				><button
					class="m-icon-button m-icon-button--variant_standard"
					type="button"
					aria-label="Show languages"
					aria-expanded={open}
					onclick={() => (open = !open)}
					><span class="m-icon" aria-hidden="true">expand_more</span></button
				></span
			>
		</div>
	{/if}
	{#if open}
		<div
			id="{pid}-list"
			class="m-listbox__root"
			data-inline=""
			role="listbox"
			aria-label={label}
			style="max-height: 220px"
		>
			{#if filtered.length === 0}
				<div class="m-listbox__option" aria-disabled="true">No matching language</div>
			{:else}
				{#each filtered as lang (lang.code)}
					<button
						type="button"
						class="m-listbox__option"
						role="option"
						aria-selected={value.includes(lang.code)}
						onclick={() => pick(lang.code)}
					>
						<span>{lang.name}</span>
						{#if lang.english}
							<span style="color: var(--ink-muted); font-size: 12.5px">{lang.english}</span>
						{/if}
					</button>
				{/each}
			{/if}
		</div>
	{/if}
	{#if help}
		<div class="m-field__help" id={helpId}>{help}</div>
	{/if}
</div>
