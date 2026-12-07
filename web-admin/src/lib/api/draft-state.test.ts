import { describe, expect, it } from 'vitest';
import { describeChanges, draftState } from './draft-state.js';
import type { AdminPublished } from './types.js';

const published: AdminPublished = {
	revision: 4,
	promoted_at: '2026-01-02T00:00:00Z',
	published_at: '2026-01-02T00:00:00Z',
	default_language: 'en',
	tags: [],
	translations: [],
	assets: [],
	freshness: []
};

describe('draftState', () => {
	it('is unpublished without a published copy', () => {
		expect(draftState({ published: null, has_unpublished_changes: false })).toBe('unpublished');
	});
	it('is in-sync when the working copy matches the published copy', () => {
		expect(draftState({ published, has_unpublished_changes: false })).toBe('in-sync');
	});
	it('is changed when saved edits are not yet public', () => {
		expect(draftState({ published, has_unpublished_changes: true })).toBe('changed');
	});
});

describe('describeChanges', () => {
	it('lists nothing without a published copy', () => {
		expect(describeChanges(null)).toEqual([]);
	});
	it('names each part of the post that differs', () => {
		expect(describeChanges({ metadata: true, translations: ['en', 'zh'], assets: true })).toEqual([
			'metadata',
			'translations: en, zh',
			'assets'
		]);
	});
	it('omits parts that match the published copy', () => {
		expect(describeChanges({ metadata: false, translations: [], assets: true })).toEqual([
			'assets'
		]);
	});
});
