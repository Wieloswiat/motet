const label = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/;

/** A pasted full handle must belong to this host, not become a new subdomain. */
export function worldHandle(input: string, domain: string | null): string | null {
	const value = input.trim().replace(/^@/, '').toLowerCase();
	const handle = domain && !value.includes('.') ? `${value}.${domain}` : value;
	const labels = handle.split('.');

	if (domain && handle !== `${labels[0]}.${domain}`) return null;

	return handle.length <= 253 && labels.length > 1 && labels.every((part) => label.test(part))
		? handle
		: null;
}
