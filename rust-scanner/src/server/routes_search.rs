use super::routes_data::load_dataset_cached;
use super::volume_cache::{load_persisted_volumes, CachedVolumeIndex};
use super::AppState;
use crate::search::{drive_key, SearchIndex, SearchQuery, SearchRow};
use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Deserialize)]
pub(super) struct SearchParams {
    #[serde(default)]
    q: String,
    #[serde(default)]
    filters: String,
    limit: Option<usize>,
    cursor: Option<String>,
    #[serde(default)]
    request_id: String,
}

#[derive(Serialize)]
struct SearchCoverage {
    indexed_roots: Vec<String>,
    fallback_roots: Vec<String>,
    indexed_entries: usize,
}

#[derive(Serialize)]
struct SearchResponse {
    items: Vec<SearchRow>,
    next_cursor: Option<String>,
    request_id: String,
    generation: u64,
    revision: u64,
    status: &'static str,
    coverage: SearchCoverage,
}

#[derive(Default)]
pub(super) struct SearchState {
    revision: u64,
    generation: u64,
    volumes: BTreeMap<String, Arc<CachedVolumeIndex>>,
    storage: Option<Arc<Value>>,
    fallback: Option<Arc<FallbackSearch>>,
}

struct FallbackSearch {
    index: SearchIndex,
    roots: Vec<String>,
}

fn fallback_from_storage(
    storage: Option<&Value>,
    volumes: &BTreeMap<String, Arc<CachedVolumeIndex>>,
) -> FallbackSearch {
    let mut rows = Vec::new();
    let mut roots = BTreeSet::new();
    let mut paths = BTreeSet::new();

    if let Some(storage) = storage {
        for drive in storage["drives"].as_array().into_iter().flatten() {
            if let Some(root) = drive["drive"].as_str().and_then(drive_key) {
                let root = root.to_ascii_uppercase();
                if !volumes.contains_key(&root) {
                    roots.insert(root);
                }
            }
        }
        for (section, is_dir) in [("largest_files", false), ("largest_dirs", true)] {
            for row in storage[section].as_array().into_iter().flatten() {
                let Some(path) = row["path"].as_str() else {
                    continue;
                };
                let Some(root) = drive_key(path) else {
                    continue;
                };
                let root = root.to_ascii_uppercase();
                if volumes.contains_key(&root) {
                    continue;
                }
                let path_key = path.replace('/', "\\").to_lowercase();
                if !paths.insert(path_key.clone()) {
                    continue;
                }
                roots.insert(root);
                let name = row["name"]
                    .as_str()
                    .unwrap_or_else(|| path.rsplit(['/', '\\']).next().unwrap_or(path));
                let timestamp = row["mtime"].as_u64().or_else(|| {
                    DateTime::parse_from_rfc3339(row["mtime"].as_str()?)
                        .ok()?
                        .timestamp()
                        .try_into()
                        .ok()
                });
                rows.push(SearchRow {
                    id: format!("scan:{}", blake3::hash(path_key.as_bytes()).to_hex()),
                    path: path.to_string(),
                    name: name.to_string(),
                    is_dir,
                    size_bytes: row["bytes"].as_u64().unwrap_or(0),
                    mtime: timestamp.unwrap_or(0),
                });
            }
        }
    }
    FallbackSearch {
        index: SearchIndex::new(rows),
        roots: roots.into_iter().collect(),
    }
}

fn same_volumes(
    a: &BTreeMap<String, Arc<CachedVolumeIndex>>,
    b: &BTreeMap<String, Arc<CachedVolumeIndex>>,
) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|((a_root, a), (b_root, b))| a_root == b_root && Arc::ptr_eq(a, b))
}

