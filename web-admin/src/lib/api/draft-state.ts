import type { AdminPost, DraftChanges } from './types.js';

/**
 * How a post's working copy relates to what public readers are served:
 * `unpublished` has no published copy, `in-sync` matches it, and `changed`
 * holds saved edits that publishing would make public.
 */
export type DraftState = 'unpublished' | 'in-sync' | 'changed';

type DraftView = Pick<AdminPost, 'published' | 'has_unpublished_changes'>;

export function draftState(post: DraftView): DraftState {
	if (post.published === null) return 'unpublished';
	return post.has_unpublished_changes ? 'changed' : 'in-sync';
}

export function describeChanges(changes: DraftChanges | null): string[] {
	if (changes === null) return [];
	return [
		...(changes.metadata ? ['metadata'] : []),
		...(changes.translations.length > 0
			? [`translations: ${changes.translations.join(', ')}`]
			: []),
		...(changes.assets ? ['assets'] : [])
	];
}
