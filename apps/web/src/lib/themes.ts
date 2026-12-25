import {
	at_motet_pilot_accountrecords as records,
	at_motet_pilot_removeaccountrecord as removal,
	at_motet_pilot_savetheme as saving,
	at_motet_pilot_theme as saved,
	type at_motet_pilot_worlddefs as defs
} from '@motet/lexicons';
import { accountHeaders, procedure, query } from './api.js';
import { fields } from './motet/theme-advanced.js';
import { isString } from './text.js';

export interface SavedTheme {
	uri: string;
	cid: string;
	name: string;
	theme: defs.Theme;
}

/** Another client may have written the record. The engine checks each value before using it. */
function readTheme({ uri, cid, value }: records.AccountRecord): SavedTheme | undefined {
	if (!fields(value) || !isString(value.name) || !value.name.trim()) return;
	const { name, theme } = value;

	if (!fields(theme) || !isString(theme.preset)) return;

	return { uri, cid, name, theme: { ...theme, preset: theme.preset } };
}

export async function listThemes(actor: string, cursor: string | undefined, signal: AbortSignal) {
	const page = await query<records.AccountRecordsOutput>(
		(url, init) =>
			fetch(url, {
				...init,
				mode: 'same-origin',
				redirect: 'error',
				cache: 'no-store',
				headers: { accept: 'application/json', ...accountHeaders(actor) },
				signal
			}),
		records.AccountRecordsNsid,
		{ collection: saved.ThemeNsid, cursor }
	);

	if (!Array.isArray(page.records) || (cursor && page.cursor === cursor))
		throw new Error('Invalid themes page');

	return { themes: page.records.flatMap((entry) => readTheme(entry) ?? []), cursor: page.cursor };
}

/** Send the same input again after a lost reply. */
export async function saveTheme(actor: string, input: saving.SaveThemeInput, signal: AbortSignal) {
	const { uri, cid } = await procedure<saving.SaveThemeInput, saving.SaveThemeOutput>(
		saving.SaveThemeNsid,
		input,
		signal,
		actor
	);

	if (uri !== `at://${actor}/${saved.ThemeNsid}/${input.rkey}` || !cid)
		throw new Error('Unconfirmed theme');

	return { uri, cid, name: input.name, theme: input.theme } satisfies SavedTheme;
}

export async function removeTheme(actor: string, { uri, cid }: SavedTheme, signal: AbortSignal) {
	const receipt = await procedure<
		removal.RemoveAccountRecordInput,
		removal.RemoveAccountRecordOutput
	>(removal.RemoveAccountRecordNsid, { uri, cid }, signal, actor);

	if (receipt.uri !== uri || receipt.cid !== cid) throw new Error('Unconfirmed deletion');
}
