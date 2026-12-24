<!--
	Picks one language, or several as tags, with diacritic-insensitive matching.
-->
<script lang="ts" module>
	export const languages = [
		{ code: 'en', name: 'English', english: '' },
		{ code: 'pl', name: 'Polski', english: 'Polish' },
		{ code: 'af', name: 'Afrikaans', english: '' },
		{ code: 'sq', name: 'Shqip', english: 'Albanian' },
		{ code: 'ar', name: 'العربية', english: 'Arabic' },
		{ code: 'hy', name: 'Հայերեն', english: 'Armenian' },
		{ code: 'az', name: 'Azərbaycanca', english: 'Azerbaijani' },
		{ code: 'eu', name: 'Euskara', english: 'Basque' },
		{ code: 'be', name: 'Беларуская', english: 'Belarusian' },
		{ code: 'bn', name: 'বাংলা', english: 'Bengali' },
		{ code: 'bs', name: 'Bosanski', english: 'Bosnian' },
		{ code: 'bg', name: 'Български', english: 'Bulgarian' },
		{ code: 'ca', name: 'Català', english: 'Catalan' },
		{ code: 'zh', name: '中文', english: 'Chinese' },
		{ code: 'hr', name: 'Hrvatski', english: 'Croatian' },
		{ code: 'cs', name: 'Čeština', english: 'Czech' },
		{ code: 'da', name: 'Dansk', english: 'Danish' },
		{ code: 'nl', name: 'Nederlands', english: 'Dutch' },
		{ code: 'eo', name: 'Esperanto', english: '' },
		{ code: 'et', name: 'Eesti', english: 'Estonian' },
		{ code: 'fi', name: 'Suomi', english: 'Finnish' },
		{ code: 'fr', name: 'Français', english: 'French' },
		{ code: 'gl', name: 'Galego', english: 'Galician' },
		{ code: 'ka', name: 'ქართული', english: 'Georgian' },
		{ code: 'de', name: 'Deutsch', english: 'German' },
		{ code: 'el', name: 'Ελληνικά', english: 'Greek' },
		{ code: 'he', name: 'עברית', english: 'Hebrew' },
		{ code: 'hi', name: 'हिन्दी', english: 'Hindi' },
		{ code: 'hu', name: 'Magyar', english: 'Hungarian' },
		{ code: 'is', name: 'Íslenska', english: 'Icelandic' },
		{ code: 'id', name: 'Bahasa Indonesia', english: 'Indonesian' },
		{ code: 'ga', name: 'Gaeilge', english: 'Irish' },
		{ code: 'it', name: 'Italiano', english: 'Italian' },
		{ code: 'ja', name: '日本語', english: 'Japanese' },
		{ code: 'ko', name: '한국어', english: 'Korean' },
		{ code: 'lv', name: 'Latviešu', english: 'Latvian' },
		{ code: 'lt', name: 'Lietuvių', english: 'Lithuanian' },
		{ code: 'mk', name: 'Македонски', english: 'Macedonian' },
		{ code: 'ms', name: 'Bahasa Melayu', english: 'Malay' },
		{ code: 'no', name: 'Norsk', english: 'Norwegian' },
		{ code: 'fa', name: 'فارسی', english: 'Persian' },
		{ code: 'pt', name: 'Português', english: 'Portuguese' },
		{ code: 'ro', name: 'Română', english: 'Romanian' },
		{ code: 'ru', name: 'Русский', english: 'Russian' },
		{ code: 'sr', name: 'Српски', english: 'Serbian' },
		{ code: 'sk', name: 'Slovenčina', english: 'Slovak' },
		{ code: 'sl', name: 'Slovenščina', english: 'Slovenian' },
		{ code: 'es', name: 'Español', english: 'Spanish' },
		{ code: 'sw', name: 'Kiswahili', english: 'Swahili' },
		{ code: 'sv', name: 'Svenska', english: 'Swedish' },
		{ code: 'tl', name: 'Tagalog', english: '' },
		{ code: 'ta', name: 'தமிழ்', english: 'Tamil' },
		{ code: 'th', name: 'ไทย', english: 'Thai' },
		{ code: 'tr', name: 'Türkçe', english: 'Turkish' },
		{ code: 'uk', name: 'Українська', english: 'Ukrainian' },
		{ code: 'ur', name: 'اردو', english: 'Urdu' },
		{ code: 'vi', name: 'Tiếng Việt', english: 'Vietnamese' },
		{ code: 'cy', name: 'Cymraeg', english: 'Welsh' }
	];

	function fold(text: string): string {
		return text
			.toLowerCase()
			.replace(/ł/g, 'l')
			.normalize('NFD')
			.replace(/[\u0300-\u036f]/g, '')
			.normalize('NFC');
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

	let editor = $state<HTMLInputElement>();
	let list = $state<HTMLDivElement>();
	let open = $state(false);
	let query = $state<string>();
	let cursor = $state<number>();
	const term = $derived(fold(query?.trim() ?? ''));

	const filtered = $derived.by(() => {
		if (!term) return languages;
		const exact = languages.find((lang) => lang.code === term);

		const matches = languages.filter(
			(lang) =>
				lang !== exact && (fold(lang.name).includes(term) || fold(lang.english).includes(term))
		);

		if (exact) matches.unshift(exact);

		return matches;
	});

	// An unlisted tag has no active suggestion until the player types or moves.
	const active = $derived(
		cursor ??
			(!multiple && query === undefined && value[0]
				? filtered.findIndex((lang) => lang.code === value[0])
				: 0)
	);

	const option = $derived(filtered[active]);
	const activeId = $derived(open && option ? `${pid}-option-${option.code}` : undefined);

	$effect(() => {
		if (open) list?.children[active]?.scrollIntoView({ block: 'nearest' });
		else if (!multiple && editor === document.activeElement) editor.select();
	});

	function show() {
		open = true;

		if (!multiple && query === undefined) editor?.select();
	}

	function close() {
		open = false;
		query = undefined;
		cursor = undefined;
	}

	function pick(code: string) {
		if (multiple) {
			value = value.includes(code) ? value.filter((item) => item !== code) : [...value, code];
			query = undefined;
			cursor = languages.findIndex((lang) => lang.code === code);
		} else {
			value = [code];
			close();
		}
	}

	function remove(code: string) {
		value = value.filter((item) => item !== code);
		editor?.focus();
		close();
	}

	function navigate(event: KeyboardEvent) {
		if (event.isComposing) return;

		if (event.key === 'Escape' && open) {
			event.preventDefault();
			event.stopPropagation();
			close();
		} else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
			event.preventDefault();

			if (!open) return show();
			const count = filtered.length;

			if (!count) return;

			if (event.key === 'ArrowDown') cursor = (active + 1) % count;
			else cursor = active > 0 ? active - 1 : count - 1;
		} else if (event.key === 'Enter' && open) {
			event.preventDefault();

			if (option) pick(option.code);
		} else if (multiple && !query && (event.key === 'Backspace' || event.key === 'ArrowLeft')) {
			event.preventDefault();
			editor?.previousElementSibling?.querySelector('button')?.focus();
		}
	}
