const prefix = 'Motet preview readiness: ';

const inaccessible =
	'cannot read the public HTTPS sign-in document. Check local DNS, CA trust and proxy routing.';

const wrongType = 'sign-in document was not HTML.';
const wrongPage = 'sign-in document did not contain the Motet signup form.';

export function safePreviewFailure(message?: string): string | undefined {
	const line = message?.replace(/^Error: /, '');

	if (!line?.startsWith(prefix)) return undefined;

	const reason = line.slice(prefix.length);

	if (
		[inaccessible, wrongType, wrongPage].includes(reason) ||
		/^sign-in document returned HTTP [1-5][0-9]{2}\.$/.test(reason)
	)
		return line;
}

export async function assertSignInDocument(response: Response): Promise<void> {
	if (response.status !== 200) {
		throw new Error(`${prefix}sign-in document returned HTTP ${response.status}.`);
	}

	if (!response.headers.get('content-type')?.startsWith('text/html')) {
		throw new Error(`${prefix}${wrongType}`);
	}

	const html = await response.text().catch(() => null);

	if (html === null) throw new Error(`${prefix}${inaccessible}`);

	if (
		!/<nav\b[^>]*\baria-label="Motet"/.test(html) ||
		!/<form\b[^>]*\baction="\/oauth\/sign-up"/.test(html)
	) {
		throw new Error(`${prefix}${wrongPage}`);
	}
}

export async function verifySignInPreview(origin: URL): Promise<void> {
	const response = await fetch(new URL('/sign-in', origin), {
		redirect: 'manual',
		signal: AbortSignal.timeout(10_000)
	}).catch(() => null);

	if (response === null) throw new Error(`${prefix}${inaccessible}`);

	await assertSignInDocument(response);
}

export default async function verifyPreview(): Promise<void> {
	// The direct Playwright check owns :4174; this checks the independent HTTPS proxy path.
	await verifySignInPreview(new URL('https://motet.test'));
}
