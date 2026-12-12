use std::time::Duration;

use crate::store::StoreError;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum StoreOperation {
    GetPost,
    ListPosts,
    CreatePost,
    UpdatePostMeta,
    SetStatus,
    DeletePost,
    SaveTranslation,
    DeleteTranslation,
    SaveAsset,
    DeleteAsset,
    GetAsset,
    GetAssets,
    ReplaceRender,
    GetPublished,
    ListPublished,
    ListPublishedSummaries,
    GetPublishedAsset,
    GetPublishedAssetRef,
    GetPublishedAssets,
    ReplacePublishedRender,
    DiscardDraft,
}

impl StoreOperation {
    pub const ALL: [Self; 21] = [
        Self::GetPost,
        Self::ListPosts,
        Self::CreatePost,
        Self::UpdatePostMeta,
        Self::SetStatus,
        Self::DeletePost,
        Self::SaveTranslation,
        Self::DeleteTranslation,
        Self::SaveAsset,
        Self::DeleteAsset,
        Self::GetAsset,
        Self::GetAssets,
        Self::ReplaceRender,
        Self::GetPublished,
        Self::ListPublished,
        Self::ListPublishedSummaries,
        Self::GetPublishedAsset,
        Self::GetPublishedAssetRef,
        Self::GetPublishedAssets,
        Self::ReplacePublishedRender,
        Self::DiscardDraft,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::GetPost => "get_post",
            Self::ListPosts => "list_posts",
            Self::CreatePost => "create_post",
            Self::UpdatePostMeta => "update_post_meta",
            Self::SetStatus => "set_status",
            Self::DeletePost => "delete_post",
            Self::SaveTranslation => "save_translation",
            Self::DeleteTranslation => "delete_translation",
            Self::SaveAsset => "save_asset",
            Self::DeleteAsset => "delete_asset",
            Self::GetAsset => "get_asset",
            Self::GetAssets => "get_assets",
            Self::ReplaceRender => "replace_render",
            Self::GetPublished => "get_published",
            Self::ListPublished => "list_published",
            Self::ListPublishedSummaries => "list_published_summaries",
            Self::GetPublishedAsset => "get_published_asset",
            Self::GetPublishedAssetRef => "get_published_asset_ref",
            Self::GetPublishedAssets => "get_published_assets",
            Self::ReplacePublishedRender => "replace_published_render",
            Self::DiscardDraft => "discard_draft",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum StoreResult {
    Ok,
    Error,
}

impl StoreResult {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Error => "error",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum SqliteContention {
    Busy,
    Locked,
}

impl SqliteContention {
    pub const ALL: [Self; 2] = [Self::Busy, Self::Locked];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Busy => "busy",
            Self::Locked => "locked",
        }
    }

    pub(crate) const fn from_primary_code(code: u32) -> Option<Self> {
        match code {
            5 => Some(Self::Busy),
            6 => Some(Self::Locked),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum RenderOperation {
    Preview,
    Persisted,
    Rerender,
}

impl RenderOperation {
    pub const ALL: [Self; 3] = [Self::Preview, Self::Persisted, Self::Rerender];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Preview => "preview",
            Self::Persisted => "persisted",
            Self::Rerender => "rerender",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum RenderOutcome {
    Success,
    Failure,
    Discarded,
}

impl RenderOutcome {
    pub const ALL: [Self; 3] = [Self::Success, Self::Failure, Self::Discarded];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Discarded => "discarded",
        }
    }

    const fn duration_result(self) -> &'static str {
        match self {
            Self::Success | Self::Discarded => "success",
            Self::Failure => "failure",
        }
    }
}

pub fn initialize_event_counters() {
    metrics::describe_counter!(
        "snowblog_render_attempts_total",
        "Render attempts by operation and outcome."
    );
    metrics::describe_counter!(
        "snowblog_sqlite_contention_total",
        "SQLite busy and locked events by store operation."
    );
    for operation in RenderOperation::ALL {
        for outcome in RenderOutcome::ALL {
            metrics::counter!(
                "snowblog_render_attempts_total",
                "operation" => operation.as_str(),
                "outcome" => outcome.as_str(),
            )
            .increment(0);
        }
    }
    for operation in StoreOperation::ALL {
        for kind in SqliteContention::ALL {
            metrics::counter!(
                "snowblog_sqlite_contention_total",
                "operation" => operation.as_str(),
                "kind" => kind.as_str(),
            )
            .increment(0);
        }
    }
}

pub fn record_store<T>(
    operation: StoreOperation,
    result: &Result<T, StoreError>,
    duration: Duration,
) {
    let metric_result = result
        .as_ref()
        .map_or_else(StoreError::metric_result, |_| StoreResult::Ok);
    metrics::counter!(
        "snowblog_store_operations_total",
        "operation" => operation.as_str(),
        "result" => metric_result.as_str(),
    )
    .increment(1);
    metrics::histogram!(
        "snowblog_store_operation_duration_seconds",
        "operation" => operation.as_str(),
    )
    .record(duration.as_secs_f64());
    if let Some(kind) = result
        .as_ref()
        .err()
        .and_then(StoreError::sqlite_contention)
    {
        metrics::counter!(
            "snowblog_sqlite_contention_total",
            "operation" => operation.as_str(),
            "kind" => kind.as_str(),
        )
        .increment(1);
    }
}

pub fn record_render_attempt(operation: RenderOperation, outcome: RenderOutcome) {
    metrics::counter!(
        "snowblog_render_attempts_total",
        "operation" => operation.as_str(),
        "outcome" => outcome.as_str(),
    )
    .increment(1);
}

pub fn record_render_duration(
    operation: RenderOperation,
    outcome: RenderOutcome,
    duration: Duration,
) {
    metrics::histogram!(
        "snowblog_render_duration_seconds",
        "operation" => operation.as_str(),
        "result" => outcome.duration_result(),
    )
    .record(duration.as_secs_f64());
}
