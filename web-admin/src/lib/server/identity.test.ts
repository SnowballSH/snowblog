import { createHash } from 'node:crypto';
import { describe, expect, it } from 'vitest';
import { type IdentityPolicy, PROXY_SECRET_HEADER, resolveIdentity } from './identity.js';

const SECRET = 'identity-test-proxy-secret-0123456789abcdef';
const USER = 'operator';

const policy: IdentityPolicy = {
	identityHeader: 'remote-user',
	allowedUsers: new Set([USER]),
	proxySecretDigest: createHash('sha256').update(SECRET).digest()
};

const resolve = (entries: [string, string][]) => resolveIdentity(new Headers(entries), policy);

describe('resolveIdentity', () => {
	it('accepts an allowlisted user who comes with the proxy secret', () => {
		expect(
			resolve([
				[PROXY_SECRET_HEADER, SECRET],
				['remote-user', USER]
			])
		).toEqual({ ok: true, user: USER });
	});

	it('refuses a forged identity header that comes without the proxy secret', () => {
		expect(resolve([['remote-user', USER]])).toEqual({ ok: false, reason: 'missing_secret' });
	});

	it('refuses an empty proxy secret as missing', () => {
		expect(
			resolve([
				[PROXY_SECRET_HEADER, ''],
				['remote-user', USER]
			])
		).toEqual({ ok: false, reason: 'missing_secret' });
	});

	it.each([
		['a wrong secret', 'not-the-proxy-secret'],
		['the secret with a suffix', `${SECRET}x`],
		['a secret sharing only a prefix', `${SECRET.slice(0, 16)}${'x'.repeat(SECRET.length - 16)}`]
	])('refuses %s', (_label, presented) => {
		expect(
			resolve([
				[PROXY_SECRET_HEADER, presented],
				['remote-user', USER]
			])
		).toEqual({ ok: false, reason: 'bad_secret' });
	});

	it('refuses a doubled proxy secret header', () => {
		expect(
			resolve([
				[PROXY_SECRET_HEADER, SECRET],
				[PROXY_SECRET_HEADER, SECRET],
				['remote-user', USER]
			])
		).toEqual({ ok: false, reason: 'bad_secret' });
	});

	it.each([3, 200])('refuses a %i-character guess without throwing', (length) => {
		const headers = new Headers([
			[PROXY_SECRET_HEADER, 'g'.repeat(length)],
			['remote-user', USER]
		]);
		expect(() => resolveIdentity(headers, policy)).not.toThrow();
		expect(resolveIdentity(headers, policy)).toEqual({ ok: false, reason: 'bad_secret' });
	});

	it('refuses the proxy secret without an identity', () => {
		expect(resolve([[PROXY_SECRET_HEADER, SECRET]])).toEqual({
			ok: false,
			reason: 'missing_user'
		});
	});

	it('refuses an identity outside the allowlist, even with the proxy secret', () => {
		expect(
			resolve([
				[PROXY_SECRET_HEADER, SECRET],
				['remote-user', 'someone-else']
			])
		).toEqual({ ok: false, reason: 'user_not_allowed' });
	});

	it('refuses a doubled identity header', () => {
		expect(
			resolve([
				[PROXY_SECRET_HEADER, SECRET],
				['remote-user', USER],
				['remote-user', USER]
			])
		).toEqual({ ok: false, reason: 'user_not_allowed' });
	});

	it('reads the identity from a configured header', () => {
		const custom = { ...policy, identityHeader: 'x-auth-user' };
		const headers = new Headers([
			[PROXY_SECRET_HEADER, SECRET],
			['X-Auth-User', USER]
		]);
		expect(resolveIdentity(headers, custom)).toEqual({ ok: true, user: USER });
	});

	it('does not take the secret, sent as the identity, for a user', () => {
		expect(
			resolve([
				[PROXY_SECRET_HEADER, SECRET],
				['remote-user', SECRET]
			])
		).toEqual({ ok: false, reason: 'user_not_allowed' });
	});
});
