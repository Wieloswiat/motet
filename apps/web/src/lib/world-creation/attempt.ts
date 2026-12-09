const key = 'motet.membersWorldAttempt.v1';
const uuid = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

export type ConsentHint = 'denied' | 'retry' | null;

export function storedAttempt(): string | null {
	try {
		const attempt = sessionStorage.getItem(key);

		return attempt && uuid.test(attempt) ? attempt : null;
	} catch {
		return null;
	}
}

export function keepAttempt(attempt: string): void {
	sessionStorage.setItem(key, attempt);
}

export function forgetAttempt(attempt: string): void {
	if (storedAttempt() === attempt) sessionStorage.removeItem(key);
}

export function consentHint(url: URL, attempt: string): ConsentHint {
	const ids = url.searchParams.getAll('consentAttempt');
	const notices = url.searchParams.getAll('consent');
	const notice = notices[0];

	return ids.length === 1 &&
		ids[0] === attempt &&
		notices.length === 1 &&
		(notice === 'denied' || notice === 'retry')
		? notice
		: null;
}
