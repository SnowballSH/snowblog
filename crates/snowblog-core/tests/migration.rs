use std::path::{Path, PathBuf};

use snowblog_core::domain::{Language, PostStatus, Revision, Slug};
use snowblog_core::store::{DraftChanges, PublishedFilter, Store, TranslationInput};
use sqlx::migrate::Migrator;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use tempfile::TempDir;

const V1_SCHEMA: &str = include_str!("../migrations/0001_schema.sql");
const V1_DATA: &str = include_str!("fixtures/migration/v1_data.sql");

fn slug(s: &str) -> Slug {
    Slug::parse(s).unwrap()
}

fn lang(s: &str) -> Language {
    Language::parse(s).unwrap()
}

/// A database at the schema that shipped before the published copy existed,
/// holding published, draft and archived posts.
async fn v1_database(dir: &Path) -> PathBuf {
    let migrations = dir.join("migrations");
    std::fs::create_dir(&migrations).unwrap();
    std::fs::write(migrations.join("0001_schema.sql"), V1_SCHEMA).unwrap();
    let database = dir.join("blog.db");
    let pool = SqlitePoolOptions::new()
        .connect_with(
            SqliteConnectOptions::new()
                .filename(&database)
                .create_if_missing(true)
                .foreign_keys(true),
        )
        .await
        .unwrap();
    Migrator::new(migrations.as_path())
        .await
        .unwrap()
        .run(&pool)
        .await
        .unwrap();
    sqlx::raw_sql(V1_DATA).execute(&pool).await.unwrap();
    pool.close().await;
    database
}

async fn dump(store: &Store, table: &str, order: &str) -> Vec<String> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT * FROM {table} ORDER BY {order}"
    )))
    .fetch_all(store.pool())
    .await
    .unwrap();
    rows.iter().map(|row| format!("{row:?}")).collect()
}