fn same_storage(a: Option<&Arc<Value>>, b: Option<&Arc<Value>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

struct SearchSnapshot {
    generation: u64,
    revision: u64,
    volumes: Vec<(String, Arc<CachedVolumeIndex>)>,
    fallback: Arc<FallbackSearch>,
}

fn search_snapshot(state: &AppState) -> SearchSnapshot {
    let mut current = state
        .search_state
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    let volumes = load_persisted_volumes(state);
    let storage = load_dataset_cached(state, "storage");

    let volumes_changed = !same_volumes(&current.volumes, &volumes);
    let scope_changed = current.volumes.keys().ne(volumes.keys());
    if volumes_changed
        || !same_storage(current.storage.as_ref(), storage.as_ref())
        || current.fallback.is_none()
    {
        current.fallback = Some(Arc::new(fallback_from_storage(
            storage.as_deref(),
            &volumes,
        )));
        current.revision += 1;
        if scope_changed || current.generation == 0 {
            current.generation += 1;
        }
        current.volumes = volumes;
        current.storage = storage;
    }

    SearchSnapshot {
        generation: current.generation,
        revision: current.revision,
        volumes: current
            .volumes
            .iter()
            .map(|(root, volume)| (root.clone(), Arc::clone(volume)))
            .collect(),
        fallback: Arc::clone(current.fallback.as_ref().expect("fallback is initialized")),
    }
}

fn cursor(
    state: &AppState,
    query: &SearchQuery,
    snapshot: &SearchSnapshot,
    offset: usize,
) -> String {
    let key = blake3::hash(state.session_token.as_bytes());
    let binding = format!(
        "{}:{}:{offset}:{query:?}",
        snapshot.generation, snapshot.revision
    );
    let tag = blake3::keyed_hash(key.as_bytes(), binding.as_bytes());
    format!("{offset}.{}", tag.to_hex())
}

fn error(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(json!({"error": message.into()}))).into_response()
}

