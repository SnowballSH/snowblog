import { createHash } from 'node:crypto';
import { describe, expect, it } from 'vitest';
import { ConfigError, loadConfig } from './config.js';

const SECRET = 'config-test-proxy-secret-0123456789abcdef';

const env = {
	SNOWBLOG_API_URL: 'http://api.internal:8080',
	SNOWBLOG_ADMIN_TOKEN_FILE: '/run/token',
	ADMIN_PROXY_SECRET_FILE: '/run/proxy-secret',
	ADMIN_ALLOWED_USERS: 'alice, bob',
	ORIGIN: 'https://admin.example.test'
};

function unreadable(code: string, path: string): Error {
	return Object.assign(new Error(`${code}: cannot open '${path}'`), { code });
}

function readerOf(files: Record<string, string>): (path: string) => string {
	return (path) => {
		const contents = files[path];
		if (contents === undefined) throw unreadable('ENOENT', path);
		return contents;
	};
}

const files = { '/run/token': 'secret-token\n', '/run/proxy-secret': `${SECRET}\n` };
const readFile = readerOf(files);

function refusalOf(load: () => unknown): string {
	try {
		load();
	} catch (error) {
		expect(error).toBeInstanceOf(ConfigError);
		return (error as ConfigError).message;
	}
	throw new Error('the configuration loaded, but a ConfigError was expected');
}

describe('loadConfig', () => {
	it('loads a complete configuration', () => {
		const config = loadConfig(env, readFile);
		expect(config.apiUrl).toBe('http://api.internal:8080');
		expect(config.adminToken).toBe('secret-token');
		expect(config.identityHeader).toBe('remote-user');
		expect(config.allowedUsers).toEqual(new Set(['alice', 'bob']));
		expect(config.origin).toBe('https://admin.example.test');
		expect(config.metricsListen).toBeNull();
	});
	it('honors ADMIN_IDENTITY_HEADER lowercased', () => {
		const config = loadConfig({ ...env, ADMIN_IDENTITY_HEADER: 'X-Auth-User' }, readFile);
		expect(config.identityHeader).toBe('x-auth-user');
	});
	for (const key of [
		'SNOWBLOG_API_URL',
		'SNOWBLOG_ADMIN_TOKEN_FILE',
		'ADMIN_ALLOWED_USERS',
		'ORIGIN'
	]) {
		it(`throws when ${key} is missing`, () => {
			expect(() => loadConfig({ ...env, [key]: undefined }, readFile)).toThrow(key);
		});
	}
	it('throws on an empty token file', () => {
		expect(refusalOf(() => loadConfig(env, () => '  \n'))).toBe(
			'SNOWBLOG_ADMIN_TOKEN_FILE: the file it names holds no token'
		);
	});
	it('names only the variable and the errno code when the token file cannot be read', () => {
		const load = () => loadConfig({ ...env, SNOWBLOG_ADMIN_TOKEN_FILE: '/run/gone' }, readFile);
		expect(refusalOf(load)).toBe(
			'SNOWBLOG_ADMIN_TOKEN_FILE: the file it names cannot be read (ENOENT)'
		);
	});
	it('throws on an empty allowlist', () => {
		expect(() => loadConfig({ ...env, ADMIN_ALLOWED_USERS: ' , ' }, readFile)).toThrow(
			'ADMIN_ALLOWED_USERS'
		);
	});
});

describe('loadConfig: the proxy secret', () => {
	it.each([undefined, '  '])('refuses ADMIN_PROXY_SECRET_FILE set to %j', (value) => {
		const load = () => loadConfig({ ...env, ADMIN_PROXY_SECRET_FILE: value }, readFile);
		expect(refusalOf(load)).toBe('ADMIN_PROXY_SECRET_FILE is required');
	});

	it('names only the variable and the errno code when the file cannot be read', () => {
		const reader = (path: string) => {
			if (path === env.ADMIN_PROXY_SECRET_FILE) throw unreadable('EACCES', path);
			return files['/run/token'];
		};
		expect(refusalOf(() => loadConfig(env, reader))).toBe(
			'ADMIN_PROXY_SECRET_FILE: the file it names cannot be read (EACCES)'
		);
	});

	it('refuses a secret of 31 characters once trimmed', () => {
		const short = readerOf({ ...files, '/run/proxy-secret': ` ${'s'.repeat(31)}\n` });
		expect(refusalOf(() => loadConfig(env, short))).toBe(
			'ADMIN_PROXY_SECRET_FILE: must hold a secret of at least 32 characters'
		);
	});

	it('never repeats what the file holds', () => {
		const marker = 'short-proxy-secret-marker';
		const short = readerOf({ ...files, '/run/proxy-secret': marker });
		expect(refusalOf(() => loadConfig(env, short))).not.toContain(marker);
	});

	it('keeps the SHA-256 digest of the trimmed secret', () => {
		const config = loadConfig(env, readFile);
		expect(Buffer.from(config.proxySecretDigest).toString('hex')).toBe(
			createHash('sha256').update(SECRET).digest('hex')
		);
	});

	it('keeps no copy of the secret itself', () => {
		const config = loadConfig(env, readFile);
		expect(Object.values(config)).not.toContain(SECRET);
		expect(Object.values(config)).not.toContain(`${SECRET}\n`);
	});

	it('refuses an identity header that names the proxy-secret header', () => {
		const clash = { ...env, ADMIN_IDENTITY_HEADER: 'X-Snowblog-Admin-Proxy-Secret' };
		expect(refusalOf(() => loadConfig(clash, readFile))).toContain('ADMIN_IDENTITY_HEADER');
	});
});
