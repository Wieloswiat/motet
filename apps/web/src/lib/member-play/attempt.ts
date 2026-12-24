import { isOpaqueMemberId } from './api.js';

// Never adopt unscoped v1 attempts: this tab may have switched accounts.
export function tabAttempt(key: string) {
	return {
		read(actor: string): string | null {
			try {
				const attempt = sessionStorage.getItem(`${key}:${actor}`);

				return attempt && isOpaqueMemberId(attempt) ? attempt : null;
			} catch {
				return null;
			}
		},
		write(actor: string, attempt: string | null): void {
			try {
				const accountKey = `${key}:${actor}`;

				if (attempt === null) sessionStorage.removeItem(accountKey);
				else sessionStorage.setItem(accountKey, attempt);
			} catch {
				// Current-page retries still work without tab storage.
			}
		}
	};
}

export const opening = tabAttempt('motet.membersSceneAttempt.v2');