pub(super) async fn api_search(
    State(state): State<Arc<AppState>>,
    Query(params): Query<SearchParams>,
) -> Response {
    if params.request_id.len() > 96 || params.cursor.as_ref().is_some_and(|value| value.len() > 96)
    {
        return error(
            StatusCode::BAD_REQUEST,
            "Search request ID or cursor is too long.",
        );
    }
    let query = match SearchQuery::parse(&params.q, &params.filters) {
        Ok(query) => query,
        Err(message) => return error(StatusCode::BAD_REQUEST, message),
    };
    let limit = params.limit.unwrap_or(50).clamp(1, 200);

    let result = tokio::task::spawn_blocking(move || {
        let snapshot = search_snapshot(&state);
        let offset = match params.cursor {
            Some(value) => {
                let position = value
                    .split_once('.')
                    .and_then(|(offset, _)| offset.parse().ok());
                match position {
                    Some(offset) if cursor(&state, &query, &snapshot, offset) == value => offset,
                    _ => {
                        return error(
                            StatusCode::CONFLICT,
                            "Search cursor expired. Restart from the first page.",
                        )
                    }
                }
            }
            None => 0,
        };

        let indexes: Vec<_> = snapshot
            .volumes
            .iter()
            .map(|(_, volume)| volume.search())
            .collect();
        let coverage = SearchCoverage {
            indexed_roots: snapshot
                .volumes
                .iter()
                .map(|(root, _)| root.clone())
                .collect(),
            fallback_roots: snapshot.fallback.roots.clone(),
            indexed_entries: indexes.iter().map(|index| index.len()).sum(),
        };
        let page = SearchIndex::search_many(
            indexes.into_iter().chain([&snapshot.fallback.index]),
            &query,
            offset,
            limit,
        );
        let status = if coverage.indexed_roots.is_empty() || !coverage.fallback_roots.is_empty() {
            "partial"
        } else {
            "stale"
        };

        (
            [(header::CACHE_CONTROL, "no-store")],
            Json(SearchResponse {
                items: page.items,
                next_cursor: page
                    .next_offset
                    .map(|offset| cursor(&state, &query, &snapshot, offset)),
                request_id: params.request_id,
                generation: snapshot.generation,
                revision: snapshot.revision,
                status,
                coverage,
            }),
        )
            .into_response()
    })
    .await;

    result.unwrap_or_else(|_| {
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Search could not be completed.",
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{IndexedEntry, VolumeIndex};
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};
    use tower::ServiceExt;

    struct Fixture {
        data_dir: PathBuf,
        state: Arc<AppState>,
    }

    impl Fixture {
        fn new() -> Self {
            let data_dir = std::env::current_dir()
                .unwrap()
                .join("target")
                .join(format!(
                    "search-fixture-{}-{}",
                    std::process::id(),
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap()
                        .as_nanos(),
                ));
            fs::create_dir_all(&data_dir).unwrap();
            let state = AppState::new_for_test("127.0.0.1".into(), 8742, data_dir.clone());
            Self { data_dir, state }
        }

        async fn get(&self, uri: &str, authenticated: bool) -> (StatusCode, Value) {
            let mut request = Request::builder()
                .uri(uri)
                .header(header::HOST, "127.0.0.1:8742");
            if authenticated {
                request = request.header("x-atlas-token", self.state.session_token.as_str());
            }
            let response = super::super::build_router(Arc::clone(&self.state))
                .oneshot(request.body(Body::empty()).unwrap())
                .await
                .unwrap();
            let status = response.status();
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            (status, serde_json::from_slice(&bytes).unwrap())
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.data_dir);
        }
    }

    fn indexed_row(frn: u64, name: String) -> IndexedEntry {
        IndexedEntry {
            frn,
            parent_frn: 5,
            path: format!("E:\\{name}"),
            name,
            is_dir: false,
            attributes: 0,
            allocated_size: frn,
            mtime: 1000,
            ctime: 1000,
            in_recycle_bin: false,
        }
    }

    #[tokio::test]
    async fn search_api_paginates_the_full_index_and_invalidates_modified_snapshots() {
        let fixture = Fixture::new();
        let mut index = VolumeIndex {
            version: 1,
            volume_serial: 100,
            journal_id: 200,
            last_usn: 300,
            drive_root: "E:\\".into(),
            updated_at_unix: 1000,
            entries: (10..250)
                .map(|frn| (frn, indexed_row(frn, format!("irrelevant-{frn}.bin"))))
                .collect(),
        };
        index.entries.insert(1, indexed_row(1, "needle".into()));
        index
            .entries
            .insert(2, indexed_row(2, "needle-02.rvt".into()));
        index
            .entries
            .insert(3, indexed_row(3, "other needle.rvt".into()));
        let mut recycled = indexed_row(4, "needle-recycled.rvt".into());
        recycled.in_recycle_bin = true;
        index.entries.insert(4, recycled);
        index.save(&fixture.data_dir).unwrap();

        let (status, _) = fixture.get("/api/search?q=needle", false).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let (status, first) = fixture
            .get("/api/search?q=needle&limit=1&request_id=first", true)
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(first["request_id"], "first");
        assert_eq!(first["coverage"]["indexed_entries"], 243);
        assert_eq!(first["items"][0]["name"], "needle");
        let next = first["next_cursor"].as_str().unwrap();

        let uri = format!("/api/search?q=needle&limit=5&cursor={next}&request_id=latest");
        let (status, page) = fixture.get(&uri, true).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(page["request_id"], "latest");
        assert_eq!(page["generation"], first["generation"]);
        assert_eq!(page["revision"], first["revision"]);
        assert_eq!(page["items"][0]["name"], "needle-02.rvt");
        assert_eq!(page["items"][1]["name"], "other needle.rvt");
        assert_eq!(page["items"].as_array().unwrap().len(), 2);
        assert!(page["next_cursor"].is_null());

        let (status, _) = fixture
            .get(&format!("/api/search?q=other&cursor={next}"), true)
            .await;
        assert_eq!(status, StatusCode::CONFLICT);

        index.last_usn += 1;
        index.entries.insert(
            6,
            indexed_row(6, "needle-06-with-new-unique-name.rvt".into()),
        );
        index.save(&fixture.data_dir).unwrap();
        let (status, _) = fixture.get(&uri, true).await;
        assert_eq!(status, StatusCode::CONFLICT);
        let (status, result) = fixture.get("/api/search?q=needle&limit=10", true).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(result["items"].as_array().unwrap().len(), 4);
        assert!(result["revision"].as_u64().unwrap() > first["revision"].as_u64().unwrap());
    }

    #[tokio::test]
    async fn search_api_reports_partial_summary_coverage_and_rejects_unknown_filters() {
        let fixture = Fixture::new();
        fs::write(fixture.data_dir.join("storage.json"), json!({
            "drives": [{"drive": "E:"}],
            "largest_files": [{"name":"summary.rvt","path":r"E:\summary.rvt","bytes":9,"mtime":"2026-01-01T12:30:00Z"}],
        }).to_string()).unwrap();

        let (status, result) = fixture
            .get("/api/search?q=*.rvt&request_id=summary", true)
            .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(result["status"], "partial");
        assert_eq!(result["coverage"]["indexed_roots"], json!([]));
        assert_eq!(result["coverage"]["fallback_roots"], json!(["E:"]));
        assert_eq!(result["items"][0]["name"], "summary.rvt");
        assert_eq!(result["items"][0]["mtime"], 1767270600);

        let (status, _) = fixture.get("/api/search?q=duplicate%3Atrue", true).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
}
