mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::{admin_json, build_in, database_path, get, send, send_raw, with_if_match};
use http_body_util::BodyExt;
use serde_json::json;
use sqlx::migrate::Migrator;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use tempfile::TempDir;

const V1_SCHEMA: &str = include_str!("../../snowblog-core/migrations/0001_schema.sql");
const V1_DATA: &str = include_str!("../../snowblog-core/tests/fixtures/migration/v1_data.sql");

const LIVE_POST_EN: &str = concat!(
    r#"{"id":"01900000-0000-7000-8000-000000000001","slug":"live_post","#,
    r#""languages":["en","fr","zh"],"default_language":"en","tags":["math","typst"],"#,
    r#""published_at":"2026-08-07T12:00:00Z","title":"Live post","description":"Served today","#,
    r#""language":"en","html":"<!DOCTYPE html><html><body><h2>Live</h2>"#,
    r#"<img src=\"/api/v1/posts/live_post/assets/pic.png\"></body></html>","#,
    r#""rendered_with":{"renderer_version":"0.15.1","rendered_at":"2026-09-01T10:00:01Z"}}"#,
);
const LIVE_POST_ZH: &str = concat!(
    r#"{"id":"01900000-0000-7000-8000-000000000001","slug":"live_post","#,
    r#""languages":["en","fr","zh"],"default_language":"en","tags":["math","typst"],"#,
    r#""published_at":"2026-08-07T12:00:00Z","title":"线上文章","description":"","#,
    r#""language":"zh","html":"<!DOCTYPE html><html><body><h2>线上</h2></body></html>","#,
    r#""rendered_with":{"renderer_version":"0.14.0","rendered_at":"2026-09-02T10:00:01Z"}}"#,
);
const POST_LIST: &str = concat!(
    r#"{"posts":[{"default_language":"en","description":"Served today","#,
    r#""id":"01900000-0000-7000-8000-000000000001","languages":["en","fr","zh"],"#,
    r#""published_at":"2026-08-07T12:00:00Z","slug":"live_post","tags":["math","typst"],"#,
    r#""title":"Live post"},{"default_language":"zh","description":"没有发布日期","#,
    r#""id":"01900000-0000-7000-8000-000000000002","languages":["zh"],"published_at":null,"#,
    r#""slug":"undated_live_post","tags":[],"title":"无日期"}]}"#,
);
const PIC_PNG: [u8; 11] = [
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0xFF, 0x10,
];

/// An app started over a database created by the schema that shipped before
/// the published copy existed.
async fn app_over_v1_database() -> common::TestApp {
    let dir = TempDir::new().unwrap();
    let migrations = dir.path().join("migrations");
    std::fs::create_dir(&migrations).unwrap();
    std::fs::write(migrations.join("0001_schema.sql"), V1_SCHEMA).unwrap();
    let pool = SqlitePoolOptions::new()
        .connect_with(
            SqliteConnectOptions::new()
                .filename(database_path(dir.path()))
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
    build_in(dir, true).await
}

async fn fetch(app: &common::TestApp, uri: &str) -> (StatusCode, Option<String>, Vec<u8>) {
    let response = send_raw(app, get(uri)).await;
    let status = response.status();
    let etag = response
        .headers()
        .get(header::ETAG)
        .map(|value| value.to_str().unwrap().to_string());
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, etag, body.to_vec())
}

async fn assert_pre_migration_public_surface(app: &common::TestApp) {
    let (status, etag, body) = fetch(app, "/api/v1/posts/live_post").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(String::from_utf8(body).unwrap(), LIVE_POST_EN);
    assert_eq!(etag.as_deref(), Some("\"7-en-aaaaaaaaaaaaaaaa-0.15.1\""));

    let (status, etag, body) = fetch(app, "/api/v1/posts/live_post?language=zh").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(String::from_utf8(body).unwrap(), LIVE_POST_ZH);
    assert_eq!(etag.as_deref(), Some("\"7-zh-bbbbbbbbbbbbbbbb-0.14.0\""));

    let (status, body) = send(app, get("/api/v1/posts/live_post?language=fr")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "language_not_available");

    let (status, _, body) = fetch(app, "/api/v1/posts").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(String::from_utf8(body).unwrap(), POST_LIST);

    let (status, etag, body) = fetch(app, "/api/v1/posts/live_post/assets/pic.png").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, PIC_PNG);
    assert_eq!(etag, Some(format!("\"{}\"", "e".repeat(64))));
    let (status, _, body) = fetch(app, "/api/v1/posts/live_post/assets/data/table.csv").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, b"a,b\n1,2\n");

    for hidden in [
        "/api/v1/posts/work_in_progress",
        "/api/v1/posts/work_in_progress/assets/draft.png",
        "/api/v1/posts/retired_post",
    ] {
        let (status, _, _) = fetch(app, hidden).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{hidden} became public");
    }

    let cached = Request::builder()
        .uri("/api/v1/posts/live_post")
        .header(header::IF_NONE_MATCH, "\"7-en-aaaaaaaaaaaaaaaa-0.15.1\"")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        send_raw(app, cached).await.status(),
        StatusCode::NOT_MODIFIED,
        "caches filled before the migration must stay valid"
    );
}

#[tokio::test]
async fn a_migrated_database_serves_the_same_public_bytes_and_etags() {
    let app = app_over_v1_database().await;

    assert_pre_migration_public_surface(&app).await;
}

#[tokio::test]
async fn saves_after_the_migration_do_not_reach_migrated_published_posts() {
    let app = app_over_v1_database().await;

    let (status, body) = send(
        &app,
        with_if_match(
            admin_json(
                "PUT",
                "/api/v1/admin/posts/live_post/translations/en",
                json!({"title": "Edited", "description": "Edited", "source": "= Edited"}),
            ),
            7,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["post"]["has_unpublished_changes"], true);
    let (status, _) = send(
        &app,
        with_if_match(
            admin_json(
                "DELETE",
                "/api/v1/admin/posts/live_post/assets/pic.png",
                json!(null),
            ),
            8,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    assert_pre_migration_public_surface(&app).await;
}