#[tokio::test]
async fn published_posts_keep_serving_exactly_their_pre_migration_content() {
    let dir = TempDir::new().unwrap();
    let database = v1_database(dir.path()).await;

    let store = Store::open(&database).await.unwrap();

    assert_eq!(store.schema_version().await.unwrap(), 2);
    let listed: Vec<String> = store
        .list_published(PublishedFilter::default())
        .await
        .unwrap()
        .iter()
        .map(|post| post.slug.to_string())
        .collect();
    assert_eq!(listed, ["live_post", "undated_live_post"]);
    for hidden in ["work_in_progress", "retired_post"] {
        assert!(store.get_published(&slug(hidden)).await.unwrap().is_none());
        assert!(
            store
                .get_published_assets(&slug(hidden))
                .await
                .unwrap()
                .is_empty()
        );
    }

    let live = store
        .get_published(&slug("live_post"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(live.id.to_string(), "01900000-0000-7000-8000-000000000001");
    let copy = &live.copy;
    assert_eq!(copy.revision, Revision(7), "the ETag basis must not move");
    assert_eq!(copy.default_language, lang("en"));
    assert_eq!(copy.tags, ["math", "typst"]);
    assert_eq!(
        copy.published_at.unwrap().to_string(),
        "2026-08-07T12:00:00Z"
    );
    let languages: Vec<&str> = copy
        .translations
        .iter()
        .map(|translation| translation.language.as_str())
        .collect();
    assert_eq!(languages, ["en", "fr", "zh"]);
    let en = copy.translation(&lang("en")).unwrap();
    assert_eq!(
        (
            en.title.as_str(),
            en.description.as_str(),
            en.source.as_str()
        ),
        ("Live post", "Served today", "= Live")
    );
    let en_render = copy.render(&lang("en")).unwrap();
    assert_eq!(
        en_render.html,
        "<!DOCTYPE html><html><body><h2>Live</h2><img src=\"/api/v1/posts/live_post/assets/pic.png\"></body></html>"
    );
    assert_eq!(en_render.renderer_version, "0.15.1");
    assert_eq!(en_render.input_hash, "a".repeat(64));
    assert_eq!(en_render.rendered_at.to_string(), "2026-09-01T10:00:01Z");
    assert_eq!(en_render.warnings[0].message, "kept warning");
    assert_eq!(copy.render(&lang("zh")).unwrap().renderer_version, "0.14.0");
    assert!(
        copy.render(&lang("fr")).is_none(),
        "a translation that never rendered stays listed without a render"
    );
    let paths: Vec<&str> = copy
        .asset_manifest
        .iter()
        .map(|asset| asset.path.as_str())
        .collect();
    assert_eq!(paths, ["data/table.csv", "pic.png"]);
    let pic = store
        .get_published_asset(&slug("live_post"), "pic.png")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        pic.content,
        [
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0xFF, 0x10
        ]
    );
    assert_eq!(pic.content_type, "image/png");
    assert_eq!(pic.content_hash, "e".repeat(64));

    let undated = store
        .get_published(&slug("undated_live_post"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(undated.copy.revision, Revision(3));
    assert!(undated.copy.published_at.is_none());
    assert_eq!(undated.copy.default_language, lang("zh"));
}

#[tokio::test]
async fn migration_leaves_working_copies_as_they_were() {
    let dir = TempDir::new().unwrap();
    let database = v1_database(dir.path()).await;
    let tables = [
        ("posts", "id"),
        ("post_tags", "post_id, tag"),
        ("post_translations", "post_id, language"),
        ("renders", "post_id, language"),
        ("assets", "post_id, path"),
    ];
    let before = {
        let pool = SqlitePoolOptions::new()
            .connect_with(SqliteConnectOptions::new().filename(&database))
            .await
            .unwrap();
        let mut dumps = Vec::new();
        for (table, order) in tables {
            let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
                "SELECT * FROM {table} ORDER BY {order}"
            )))
            .fetch_all(&pool)
            .await
            .unwrap();
            dumps.push(
                rows.iter()
                    .map(|row| format!("{row:?}"))
                    .collect::<Vec<_>>(),
            );
        }
        pool.close().await;
        dumps
    };

    let store = Store::open(&database).await.unwrap();

    for ((table, order), expected) in tables.into_iter().zip(before) {
        assert_eq!(
            dump(&store, table, order).await,
            expected,
            "{table} changed"
        );
    }
    let live = store.get_post(&slug("live_post")).await.unwrap().unwrap();
    assert_eq!(live.post.status, PostStatus::Published);
    assert_eq!(live.post.revision, Revision(7));
    assert_eq!(live.unpublished_changes(), Some(DraftChanges::default()));
    let draft = store
        .get_post(&slug("work_in_progress"))
        .await
        .unwrap()
        .unwrap();
    assert!(draft.published.is_none());
    assert_eq!(draft.translations.len(), 1);
    assert_eq!(draft.asset_manifest.len(), 1);
}

#[tokio::test]
async fn migrated_published_copy_is_independent_of_later_saves() {
    let dir = TempDir::new().unwrap();
    let database = v1_database(dir.path()).await;
    let store = Store::open(&database).await.unwrap();
    let s = slug("live_post");
    let before = format!("{:#?}", store.get_published(&s).await.unwrap().unwrap());

    let saved = store
        .upsert_translation(
            &s,
            Revision(7),
            TranslationInput {
                language: lang("en"),
                title: "Edited after the migration".into(),
                description: String::new(),
                source: "= Edited".into(),
            },
        )
        .await
        .unwrap();
    store
        .delete_asset(&s, Revision(8), "pic.png")
        .await
        .unwrap();

    assert_eq!(saved.post.revision, Revision(8));
    assert_eq!(
        format!("{:#?}", store.get_published(&s).await.unwrap().unwrap()),
        before
    );
    assert!(
        store
            .get_published_asset(&s, "pic.png")
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn reopening_a_migrated_database_is_a_no_op() {
    let dir = TempDir::new().unwrap();
    let database = v1_database(dir.path()).await;
    let first = Store::open(&database).await.unwrap();
    let before = dump(&first, "published_translations", "post_id, language").await;
    first.pool().close().await;

    let second = Store::open(&database).await.unwrap();

    assert_eq!(second.schema_version().await.unwrap(), 2);
    assert_eq!(
        dump(&second, "published_translations", "post_id, language").await,
        before
    );
}
