CREATE TABLE published_posts (
    post_id          TEXT PRIMARY KEY REFERENCES posts(id) ON DELETE CASCADE,
    revision         INTEGER NOT NULL,
    default_language TEXT NOT NULL,
    published_at     TEXT,
    promoted_at      TEXT NOT NULL
);

CREATE TABLE published_tags (
    post_id TEXT NOT NULL REFERENCES published_posts(post_id) ON DELETE CASCADE,
    tag     TEXT NOT NULL,
    PRIMARY KEY (post_id, tag)
);
CREATE INDEX idx_published_tags_tag ON published_tags(tag);

CREATE TABLE published_translations (
    post_id     TEXT NOT NULL REFERENCES published_posts(post_id) ON DELETE CASCADE,
    language    TEXT NOT NULL,
    title       TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    source      TEXT NOT NULL,
    updated_at  TEXT NOT NULL,
    PRIMARY KEY (post_id, language)
);

CREATE TABLE published_renders (
    post_id          TEXT NOT NULL,
    language         TEXT NOT NULL,
    html             TEXT NOT NULL,
    renderer_version TEXT NOT NULL,
    input_hash       TEXT NOT NULL,
    warnings         TEXT NOT NULL DEFAULT '[]',
    rendered_at      TEXT NOT NULL,
    PRIMARY KEY (post_id, language),
    FOREIGN KEY (post_id, language)
        REFERENCES published_translations(post_id, language) ON DELETE CASCADE
);

CREATE TABLE published_assets (
    post_id      TEXT NOT NULL REFERENCES published_posts(post_id) ON DELETE CASCADE,
    path         TEXT NOT NULL,
    content      BLOB NOT NULL,
    content_type TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    updated_at   TEXT NOT NULL,
    PRIMARY KEY (post_id, path)
);

INSERT INTO published_posts (post_id, revision, default_language, published_at, promoted_at)
SELECT id, revision, default_language, published_at, updated_at
FROM posts
WHERE status = 'published';

INSERT INTO published_tags (post_id, tag)
SELECT t.post_id, t.tag
FROM post_tags t
JOIN published_posts p ON p.post_id = t.post_id;

INSERT INTO published_translations (post_id, language, title, description, source, updated_at)
SELECT t.post_id, t.language, t.title, t.description, t.source, t.updated_at
FROM post_translations t
JOIN published_posts p ON p.post_id = t.post_id;

INSERT INTO published_renders
    (post_id, language, html, renderer_version, input_hash, warnings, rendered_at)
SELECT r.post_id, r.language, r.html, r.renderer_version, r.input_hash, r.warnings, r.rendered_at
FROM renders r
JOIN published_posts p ON p.post_id = r.post_id;

INSERT INTO published_assets (post_id, path, content, content_type, content_hash, updated_at)
SELECT a.post_id, a.path, a.content, a.content_type, a.content_hash, a.updated_at
FROM assets a
JOIN published_posts p ON p.post_id = a.post_id;
