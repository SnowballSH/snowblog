import { createHash, timingSafeEqual } from 'node:crypto';
import type { AdminConfig } from './config.js';

export const PROXY_SECRET_HEADER = 'x-snowblog-admin-proxy-secret';

export type IdentityRefusal = 'missing_secret' | 'bad_secret' | 'missing_user' | 'user_not_allowed';

export type Identity = { ok: true; user: string } | { ok: false; reason: IdentityRefusal };

type PolicyFields = 'identityHeader' | 'allowedUsers' | 'proxySecretDigest';

export type IdentityPolicy = Pick<AdminConfig, PolicyFields>;

export function digestSecret(value: string): Uint8Array {
	return createHash('sha256').update(value).digest();
}

const refuse = (reason: IdentityRefusal): Identity => ({ ok: false, reason });

export function resolveIdentity(headers: Headers, policy: IdentityPolicy): Identity {
	const presented = headers.get(PROXY_SECRET_HEADER);
	if (!presented) return refuse('missing_secret');
	// Hashing first gives timingSafeEqual the equal-length buffers it requires, whatever was sent.
	if (!timingSafeEqual(digestSecret(presented), policy.proxySecretDigest)) {
		return refuse('bad_secret');
	}

	const user = headers.get(policy.identityHeader)?.trim();
	if (!user) return refuse('missing_user');
	if (!policy.allowedUsers.has(user)) return refuse('user_not_allowed');

	return { ok: true, user };
}
