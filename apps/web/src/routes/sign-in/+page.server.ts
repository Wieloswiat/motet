import type { PageServerLoad } from './$types';

export const load: PageServerLoad = ({ url }) => {
	const provider = URL.parse(process.env.MOTET_APPVIEW_DEFAULT_PDS ?? '');

	const signupHost =
		provider?.protocol === 'https:' && !provider.port && provider.href === `${provider.origin}/`
			? provider.hostname
			: null;

	return { returnTo: url.searchParams.get('returnTo') ?? '/', signupHost };
};