</script>

<div class="m-field__root picker">
	<label class={['m-field__label', hideLabel && 'm-visually-hidden']} for="{pid}-input"
		>{label}</label
	>
	<div
		class={multiple ? 'm-tags__root' : 'm-input__root'}
		aria-live={multiple ? 'polite' : undefined}
		aria-relevant="additions removals"
	>
		{#if multiple}
			{#each value as code (code)}
				{@const name = nameOf(code)}
				<span class="m-tags__tag">
					<bdi>{name}</bdi>
					<button
						class="m-tags__remove"
						type="button"
						aria-label="Remove {name}"
						onkeydown={(event) => {
							if (event.key === 'Backspace' && !event.repeat) {
								event.preventDefault();
								remove(code);
							}
						}}
						onclick={() => remove(code)}
						><span class="m-icon" aria-hidden="true">close</span></button
					>
				</span>
			{/each}
		{:else}
			<span class="m-input__addon" data-side="start" aria-hidden="true"
				><span class="m-icon">{leading}</span></span
			>
		{/if}
		<input
			bind:this={editor}
			class={multiple ? 'm-tags__control' : 'm-input__control'}
			id="{pid}-input"
			type="text"
			role="combobox"
			aria-autocomplete="list"
			aria-expanded={open}
			aria-controls={open ? `${pid}-list` : undefined}
			aria-activedescendant={activeId}
			aria-describedby={help ? `${pid}-help` : undefined}
			value={query ?? (!multiple && value[0] ? nameOf(value[0]) : '')}
			placeholder={multiple && value.length
				? ''
				: (placeholder ?? (multiple ? 'Add a language' : 'Pick a language'))}
			autocomplete="off"
			autocapitalize="none"
			spellcheck="false"
			onfocus={show}
			onclick={show}
			onblur={close}
			oninput={(event) => {
				query = event.currentTarget.value;
				cursor = undefined;
				open = true;
			}}
			onkeydown={navigate}
		/>
		{#if !multiple}
			<span class="m-input__action">
				<button
					class="m-icon-button m-icon-button--variant_standard"
					type="button"
					tabindex="-1"
					aria-label="Show languages"
					aria-expanded={open}
					onmousedown={(event) => event.preventDefault()}
					onclick={() => {
						if (open) close();
						else {
							editor?.focus();
							show();
						}
					}}><span class="m-icon" aria-hidden="true">expand_more</span></button
				>
			</span>
		{/if}
	</div>
	{#if help}
		<div class="m-field__help" id="{pid}-help">{help}</div>
	{/if}
	{#if open}
		<div
			bind:this={list}
			id="{pid}-list"
			class="m-listbox__root"
			data-inline=""
			role="listbox"
			aria-label={label}
			aria-multiselectable={multiple}
		>
			{#each filtered as lang (lang.code)}
				{@const hit = term ? fold(lang.name).indexOf(term) : -1}
				<button
					type="button"
					class="m-listbox__option"
					role="option"
					id="{pid}-option-{lang.code}"
					tabindex="-1"
					aria-selected={value.includes(lang.code)}
					data-active={option === lang || undefined}
					onmousedown={(event) => event.preventDefault()}
					onclick={() => pick(lang.code)}
				>
					<span class="m-listbox__optionText">
						<span class="m-listbox__optionLabel" lang={lang.code} dir="auto">
							{#if hit < 0}{lang.name}{:else}{lang.name.slice(0, hit)}<mark
									>{lang.name.slice(hit, hit + term.length)}</mark
								>{lang.name.slice(hit + term.length)}{/if}
						</span>
						{#if lang.english}<span class="m-listbox__optionDescription">{lang.english}</span>{/if}
					</span>
					<span class="m-icon m-listbox__check" aria-hidden="true">check</span>
				</button>
			{:else}
				<div class="m-listbox__empty" role="status">No languages match</div>
			{/each}
		</div>
	{/if}
</div>

<style>
	.picker {
		position: relative;
		min-width: 0;
		overflow-wrap: anywhere;
	}
	.m-tags__tag ~ input {
		min-width: 6ch;
		flex-basis: 6ch;
	}
	.m-listbox__root {
		width: 100%;
		max-height: min(280px, 40dvh);
	}
	.m-listbox__option {
		width: 100%;
		text-align: start;
	}
	.m-listbox__option:hover {
		background-color: var(--surface-quiet);
	}
	.m-listbox__optionLabel {
		white-space: normal;
	}
	@media (max-width: 600px) {
		input {
			font-size: 16px;
		}
	}
</style>
