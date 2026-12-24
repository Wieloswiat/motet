import type { at_motet_pilot_auth_getsession as getSession } from '@motet/lexicons';

export type Account = getSession.GetSessionOutput;

// A tab can return to the same player with a different set of saved accounts.
// Share the guard's verified list only with controls mounted in this document.
const listeners = new Set<(accounts: Account[]) => void>();

export function subscribeAccounts(listener: (accounts: Account[]) => void): () => void {
	listeners.add(listener);

	return () => {
		listeners.delete(listener);
	};
}

export function notifyAccounts(accounts: Account[]): void {
	for (const listener of listeners) listener(accounts);
}

// The active account comes first. Never persist this browser's list or send it to other tabs.
export async function browserAccounts(signal: AbortSignal): Promise<Account[]> {
	const response = await fetch('/oauth/accounts', {
		cache: 'no-store',
		redirect: 'error',
		signal: AbortSignal.any([signal, AbortSignal.timeout(8000)])
	});

	if (!response.ok) throw new Error('Could not check signed-in accounts.');
	const result: { accounts: Account[] } = await response.json();

	if (!Array.isArray(result.accounts)) throw new Error('Missing account list.');

	return result.accounts;
}

export function accountLabel(account: Account): string {
	return !account.handle || account.handle === 'handle.invalid'
		? `Account ending in ${account.did.slice(-6)}`
		: account.handle;
}
