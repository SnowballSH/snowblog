INSERT INTO posts (id, slug, status, default_language, revision, published_at, created_at, updated_at) VALUES
    ('01900000-0000-7000-8000-000000000001', 'live_post', 'published', 'en', 7,
     '2026-08-07T12:00:00Z', '2026-08-01T09:00:00Z', '2026-09-02T10:30:00Z'),
    ('01900000-0000-7000-8000-000000000002', 'undated_live_post', 'published', 'zh', 3,
     NULL, '2026-08-02T09:00:00Z', '2026-08-02T09:05:00Z'),
    ('01900000-0000-7000-8000-000000000003', 'work_in_progress', 'draft', 'en', 4,
     NULL, '2026-08-03T09:00:00Z', '2026-08-03T09:10:00Z'),
    ('01900000-0000-7000-8000-000000000004', 'retired_post', 'archived', 'en', 5,
     '2026-07-01T00:00:00Z', '2026-07-01T00:00:00Z', '2026-08-04T00:00:00Z');

INSERT INTO post_tags (post_id, tag) VALUES
    ('01900000-0000-7000-8000-000000000001', 'typst'),
    ('01900000-0000-7000-8000-000000000001', 'math'),
    ('01900000-0000-7000-8000-000000000003', 'typst'),
    ('01900000-0000-7000-8000-000000000004', 'math');

INSERT INTO post_translations (post_id, language, title, description, source, updated_at) VALUES
    ('01900000-0000-7000-8000-000000000001', 'en', 'Live post', 'Served today',
     '= Live', '2026-09-01T10:00:00Z'),
    ('01900000-0000-7000-8000-000000000001', 'zh', '线上文章', '',
     '= 线上', '2026-09-02T10:00:00Z'),
    ('01900000-0000-7000-8000-000000000001', 'fr', 'Jamais rendu', 'Sans rendu',
     '#undefined_fn()', '2026-09-02T10:30:00Z'),
    ('01900000-0000-7000-8000-000000000002', 'zh', '无日期', '没有发布日期',
     '= 无日期', '2026-08-02T09:05:00Z'),
    ('01900000-0000-7000-8000-000000000003', 'en', 'Work in progress', '',
     '= Draft', '2026-08-03T09:10:00Z'),
    ('01900000-0000-7000-8000-000000000004', 'en', 'Retired', '',
     '= Retired', '2026-08-04T00:00:00Z');

INSERT INTO renders (post_id, language, html, renderer_version, input_hash, warnings, rendered_at) VALUES
    ('01900000-0000-7000-8000-000000000001', 'en',
     '<!DOCTYPE html><html><body><h2>Live</h2><img src="/api/v1/posts/live_post/assets/pic.png"></body></html>',
     '0.15.1', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
     '[{"severity":"warning","message":"kept warning"}]', '2026-09-01T10:00:01Z'),
    ('01900000-0000-7000-8000-000000000001', 'zh',
     '<!DOCTYPE html><html><body><h2>线上</h2></body></html>',
     '0.14.0', 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb',
     '[]', '2026-09-02T10:00:01Z'),
    ('01900000-0000-7000-8000-000000000002', 'zh',
     '<!DOCTYPE html><html><body><h2>无日期</h2></body></html>',
     '0.15.1', 'cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc',
     '[]', '2026-08-02T09:05:01Z'),
    ('01900000-0000-7000-8000-000000000003', 'en',
     '<!DOCTYPE html><html><body><h2>Draft</h2></body></html>',
     '0.15.1', 'dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd',
     '[]', '2026-08-03T09:10:01Z');

INSERT INTO assets (post_id, path, content, content_type, content_hash, updated_at) VALUES
    ('01900000-0000-7000-8000-000000000001', 'pic.png', X'89504E470D0A1A0A00FF10',
     'image/png', 'eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee',
     '2026-08-07T11:00:00Z'),
    ('01900000-0000-7000-8000-000000000001', 'data/table.csv', X'612C620A312C320A',
     'text/csv', 'ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff',
     '2026-08-07T11:30:00Z'),
    ('01900000-0000-7000-8000-000000000003', 'draft.png', X'89504E47',
     'image/png', '1111111111111111111111111111111111111111111111111111111111111111',
     '2026-08-03T09:09:00Z');
