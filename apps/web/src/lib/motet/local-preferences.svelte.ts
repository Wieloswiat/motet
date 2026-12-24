import { onMount } from 'svelte';
import { languages } from '#lib/components/motet/LanguagePicker.svelte';

const key = 'motet.editorAndTime.v1';

// Firefox already lists UTC; other browsers omit it. The menus key each option by zone.
export const timeZones = [
	'UTC',
	...Intl.supportedValuesOf('timeZone').filter((zone) => zone !== 'UTC')
];

interface Preferences {
	language: string;
	zone: string;
	dates: 'local' | 'day' | 'iso';
	clock: 'local' | '12' | '24';
	writing: string;
	spellcheck: boolean;
	words: boolean;
	mono: boolean;
	saveDrafts: boolean;
}

function language(value?: string): string {
	return languages.find(({ code }) => code === value)?.code ?? '';
}

function preferences(value?: Partial<Preferences> | null): Preferences {
	return {
		language: language(value?.language),
		zone: value?.zone && timeZones.includes(value.zone) ? value.zone : '',
		dates: value?.dates === 'day' || value?.dates === 'iso' ? value.dates : 'local',
		clock: value?.clock === '12' || value?.clock === '24' ? value.clock : 'local',
		writing: language(value?.writing),
		spellcheck: value?.spellcheck !== false,
		words: value?.words === true,
		mono: value?.mono === true,
		saveDrafts: value?.saveDrafts !== false
	};
}

function read(): Preferences {
	const raw = localStorage.getItem(key);

	return preferences(raw && raw.length < 2048 ? JSON.parse(raw) : null);
}

function formatter({ language, zone, dates, clock }: Preferences) {
	const timeZone = zone || undefined;
	const locale = language || undefined;

	const date = new Intl.DateTimeFormat(dates === 'day' ? 'pl' : dates === 'iso' ? 'sv' : locale, {
		dateStyle: dates === 'local' ? 'medium' : 'short',
		timeZone
	});

	const time = new Intl.DateTimeFormat(locale, {
		hour: 'numeric',
		minute: '2-digit',
		timeZoneName: 'short',
		timeZone,
		hourCycle: clock === '24' ? 'h23' : clock === '12' ? 'h12' : undefined
	});

	return (value: string): string => {
		const instant = Date.parse(value);

		return Number.isFinite(instant) ? `${date.format(instant)} · ${time.format(instant)}` : value;
	};
}

/** Dates render in UTC until mount. Never send the device's locale or zone with a post. */
export function localPreferences() {
	let current = $state.raw(preferences({ language: 'en', zone: 'UTC' }));
	let issue = $state('');
	let deviceLanguage = $state('');
	const dateLabel = $derived(formatter(current));

	function refresh(event?: StorageEvent) {
		if (event?.key && event.key !== key) return;

		try {
			current = read();
			issue = '';
		} catch {
			issue = 'Could not read settings in this browser.';
		}
	}

	onMount(() => {
		deviceLanguage = navigator.language;
		refresh();
		window.addEventListener('storage', refresh);

		return () => window.removeEventListener('storage', refresh);
	});

	function save(patch: Partial<Preferences>) {
		const next = preferences({ ...current, ...patch });

		try {
			localStorage.setItem(key, JSON.stringify(next));
			current = next;
			issue = '';
		} catch {
			issue = 'Could not save this setting. Check browser storage.';
		}
	}

	return {
		get current() {
			return current;
		},
		get issue() {
			return issue;
		},
		get writingLanguage() {
			return current.writing || deviceLanguage;
		},
		get dateLabel() {
			return dateLabel;
		},
		save
	};
}
