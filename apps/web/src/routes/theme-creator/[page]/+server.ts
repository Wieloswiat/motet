import { error } from '@sveltejs/kit';
import type { RequestHandler } from './$types';
import editor from '../../../../creator/dist/index.html?raw';
import preview from '../../../../creator/dist/frame.html?raw';

// Only these two documents can be framed. Player pages keep frame-ancestors 'none'.
const policy = [
	"default-src 'none'",
	"script-src 'self'",
	"style-src 'self' 'unsafe-inline'",
	"font-src 'self' data:",
	"img-src 'self' data: blob:",
	"frame-src 'self'",
	"frame-ancestors 'self'",
	"base-uri 'none'",
	"form-action 'none'"
].join('; ');

export const GET: RequestHandler = ({ params, url }) => {
	const world = params.page === 'index.html' && url.search === '?motet=world';

	if (!world && params.page !== 'frame.html') error(404);

	return new Response(world ? editor : preview, {
		headers: {
			'content-type': 'text/html; charset=utf-8',
			'content-security-policy': policy,
			'cache-control': 'no-cache',
			'referrer-policy': 'no-referrer',
			'x-content-type-options': 'nosniff'
		}
	});
};
