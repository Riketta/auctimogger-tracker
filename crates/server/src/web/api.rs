//! JSON API surface, feed downloads, the embedded addon bundle, and the
//! token-gated mutation endpoints (watchlist add/remove, manual fetch). Page
//! handlers live in [`pages`].

#![allow(clippy::unused_async)]

use std::{
    collections::HashMap,
    sync::Arc,
    time::Instant,
};

use amtracker_core::{
    domain::{
        Category,
        DatabaseSnapshot,
        FeedFormat,
        ItemDayRow,
        PayloadKind,
        Span,
        TargetId,
    },
    error::{
        StoreError,
        SyncError,
    },
    services::{
        addon_sync::read_carrier_header,
        cycle::CycleOutcome,
    },
};
use axum::{
    extract::{
        Path,
        Query,
        State,
    },
    http::{
        header,
        HeaderMap,
        StatusCode,
    },
    response::{
        IntoResponse,
        Response,
    },
    Json,
};
use serde::{
    Deserialize,
    Serialize,
};

use super::{
    browse_query_params,
    cache::HISTORY_MAX_DAYS,
    category_option,
    expected_api_token,
    known_target,
    log_failure,
    non_empty_param,
    required_target,
    target_param,
    AppState,
};

/// The bearer value presented by the request, if well-formed.
fn provided_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
}

/// Length-checked, constant-time-ish comparison: the XOR fold visits every
/// byte pair regardless of where a difference sits, so token bytes do not
/// leak through early-exit timing (length still does; tokens are not secret
/// from the operator).
pub(crate) fn tokens_match(provided: &str, expected: &str) -> bool {
    if provided.len() != expected.len() {
        return false;
    }
    let diff = provided.bytes().zip(expected.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b));
    diff == 0
}

/// The authorization verdict for one request given the expected token
/// (`None` = open mode) and the presented bearer value.
pub(crate) fn authorize_result(
    expected: Option<&str>,
    provided: Option<&str>,
) -> Result<(), Box<Response>> {
    let Some(expected) = expected else {
        return Ok(());
    };
    match provided {
        Some(token) if tokens_match(token, expected) => Ok(()),
        _ => Err(Box::new(unauthorized_response())),
    }
}

fn unauthorized_response() -> Response {
    let mut response =
        (StatusCode::UNAUTHORIZED, "invalid or missing bearer token\n").into_response();
    response
        .headers_mut()
        .insert(header::WWW_AUTHENTICATE, header::HeaderValue::from_static("Bearer"));
    response
}

fn authorize(state: &AppState, headers: &HeaderMap) -> Result<(), Box<Response>> {
    authorize_result(expected_api_token(&state.config).as_deref(), provided_token(headers))
}

/// Logs the failure at full fidelity and returns a generic 500 body:
/// internals (SQL text, paths) stay in the server log, never on the wire.
/// Any error flavor funnels through here — store failures and
/// blocking-task join failures alike.
fn internal_error(scope: &'static str, error: &impl std::fmt::Display) -> Response {
    log_failure(scope, error);
    (StatusCode::INTERNAL_SERVER_ERROR, "internal server error\n").into_response()
}

// ------------------------------------------------------------------- feeds

/// How the v3 carrier opened: a plain table assigned to a global, from before
/// the addon had a market loader of its own. A file that starts this way was
/// published by a tracker older than feed v4.
const LEGACY_CARRIER_PREFIX: &[u8] = b"AuctiMoggerTrackerFeed";

/// The feed version a JSON twin declares, read from the head of the document:
/// `version` is the first key the twin writes. `None` when the head declares
/// none.
fn twin_version(bytes: &[u8]) -> Option<i64> {
    const HEAD: usize = 256;
    let text = std::str::from_utf8(bytes).ok()?;
    let head = text.get(..bytes.len().min(HEAD))?;
    let after_key = head.trim_start().strip_prefix('{')?.trim_start();
    let after_key = after_key.strip_prefix("\"version\"")?.trim_start();
    let digits = after_key.strip_prefix(':')?.trim_start();
    let end = digits.find(|c: char| !c.is_ascii_digit()).unwrap_or(digits.len());
    digits.get(..end)?.parse().ok()
}

/// Why a published feed file is not served, or `None` when it is. The Lua
/// carrier has to be a market file of the feed version this tracker publishes,
/// for the target asked for — the file the addon loads; its header is read with
/// the parser `addon-sync` checks a download with. The JSON twin has to declare
/// that version.
///
/// A redeploy keeps the feed volume, so without this check a file an older
/// tracker published would be served until the next cycle republishes it, and
/// the current addon cannot load it.
fn refused_feed(bytes: &[u8], target: &str, format: FeedFormat) -> Option<String> {
    let current = i64::from(DatabaseSnapshot::FEED_VERSION);
    match format {
        FeedFormat::Lua => {
            if bytes.starts_with(LEGACY_CARRIER_PREFIX) {
                return Some("it is a version 3 feed, published by an older tracker".to_owned());
            }
            match read_carrier_header(bytes) {
                Ok(header) if header.version == current && header.target == target => None,
                Ok(header) => Some(format!(
                    "it is feed version {} for market '{}' and not version {current} for '{target}'",
                    header.version, header.target
                )),
                Err(error) => Some(match error {
                    SyncError::Verify(message) => message,
                    other => other.to_string(),
                }),
            }
        }
        FeedFormat::Json => match twin_version(bytes) {
            Some(version) if version == current => None,
            Some(version) => {
                Some(format!("it is the JSON twin of feed version {version} and not of {current}"))
            }
            None => Some("it declares no feed version".to_owned()),
        },
    }
}

/// What a feed route has for one target: the published file, or the 404 that
/// says why nothing is served.
enum FeedFile {
    /// The file, in the feed version this tracker serves.
    Served(Vec<u8>),
    /// Nothing is served for the target, and the response says why.
    NotFound(Response),
}

/// Reads the file the scheduler published for the target, and checks that it
/// is one this tracker serves ([`refused_feed`]). Nothing published and a
/// refused file both read as a 404 to a client; the body says which.
fn read_published_feed(
    state: &AppState,
    target: &TargetId,
    format: FeedFormat,
) -> Result<FeedFile, StoreError> {
    let Some(bytes) = state.publisher.read(target, format)? else {
        return Ok(FeedFile::NotFound(
            (
                StatusCode::NOT_FOUND,
                format!("no feed published yet for target '{}'", target.as_str()),
            )
                .into_response(),
        ));
    };
    match refused_feed(&bytes, target.as_str(), format) {
        None => Ok(FeedFile::Served(bytes)),
        Some(reason) => {
            tracing::warn!(
                target = %target.as_str(),
                format = ?format,
                reason = %reason,
                "published feed refused: it is not of the current feed version"
            );
            Ok(FeedFile::NotFound(
                (
                    StatusCode::NOT_FOUND,
                    format!(
                        "the feed published for target '{}' is not served: {reason}. A successful \
                         fetch cycle publishes it again in the current format.",
                        target.as_str()
                    ),
                )
                    .into_response(),
            ))
        }
    }
}

/// `GET /feed.lua?target=` — the published carrier: the v4 market file the
/// `AuctiMoggerDatabase` addon loads (`addon/SPEC.md`, section 5), served
/// verbatim from the copy the scheduler publishes after each successful
/// cycle (throttled by `server.feed_publish_secs`). A request never rebuilds
/// the market; 404 until the first publication, and for a file on disk that
/// is not of this feed version (one an older tracker left behind).
pub(crate) async fn feed_lua(
    state: State<Arc<AppState>>,
    params: Query<HashMap<String, String>>,
) -> Response {
    let target = match target_param(&params, &state.config) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    // A multi-megabyte file read: keep it off the async workers.
    let read = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        move || read_published_feed(&state, &target, FeedFormat::Lua)
    });
    match read.await {
        Ok(Ok(FeedFile::Served(bytes))) => (
            [
                (header::CONTENT_TYPE, "text/x-lua; charset=utf-8"),
                (header::CONTENT_DISPOSITION, "attachment; filename=\"feed.lua\""),
            ],
            bytes,
        )
            .into_response(),
        Ok(Ok(FeedFile::NotFound(response))) => response,
        Ok(Err(error)) => super::render::store_error_page(error).await,
        Err(error) => super::render::store_error_page(StoreError::Backend(error.to_string())).await,
    }
}

// ------------------------------------------------------------ addon bundle

/// `GET /api/addon/manifest` — the manifest of the `AuctiMogger` Database
/// addon embedded in this binary (`addon/SPEC.md`, section 6.7): every file
/// with its
/// path, SHA-256 and size. It is what `auctimogger-tracker addon-sync`
/// installs from, so the addon a tracker hands out always reads the feed
/// format that tracker serves.
pub(crate) async fn addon_manifest() -> Response {
    (
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CACHE_CONTROL, crate::addon_bundle::CACHE_CONTROL),
        ],
        crate::addon_bundle::manifest(),
    )
        .into_response()
}

/// `GET /api/addon/file/{*path}` — one embedded addon file, verbatim. Only a
/// path of the manifest answers; anything else — an unknown name, a `..`
/// segment — is 404, because the lookup reads the embedded table and never
/// the filesystem.
pub(crate) async fn addon_file(Path(path): Path<String>) -> Response {
    match crate::addon_bundle::lookup(&path) {
        Some(file) => (
            [
                (header::CONTENT_TYPE, crate::addon_bundle::content_type(file.path)),
                (header::CACHE_CONTROL, crate::addon_bundle::CACHE_CONTROL),
            ],
            file.bytes,
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, "no such addon file\n").into_response(),
    }
}

// -------------------------------------------------------------------- api

/// `GET /api/health` — per-target snapshot freshness for scripts/monitors.
pub(crate) async fn api_health(State(state): State<Arc<AppState>>) -> Response {
    let health = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        move || state.health.health()
    });
    match health.await {
        Ok(Ok(health)) => Json(serde_json::json!({
            "targets": health.iter().map(|t| serde_json::json!({
                "target": t.target.as_str(),
                "kinds": t.kinds.iter().map(|k| serde_json::json!({
                    "kind": k.kind.as_str(),
                    "latest": k.latest.as_ref().map(|m| serde_json::json!({
                        "fetchedAt": m.fetched_at,
                        "sourceLastModified": m.source_last_modified,
                        "entryCount": m.entry_count,
                        "droppedCount": m.dropped_count,
                        "status": m.status.as_str(),
                    })),
                    "ageSeconds": k.age_seconds,
                })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        }))
        .into_response(),
        Ok(Err(error)) => internal_error("health", &error),
        Err(error) => internal_error("health-join", &error),
    }
}

#[derive(Deserialize)]
pub(crate) struct SearchParams {
    q: String,
    #[serde(default = "default_limit")]
    limit: usize,
    #[serde(default)]
    offset: usize,
}

fn default_limit() -> usize {
    20
}

/// JSON shape for one item reference (API contract, camelCase on the wire).
fn item_json(item: &amtracker_core::domain::ItemRef) -> serde_json::Value {
    match item {
        amtracker_core::domain::ItemRef::Item { item_id } => {
            serde_json::json!({ "type": "item", "itemID": item_id })
        }
        amtracker_core::domain::ItemRef::Pet { species, level, quality, breed } => {
            serde_json::json!({
                "type": "pet",
                "speciesID": species,
                "level": level,
                "qualityID": quality,
                "breedID": breed,
            })
        }
    }
}

/// `GET /api/search?q=&limit=&offset=` — kind-aware catalog search
/// (completions and browse pages; page with `offset` until `hasMore` is
/// false).
pub(crate) async fn api_search(
    State(state): State<Arc<AppState>>,
    Query(params): Query<SearchParams>,
) -> Response {
    let limit = params.limit.clamp(1, 200);
    let offset = params.offset;
    let hits = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let q = params.q.clone();
        move || state.search.search(&q, limit, offset)
    });
    match hits.await {
        Ok(Ok(hits)) => {
            let has_more = hits.len() == limit;
            Json(serde_json::json!({
                "offset": offset,
                "limit": limit,
                "hasMore": has_more,
                "hits": hits.iter().map(|hit| match hit {
                    amtracker_core::domain::SearchHit::Item(record) => serde_json::json!({
                        "type": "item",
                        "itemID": record.item_id,
                        "name": record.name,
                        "itemClass": record.item_class,
                        "quality": record.quality,
                    }),
                    amtracker_core::domain::SearchHit::Pet(record) => serde_json::json!({
                        "type": "pet",
                        "speciesID": record.species_id,
                        "name": record.name,
                    }),
                })
                .collect::<Vec<_>>(),
            }))
            .into_response()
        }
        Ok(Err(error)) => internal_error("search", &error),
        Err(error) => internal_error("search-join", &error),
    }
}

/// `GET /api` — machine-readable directory: every endpoint with its summary,
/// plus links to the `OpenAPI` document and the rendered docs page. An agent
/// (or curl) can discover the whole JSON API + feed surface from here.
pub(crate) async fn api_index() -> Response {
    let spec = super::openapi::spec();
    let mut endpoints = Vec::new();
    if let Some(paths) = spec["paths"].as_object() {
        for (path, operations) in paths {
            // Iterate the operations themselves (not a fixed method list) so
            // a future put/patch cannot be silently dropped; the JSON map is
            // alphabetically ordered, so the sweep is deterministic.
            let mut methods = Vec::new();
            if let Some(ops) = operations.as_object() {
                for (method, op) in ops {
                    methods.push(serde_json::json!({
                        "method": method.to_uppercase(),
                        "summary": op["summary"].as_str().unwrap_or_default(),
                    }));
                }
            }
            endpoints.push(serde_json::json!({ "path": path, "operations": methods }));
        }
    }
    Json(serde_json::json!({
        "service": "auctimogger-tracker",
        "version": env!("CARGO_PKG_VERSION"),
        "description": "Local market-memory API over WoW auction data. Prices are integers in copper (10,000 copper = 1 gold); day values are UTC day numbers.",
        "openapi": "/api/openapi.json",
        "docs": "/api/docs",
        "feeds": ["/feed.lua", "/api/feed.json"],
        "addon": "/api/addon/manifest",
        "endpoints": endpoints,
    }))
    .into_response()
}

/// `GET /api/openapi.json` — the `OpenAPI` 3.1 document describing the whole
/// JSON API + feed surface; the same value the docs page renders. The spec is
/// an immutable `&'static Value`, so it is serialized in place (no clone).
pub(crate) async fn api_openapi() -> Response {
    Json(super::openapi::spec()).into_response()
}

/// `GET /api/history?target=&category=&days=` — bulk per-item-per-day
/// aggregates for every item/pet with fold data in the window: the
/// analysis-grade payload for scripts (one call covers the whole market;
/// every price field is integer copper, days are UTC day numbers). Without
/// `category`, rows of all three categories are concatenated (each row names
/// its `category`); with it, only that category's rows.
///
/// Rows come from a per-category cache covering the longest servable window,
/// read at most once per prepared-scan TTL: `days` is a filter over it, so
/// neither the requested window nor repeated calls multiply whole-market
/// reads.
pub(crate) async fn api_history(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let target = match required_target(&params, &state.config) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let category = match category_option(&params) {
        Ok(category) => category,
        Err(response) => return *response,
    };
    let days = params
        .get("days")
        .and_then(|v| v.parse::<i64>().ok())
        .map_or(7, |v| v.clamp(1, HISTORY_MAX_DAYS));
    // The window reads (and the serialization of ~10^5 rows) are blocking
    // work: keep them off the async workers.
    let body = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        move || -> Result<Vec<u8>, StoreError> {
            let today = amtracker_core::domain::utc_day(state.clock.now());
            let since_day = today.saturating_sub(days - 1);
            let categories: &[Category] =
                category.as_ref().map_or(&Category::ALL[..], std::slice::from_ref);
            // One cached read per category; `days` never widens or narrows
            // the read, it only selects from the cached window.
            let mut cached: Vec<Arc<Vec<ItemDayRow>>> = Vec::with_capacity(categories.len());
            for category in categories {
                cached.push(state.response_cache.history_rows(&target, *category, || {
                    state.history.item_day_rows(&target, today - HISTORY_MAX_DAYS + 1, *category)
                })?);
            }
            // Categories in canonical order, each category's rows in the
            // store's (day, kind, id) order — the documented row order.
            let rows: Vec<&ItemDayRow> = cached
                .iter()
                .flat_map(|rows| rows.iter().filter(|row| row.day >= since_day))
                .collect();
            render_history(&target, category, days, since_day, &rows)
        }
    });
    match body.await {
        Ok(Ok(bytes)) => ([(header::CONTENT_TYPE, "application/json")], bytes).into_response(),
        Ok(Err(error)) => internal_error("history", &error),
        Err(error) => internal_error("history-join", &error),
    }
}

/// The `/api/history` envelope, serialized straight from the cached rows — no
/// intermediate `Value` tree, which a 30-day whole-market payload (~10^5
/// rows) would build and drop on every request.
fn render_history(
    target: &amtracker_core::domain::TargetId,
    category: Option<Category>,
    days: i64,
    since_day: i64,
    rows: &[&ItemDayRow],
) -> Result<Vec<u8>, StoreError> {
    let response = HistoryResponse {
        target: target.as_str(),
        category: category.map_or_else(|| "all".to_string(), |c| c.as_str().to_string()),
        days,
        since_day,
        rows: HistoryRows(rows),
    };
    serde_json::to_vec(&response).map_err(|e| StoreError::Backend(format!("history render: {e}")))
}

/// The wire shape of one history row (camelCase, same as [`item_json`]).
#[derive(Serialize)]
struct HistoryRow<'a> {
    item: HistoryItem,
    category: &'a str,
    day: i64,
    #[serde(rename = "listingCount")]
    listing_count: u64,
    #[serde(rename = "qtySum")]
    qty_sum: i64,
    min: i64,
    p05: i64,
    median: i64,
    mad: i64,
}

impl<'a> From<&'a ItemDayRow> for HistoryRow<'a> {
    fn from(row: &'a ItemDayRow) -> Self {
        Self {
            item: HistoryItem::of(&row.item),
            category: row.category.as_str(),
            day: row.day,
            listing_count: row.listing_count,
            qty_sum: row.qty_sum,
            min: row.min,
            p05: row.p05,
            median: row.median,
            mad: row.mad,
        }
    }
}

/// Tagged item identity: `{"type":"item","itemID":n}` or the pet tuple.
#[derive(Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum HistoryItem {
    Item {
        #[serde(rename = "itemID")]
        item_id: i64,
    },
    Pet {
        #[serde(rename = "speciesID")]
        species: i64,
        level: i64,
        #[serde(rename = "qualityID")]
        quality: i64,
        #[serde(rename = "breedID")]
        breed: i64,
    },
}

impl HistoryItem {
    fn of(item: &amtracker_core::domain::ItemRef) -> Self {
        match *item {
            amtracker_core::domain::ItemRef::Item { item_id } => Self::Item { item_id },
            amtracker_core::domain::ItemRef::Pet { species, level, quality, breed } => Self::Pet {
                species,
                level: i64::from(level),
                quality: i64::from(quality),
                breed: i64::from(breed),
            },
        }
    }
}

/// The row array, streamed one row at a time.
struct HistoryRows<'a>(&'a [&'a ItemDayRow]);

impl Serialize for HistoryRows<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.iter().copied().map(HistoryRow::from))
    }
}

#[derive(Serialize)]
struct HistoryResponse<'a> {
    target: &'a str,
    category: String,
    days: i64,
    /// First day included (UTC day number).
    #[serde(rename = "sinceDay")]
    since_day: i64,
    rows: HistoryRows<'a>,
}

/// Wire shape of one ranked live deal (the `Opportunity` schema). Next to
/// the score components it carries the evidence a buyer reads beside them:
/// the sold/expired ledger counts, days of supply, the 30-day low and the
/// vendor floor.
fn opportunity_json(o: &amtracker_core::services::opportunity::Opportunity) -> serde_json::Value {
    serde_json::json!({
        "item": item_json(&o.item),
        "category": o.category.as_str(),
        "median7": o.median7,
        "floorNow": o.floor_now,
        "floorQty": o.floor_qty,
        "listedNow": o.listed_now,
        "value7": o.value7,
        "soldMedian14": o.sold_median14,
        "valueSource": o.value_source.as_str(),
        "discount": o.discount,
        "reliability": o.reliability,
        "churnPerDay": o.churn_per_day,
        "stability": o.stability,
        "samples7": o.samples7,
        "confidence": o.confidence,
        "score": o.score,
        "daysSinceLastSale": o.days_since_last_sale,
        "closuresSinceLastSale": o.closures_since_last_sale,
        "soldCount": o.sold_count,
        "expiredCount": o.expired_count,
        "supplyDays": o.supply_days,
        "lowRank30d": o.low_rank_30d,
        "vendorPrice": o.vendor_price,
    })
}

/// Wire shape of one gone-today deal (the `MissedDeal` schema).
fn missed_deal_json(deal: &amtracker_core::services::opportunity::MissedDeal) -> serde_json::Value {
    serde_json::json!({
        "item": item_json(&deal.item),
        "category": deal.category.as_str(),
        "seenFloor": deal.seen_floor,
        "seenFloorQty": deal.seen_floor_qty,
        "liveFloor": deal.live_floor,
        "value7": deal.value7,
        "soldMedian14": deal.sold_median14,
        "valueSource": deal.value_source.as_str(),
        "discount": deal.discount,
        "reliability": deal.reliability,
        "samples7": deal.samples7,
        "soldCount": deal.sold_count,
        "expiredCount": deal.expired_count,
    })
}

/// `GET /api/opportunities?target=&category=&min_churn=&limit=&sort=` — LIVE
/// deals: only what the newest snapshot still lists, discounted against the
/// item's quantity-weighted 7-day value. Without `category`, one response
/// keyed by all three categories; with it, the bare single-category shape
/// plus the snapshot its prices come from. Every row names its category.
/// `sort` is `score` (default) or `last_sale` (stalest first). Deals seen
/// today but already gone live in `/api/missed-deals`.
pub(crate) async fn api_opportunities(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let target = match required_target(&params, &state.config) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let category = match category_option(&params) {
        Ok(category) => category,
        Err(response) => return *response,
    };
    let min_churn = super::min_churn_param(&params);
    // Uncapped by contract: whole-ranking pulls ask for the entire market.
    let limit = params.get("limit").and_then(|v| v.parse().ok()).unwrap_or(50);
    let sort_param = params.get("sort").map_or("score", String::as_str);
    let Some(sort) = amtracker_core::services::opportunity::OpportunitySort::parse(sort_param)
    else {
        return (
            StatusCode::BAD_REQUEST,
            format!("unknown sort '{sort_param}' (expected score|last_sale)"),
        )
            .into_response();
    };
    let list = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        move || {
            let categories: Vec<Category> = match category {
                Some(category) => vec![category],
                None => Category::ALL.to_vec(),
            };
            categories
                .iter()
                .map(|category| {
                    let rows = state
                        .opportunities
                        .opportunities(&target, *category, min_churn, limit, sort)?;
                    // Read after the (possibly cold) scan, so the snapshot
                    // described is the one the rows' prices come from.
                    let live = state.opportunities.live_snapshot(&target, *category);
                    Ok((*category, rows, live))
                })
                .collect::<Result<Vec<_>, StoreError>>()
        }
    });
    match list.await {
        Ok(Ok(list)) => {
            let ranked = |rows: &[amtracker_core::services::opportunity::Opportunity]| {
                rows.iter().map(opportunity_json).collect::<Vec<_>>()
            };
            match category {
                Some(category) => {
                    let empty: Vec<amtracker_core::services::opportunity::Opportunity> = Vec::new();
                    let (live, rows) = list
                        .into_iter()
                        .next()
                        .map_or((None, empty), |(_, rows, live)| (live, rows));
                    let snapshot = live.map_or(serde_json::Value::Null, |live| {
                        serde_json::json!({
                            "id": live.id,
                            "fetchedAt": live.fetched_at,
                            "sourceLastModified": live.source_last_modified,
                        })
                    });
                    Json(serde_json::json!({
                        "category": category.as_str(),
                        "snapshot": snapshot,
                        "opportunities": ranked(&rows),
                    }))
                    .into_response()
                }
                None => Json(keyed_by_category(
                    list.into_iter().map(|(category, rows, _)| (category, ranked(&rows))).collect(),
                ))
                .into_response(),
            }
        }
        Ok(Err(error)) => internal_error("opportunities", &error),
        Err(error) => internal_error("opportunities-join", &error),
    }
}

/// `GET /api/missed-deals?target=&category=&min_discount=&limit=` — deals
/// seen today that the newest snapshot no longer lists (bought or cancelled
/// after the tracker saw them): today's cumulative day fold holds a listing
/// at least `min_discount` percent under the item's quantity-weighted 7-day
/// value that undercuts everything listed now. Deepest discount first.
/// Without `category`, one response keyed by all three categories; with it,
/// the bare single-category shape.
pub(crate) async fn api_missed_deals(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let target = match required_target(&params, &state.config) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let category = match category_option(&params) {
        Ok(category) => category,
        Err(response) => return *response,
    };
    let min_discount_percent = super::min_discount_param(&params);
    let min_discount = min_discount_percent / 100.0;
    // Uncapped by contract, like the ranking it mirrors.
    let limit = params.get("limit").and_then(|v| v.parse().ok()).unwrap_or(50);
    let list = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        move || {
            let categories: Vec<Category> = match category {
                Some(category) => vec![category],
                None => Category::ALL.to_vec(),
            };
            categories
                .iter()
                .map(|category| {
                    let rows = state.opportunities.missed_deals(
                        &target,
                        *category,
                        min_discount,
                        limit,
                    )?;
                    Ok((*category, rows))
                })
                .collect::<Result<Vec<_>, StoreError>>()
        }
    });
    match list.await {
        Ok(Ok(list)) => {
            let missed = |rows: &[amtracker_core::services::opportunity::MissedDeal]| {
                rows.iter().map(missed_deal_json).collect::<Vec<_>>()
            };
            match category {
                Some(category) => Json(serde_json::json!({
                    "category": category.as_str(),
                    "minDiscount": min_discount_percent,
                    "missed": list.into_iter().next().map_or_else(Vec::new, |(_, rows)| missed(&rows)),
                }))
                .into_response(),
                None => Json(keyed_by_category(
                    list.into_iter().map(|(category, rows)| (category, missed(&rows))).collect(),
                ))
                .into_response(),
            }
        }
        Ok(Err(error)) => internal_error("missed-deals", &error),
        Err(error) => internal_error("missed-deals-join", &error),
    }
}

/// The all-categories response shape shared by the deal endpoints: an object
/// keyed by category name, each value the single-category rows.
fn keyed_by_category(list: Vec<(Category, Vec<serde_json::Value>)>) -> serde_json::Value {
    serde_json::Value::Object(
        list.into_iter()
            .map(|(category, rows)| (category.as_str().to_string(), serde_json::Value::Array(rows)))
            .collect(),
    )
}

/// `GET /api/crafts?target=` — the manual recipe book evaluated against one
/// target: every recipe with its priced reagents, the output's value and
/// sale rate, and the money fields per make (copper). Efficient crafts come
/// first (`ranked: true`, highest expected profit first); the rest carry the
/// first `issue` that kept them out.
pub(crate) async fn api_crafts(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    use amtracker_core::services::craft::CraftRow;

    let target = match required_target(&params, &state.config) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let report = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        move || {
            super::reload_recipes(&state);
            state.crafts.crafts(&target)
        }
    });
    match report.await {
        Ok(Ok(report)) => {
            let row = |row: &CraftRow| {
                serde_json::json!({
                    "item": item_json(&row.recipe.item),
                    "makes": row.recipe.makes,
                    "ranked": row.issue.is_none(),
                    "issue": row.issue.as_ref().map(amtracker_core::services::craft::CraftIssue::as_str),
                    "outputCategory": row.output.as_ref().map(|output| output.category.as_str()),
                    "outputValue": row.output.as_ref().map(|output| output.unit_value),
                    "outputValueSource": row.output.as_ref().map(|output| output.value_source.as_str()),
                    "outputSoldMedian14": row.output.as_ref().and_then(|output| output.sold_median14),
                    "saleRate": row.output.as_ref().and_then(|output| output.sale_rate),
                    "unitsSoldPerDay": row.output.as_ref().and_then(|output| output.units_sold_per_day),
                    "reagents": row.reagents.iter().map(|reagent| serde_json::json!({
                        "item": item_json(&reagent.item),
                        "qty": reagent.qty,
                        "category": reagent.category.map(|category| category.as_str()),
                        "unitValue": reagent.unit_value,
                        "craftCost": reagent.craft_cost,
                        "liveUnitPrice": reagent.live_unit_price,
                    })).collect::<Vec<_>>(),
                    "cost": row.cost,
                    "costNow": row.cost_now,
                    "gross": row.gross,
                    "profit": row.profit,
                    "expected": row.expected,
                    "roi": row.roi,
                })
            };
            Json(serde_json::json!({
                "target": target.as_str(),
                "recipesFile": state.config.crafts.recipes_file,
                "recipeCount": state.crafts.recipe_count(),
                "reloadError": state.crafts.reload_error(),
                "ahCutPercent": state.config.crafts.ah_cut_percent,
                "minSaleRate": state.config.crafts.min_sale_rate,
                "crafts": report
                    .ranked
                    .iter()
                    .chain(report.unranked.iter())
                    .map(row)
                    .collect::<Vec<_>>(),
            }))
            .into_response()
        }
        Ok(Err(error)) => internal_error("crafts", &error),
        Err(error) => internal_error("crafts-join", &error),
    }
}

/// `GET /api/overview?target=&category=&limit=` — without `category`, one
/// response keyed by all three categories; with it, the bare shape.
pub(crate) async fn api_overview(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let target = match required_target(&params, &state.config) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let category = match category_option(&params) {
        Ok(category) => category,
        Err(response) => return *response,
    };
    let limit =
        params.get("limit").and_then(|v| v.parse::<usize>().ok()).map_or(15, |v| v.clamp(1, 50));
    let data = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        move || -> Result<Vec<(Category, _)>, StoreError> {
            let categories: Vec<Category> = match category {
                Some(category) => vec![category],
                None => Category::ALL.to_vec(),
            };
            categories
                .iter()
                .map(|category| {
                    state
                        .opportunities
                        .overview(&target, *category, limit)
                        .map(|data| (*category, data))
                })
                .collect()
        }
    });
    match data.await {
        Ok(Ok(list)) => {
            let mover = |m: &amtracker_core::services::opportunity::MoverRow| {
                serde_json::json!({
                    "item": item_json(&m.item),
                    "category": m.category.as_str(),
                    "medianNow": m.median_now,
                    "medianPrev": m.median_prev,
                    "change": m.change,
                    "churnPerDay": m.churn_per_day,
                })
            };
            let overview_json = |data: &amtracker_core::services::opportunity::OverviewData| {
                serde_json::json!({
                    "moversUp": data.movers_up.iter().map(&mover).collect::<Vec<_>>(),
                    "moversDown": data.movers_down.iter().map(&mover).collect::<Vec<_>>(),
                    "mostActive": data.most_active.iter().map(&mover).collect::<Vec<_>>(),
                })
            };
            match category {
                Some(category) => {
                    let data = list.into_iter().next().map(|(_, data)| data);
                    let mut base = match data {
                        Some(data) => overview_json(&data),
                        None => serde_json::json!({}),
                    };
                    if let Some(object) = base.as_object_mut() {
                        object.insert("category".into(), serde_json::json!(category.as_str()));
                    }
                    Json(base).into_response()
                }
                None => Json(serde_json::json!(list
                    .iter()
                    .map(|(category, data)| (category.as_str().to_string(), overview_json(data)))
                    .collect::<serde_json::Map<String, serde_json::Value>>()))
                .into_response(),
            }
        }
        Ok(Err(error)) => internal_error("overview", &error),
        Err(error) => internal_error("overview-join", &error),
    }
}

/// JSON shape for one metric block (camelCase on the wire).
fn metric_block_json(block: &amtracker_core::domain::MetricBlock) -> serde_json::Value {
    serde_json::json!({
        "n": block.n, "min": block.min, "p05": block.p05, "p25": block.p25,
        "median": block.median, "p75": block.p75, "p95": block.p95, "max": block.max,
        "mad": block.mad, "vwap": block.vwap, "qtySum": block.qty_sum,
        "listingCount": block.listing_count, "saleRate": block.sale_rate,
        "saleRate180d": block.sale_rate_180d,
        "daysSinceLastSale": block.days_since_last_sale,
        "closuresSinceLastSale": block.closures_since_last_sale,
        "qtySold": block.qty_sold,
    })
}

/// Parses the `?span=` list (comma-separated); `default` when absent.
/// Unknown span names are rejected with a 400, matching the API's own
/// `category`/`kind` conventions — silently dropping a typo would read as
/// empty metrics, which is indistinguishable from "no data".
fn spans_param(
    params: &HashMap<String, String>,
    default: Span,
) -> Result<Vec<Span>, Box<Response>> {
    match params.get("span") {
        None => Ok(vec![default]),
        Some(raw) => {
            let mut spans = Vec::new();
            for token in raw.split(',') {
                let Some(span) = Span::parse(token) else {
                    return Err(Box::new(
                        (
                            StatusCode::BAD_REQUEST,
                            format!("unknown span '{token}' (expected d1, d7, d14 or d30)"),
                        )
                            .into_response(),
                    ));
                };
                spans.push(span);
            }
            Ok(spans)
        }
    }
}

/// Blocking read of one item identity's category's blocks across `spans`;
/// the shared body of the item and pet metrics handlers.
type SpanBlocks = Vec<(Span, Option<amtracker_core::domain::MetricBlock>)>;
fn fetch_span_blocks(
    state: &Arc<AppState>,
    target: &amtracker_core::domain::TargetId,
    item: &amtracker_core::domain::ItemRef,
    category: Category,
    spans: Vec<Span>,
) -> Result<SpanBlocks, StoreError> {
    let mut out = Vec::with_capacity(spans.len());
    for span in spans {
        out.push((span, state.metrics.block(target, item, category, span)?));
    }
    Ok(out)
}

/// `GET /api/items/{target_id}/{item_id}/metrics?category=&span=d7,d30` —
/// the same blocks the item page shows, JSON-shaped. Without `category`, one
/// object keyed by category (each holding the span map); with it, the bare
/// span map.
pub(crate) async fn api_item_metrics(
    State(state): State<Arc<AppState>>,
    Path((target_id, item_id)): Path<(String, i64)>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let target = match known_target(&state.config, &target_id) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let category = match category_option(&params) {
        Ok(category) => category,
        Err(response) => return *response,
    };
    let spans = match spans_param(&params, Span::D1) {
        Ok(spans) => spans,
        Err(response) => return *response,
    };
    let item = amtracker_core::domain::ItemRef::Item { item_id };
    let computed = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        move || -> Result<serde_json::Value, StoreError> {
            let categories: Vec<Category> = match category {
                Some(category) => vec![category],
                None => Category::ALL.to_vec(),
            };
            let mut out = serde_json::Map::new();
            for category in &categories {
                let mut spans_json = serde_json::Map::new();
                for (span, block) in
                    fetch_span_blocks(&state, &target, &item, *category, spans.clone())?
                {
                    if let Some(block) = block {
                        spans_json.insert(span.name().to_string(), metric_block_json(&block));
                    }
                }
                if categories.len() == 1 {
                    return Ok(serde_json::Value::Object(spans_json));
                }
                out.insert(category.as_str().to_string(), serde_json::Value::Object(spans_json));
            }
            Ok(serde_json::Value::Object(out))
        }
    });
    match computed.await {
        Ok(Ok(json)) => Json(json).into_response(),
        Ok(Err(error)) => internal_error("item-metrics", &error),
        Err(error) => internal_error("item-metrics-join", &error),
    }
}

/// `GET /api/items/{target_id}/pet/{species_id}/metrics?level=&quality=&breed=&span=…`
/// — the pet-variant twin of [`api_item_metrics`]: the identity is the full
/// species/level/quality/breed tuple, matching the HTML pet links and the
/// watchlist item shape.
pub(crate) async fn api_item_pet_metrics(
    State(state): State<Arc<AppState>>,
    Path((target_id, species_id)): Path<(String, i64)>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let target = match known_target(&state.config, &target_id) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let item = match pet_ref_from_params(&params, species_id) {
        Ok(item) => item,
        Err(response) => return *response,
    };
    let spans = match spans_param(&params, Span::D1) {
        Ok(spans) => spans,
        Err(response) => return *response,
    };
    // Pets only ever trade in the item AH: the pet identity's category is
    // always `pet` (the commodity payload never carries pets).
    let computed = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        move || fetch_span_blocks(&state, &target, &item, Category::Pet, spans)
    });
    blocks_response(computed.await)
}

/// Builds the pet [`ItemRef`] from the required `level`, `quality` and
/// `breed` query parameters (all three, or the identity is ambiguous).
fn pet_ref_from_params(
    params: &HashMap<String, String>,
    species_id: i64,
) -> Result<amtracker_core::domain::ItemRef, Box<Response>> {
    let missing = ["level", "quality", "breed"]
        .into_iter()
        .filter(|key| params.get(*key).is_none_or(|v| v.parse::<i32>().is_err()))
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        return Err(Box::new(
            (
                StatusCode::BAD_REQUEST,
                format!("missing or non-numeric query parameter(s): {}", missing.join(", ")),
            )
                .into_response(),
        ));
    }
    // Unwrap-free parsing: the `missing` filter proved every value parses.
    let parse =
        |key: &str| -> i32 { params.get(key).and_then(|v| v.parse().ok()).unwrap_or_default() };
    Ok(amtracker_core::domain::ItemRef::Pet {
        species: species_id,
        level: parse("level"),
        quality: parse("quality"),
        breed: parse("breed"),
    })
}

/// Shared response assembly for the metrics handlers: span-keyed JSON object
/// holding each block; spans without data are omitted (matching the item
/// page, which shows "no data").
fn blocks_response(
    computed: Result<Result<SpanBlocks, StoreError>, tokio::task::JoinError>,
) -> Response {
    match computed {
        Ok(Ok(computed)) => {
            let mut out = serde_json::Map::new();
            for (span, block) in computed {
                if let Some(block) = block {
                    out.insert(span.name().to_string(), metric_block_json(&block));
                }
            }
            Json(serde_json::Value::Object(out)).into_response()
        }
        Ok(Err(error)) => internal_error("item-metrics", &error),
        Err(error) => internal_error("item-metrics-join", &error),
    }
}

/// `GET /api/feed.json?target=` — the published full feed: the very
/// `feed.json` the scheduler writes after each successful cycle (throttled by
/// `server.feed_publish_secs`), the JSON twin of `/feed.lua`. Served as-is —
/// a request never rebuilds the whole market. 404 until the first publication,
/// and for a file on disk that is not of this feed version.
pub(crate) async fn api_feed_json(
    state: State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let target = match target_param(&params, &state.config) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    // A multi-megabyte file read: keep it off the async workers.
    let read = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        move || read_published_feed(&state, &target, FeedFormat::Json)
    });
    match read.await {
        Ok(Ok(FeedFile::Served(bytes))) => {
            ([(header::CONTENT_TYPE, "application/json")], bytes).into_response()
        }
        Ok(Ok(FeedFile::NotFound(response))) => response,
        Ok(Err(error)) => internal_error("feed-json", &error),
        Err(error) => internal_error("feed-json-join", &error),
    }
}

/// `GET /api/snapshots?target=&kind=&limit=` — the snapshot browser's rows,
/// JSON-shaped: newest first per payload kind, filtered to one kind when
/// `kind=commodities|auctions` is given.
pub(crate) async fn api_snapshots(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let target = match required_target(&params, &state.config) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let kinds: Vec<PayloadKind> = match params.get("kind") {
        Some(raw) => match PayloadKind::parse(raw) {
            Some(kind) => vec![kind],
            None => {
                return (
                    StatusCode::BAD_REQUEST,
                    format!("unknown kind '{raw}' (expected commodities|auctions)"),
                )
                    .into_response();
            }
        },
        None => vec![PayloadKind::Commodities, PayloadKind::Auctions],
    };
    let limit =
        params.get("limit").and_then(|v| v.parse::<usize>().ok()).map_or(50, |v| v.clamp(1, 500));
    let rows = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        move || -> Result<Vec<amtracker_core::domain::SnapshotMeta>, StoreError> {
            let mut out = Vec::new();
            for kind in kinds {
                out.extend(state.snapshots.list_recent(&target, kind, limit)?);
            }
            Ok(out)
        }
    });
    match rows.await {
        Ok(Ok(rows)) => Json(serde_json::json!({
            "target": target.as_str(),
            "snapshots": rows.iter().map(|meta| serde_json::json!({
                "id": meta.id,
                "target": meta.target.as_str(),
                "kind": meta.kind.as_str(),
                "fetchedAt": meta.fetched_at,
                "sourceLastModified": meta.source_last_modified,
                "entryCount": meta.entry_count,
                "droppedCount": meta.dropped_count,
                "droppedReasons": meta.dropped_reasons,
                "status": meta.status.as_str(),
            }))
            .collect::<Vec<_>>(),
        }))
        .into_response(),
        Ok(Err(error)) => internal_error("snapshots", &error),
        Err(error) => internal_error("snapshots-join", &error),
    }
}

/// The alerts/watch wire shape for a listing's identity.
fn browse_identity_json(item: &amtracker_core::domain::ItemRef) -> serde_json::Value {
    match item {
        amtracker_core::domain::ItemRef::Item { item_id } => {
            serde_json::json!({ "type": "item", "itemID": item_id })
        }
        amtracker_core::domain::ItemRef::Pet { species, level, quality, breed } => {
            serde_json::json!({
                "type": "pet", "speciesID": species,
                "level": level, "qualityID": quality, "breedID": breed
            })
        }
    }
}

/// `GET /api/browse?target=&kind=&snapshot=&q=&item=&class=&quality=&sort=&dir=&page=`
/// — the snapshot viewer's JSON twin: one page of a stored snapshot's
/// listings joined to their catalog identity. Without `snapshot`, the newest
/// snapshot of the (target, kind) pair serves; `sort` is price|qty|time
/// (default price, cheapest first) and `dir=desc` flips it.
pub(crate) async fn api_browse(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let target = match required_target(&params, &state.config) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let kind = match non_empty_param(&params, "kind") {
        None => PayloadKind::Commodities,
        Some(raw) => match PayloadKind::parse(&raw) {
            Some(kind) => kind,
            None => {
                return (
                    StatusCode::BAD_REQUEST,
                    format!("unknown kind '{raw}' (expected commodities|auctions)"),
                )
                    .into_response();
            }
        },
    };
    let snapshot_id = match non_empty_param(&params, "snapshot") {
        None => None,
        Some(raw) => match raw.parse::<i64>() {
            Ok(id) => Some(id),
            Err(_) => {
                return (StatusCode::BAD_REQUEST, "snapshot must be an integer id").into_response();
            }
        },
    };
    let query = match browse_query_params(&params, true) {
        Ok(query) => query,
        Err(message) => return (StatusCode::BAD_REQUEST, message).into_response(),
    };
    let flavor = super::target_flavor(&state.config, &target);

    let browse = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        move || {
            let meta = state.browse.resolve(&target, kind, snapshot_id)?;
            let classes = state.browse.classes(&flavor, meta.id)?;
            let page = state.browse.page(&flavor, meta.id, query)?;
            Ok((meta, classes, page))
        }
    });
    let (meta, classes, data) = match browse.await {
        Ok(Ok(tuple)) => tuple,
        Ok(Err(amtracker_core::domain::BrowseError::NoSnapshots)) => {
            return (StatusCode::NOT_FOUND, "no snapshots stored for this target/kind")
                .into_response();
        }
        Ok(Err(amtracker_core::domain::BrowseError::UnknownSnapshot)) => {
            return (StatusCode::NOT_FOUND, "unknown snapshot id").into_response();
        }
        Ok(Err(amtracker_core::domain::BrowseError::SnapshotMismatch)) => {
            return (StatusCode::BAD_REQUEST, "snapshot belongs to a different target/kind")
                .into_response();
        }
        Ok(Err(amtracker_core::domain::BrowseError::Store(error))) => {
            return internal_error("browse", &error);
        }
        Err(error) => return internal_error("browse-join", &error.to_string()),
    };
    browse_json(&meta, &classes, &data)
}

/// Assembles the `/api/browse` payload (snapshot metadata, the class summary
/// and the listing page) once the store pass has resolved it.
fn browse_json(
    meta: &amtracker_core::domain::SnapshotMeta,
    classes: &[amtracker_core::domain::ClassSummary],
    data: &amtracker_core::domain::ListingPage,
) -> Response {
    let listings = data
        .rows
        .iter()
        .map(|row| {
            let name = match &row.item {
                amtracker_core::domain::ItemRef::Item { item_id } => {
                    row.name.clone().unwrap_or_else(|| format!("item {item_id}"))
                }
                amtracker_core::domain::ItemRef::Pet { species, .. } => {
                    row.name.clone().unwrap_or_else(|| format!("pet {species}"))
                }
            };
            let level = match &row.item {
                amtracker_core::domain::ItemRef::Pet { level, .. } => Some(i64::from(*level)),
                amtracker_core::domain::ItemRef::Item { .. } => row.item_level,
            };
            serde_json::json!({
                "auctionID": row.auction_id,
                "item": browse_identity_json(&row.item),
                "quantity": row.quantity,
                "unitPrice": row.unit_price,
                "bid": row.bid,
                "timeLeft": row.time_left.as_str(),
                "name": name,
                "quality": row.quality,
                "level": level,
            })
        })
        .collect::<Vec<_>>();
    Json(serde_json::json!({
        "snapshot": {
            "id": meta.id,
            "target": meta.target.as_str(),
            "kind": meta.kind.as_str(),
            "fetchedAt": meta.fetched_at,
            "sourceLastModified": meta.source_last_modified,
            "entryCount": meta.entry_count,
            "droppedCount": meta.dropped_count,
            "status": meta.status.as_str(),
        },
        "classSummary": classes.iter().map(|summary| serde_json::json!({
            "class": summary.class,
            "listings": summary.listings,
        }))
        .collect::<Vec<_>>(),
        "listings": listings,
        "page": {
            "page": data.page,
            "pages": data.pages,
            "size": amtracker_core::domain::LISTING_PAGE_SIZE,
            "total": data.total,
        },
    }))
    .into_response()
}

/// `GET /api/watchlist/metrics?target=&category=&span=&sale_days=&trend_days=`
/// — every watchlist entry joined to its current market numbers in one
/// batched read: metric blocks per requested span, trailing sale rate and
/// per-day trend rows. Without `category`, one response keyed by all three
/// categories; with it, the bare entry-list shape.
pub(crate) async fn api_watchlist_metrics(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let target = match required_target(&params, &state.config) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let category = match category_option(&params) {
        Ok(category) => category,
        Err(response) => return *response,
    };
    let spans = match spans_param(&params, Span::D7) {
        Ok(spans) => spans,
        Err(response) => return *response,
    };
    let sale_days = days_param(&params, "sale_days", 14);
    let trend_days = days_param(&params, "trend_days", 30);
    let report = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        let spans = spans.clone();
        move || -> Result<Vec<(Category, Vec<_>)>, StoreError> {
            let categories: Vec<Category> = match category {
                Some(category) => vec![category],
                None => Category::ALL.to_vec(),
            };
            categories
                .iter()
                .map(|category| {
                    state
                        .watchlist_report
                        .report(&target, *category, &spans, sale_days, trend_days)
                        .map(|entries| (*category, entries))
                })
                .collect()
        }
    });
    let span_names: Vec<&'static str> = spans.iter().map(Span::name).collect();
    match report.await {
        Ok(Ok(list)) => {
            let entries_json =
                |entries: &[amtracker_core::services::watchlist_report::WatchlistReportEntry]| {
                    entries.iter().map(|entry| serde_json::json!({
                    "item": item_json(&entry.entry.item),
                    "note": entry.entry.note,
                    "addedAt": entry.entry.added_at,
                    "metrics": entry
                        .blocks
                        .iter()
                        .zip(spans.iter())
                        .filter_map(|(block, span)| block.as_ref().map(|b| (span.name(), b)))
                        .map(|(name, block)| (name.to_string(), metric_block_json(block)))
                        .collect::<serde_json::Map<String, serde_json::Value>>(),
                    "saleRate": entry.sale_rate,
                    "daysSinceLastSale": entry.days_since_last_sale,
                    "closuresSinceLastSale": entry.closures_since_last_sale,
                    "trend": entry.trend.iter().map(|row| serde_json::json!({
                        "day": row.day,
                        "listingCount": row.listing_count,
                        "qtySum": row.qty_sum,
                        "min": row.min,
                        "median": row.median,
                        "mad": row.mad,
                    }))
                    .collect::<Vec<_>>(),
                }))
                .collect::<Vec<_>>()
                };
            match category {
                Some(category) => Json(serde_json::json!({
                    "target": target.as_str(),
                    "category": category.as_str(),
                    "spans": span_names,
                    "saleDays": sale_days,
                    "trendDays": trend_days,
                    "entries": list.into_iter().next().map(|(_, entries)| entries_json(&entries)).unwrap_or_default(),
                }))
                .into_response(),
                None => Json(serde_json::json!(
                    list.iter()
                        .map(|(category, entries)| (
                            category.as_str().to_string(),
                            serde_json::json!(entries_json(entries))
                        ))
                        .collect::<serde_json::Map<String, serde_json::Value>>()
                ))
                .into_response(),
            }
        }
        Ok(Err(error)) => internal_error("watchlist-metrics", &error),
        Err(error) => internal_error("watchlist-metrics-join", &error),
    }
}

/// Parses an optional day-window query parameter, clamped to 1..=90.
fn days_param(params: &HashMap<String, String>, key: &str, default: i64) -> i64 {
    params.get(key).and_then(|v| v.parse::<i64>().ok()).map_or(default, |v| v.clamp(1, 90))
}

/// `GET /api/watchlist/compare?category=` — the union of all configured
/// targets' watchlists as a matrix: one row per identity, one cell per
/// target (current-day median, 7-day median, watched flag), `best` pointing
/// at the highest-paying market per row.
pub(crate) async fn api_watchlist_compare(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let category = match category_option(&params) {
        Ok(Some(category)) => category,
        Ok(None) => Category::Item,
        Err(response) => return *response,
    };
    let targets: Vec<amtracker_core::domain::TargetId> =
        state.config.targets.iter().map(|target| target.id.clone()).collect();
    let report = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let targets = targets.clone();
        move || state.sell_priority.compare(&targets, category)
    });
    match report.await {
        Ok(Ok(report)) => Json(serde_json::json!({
            "category": category.as_str(),
            "targets": report.targets.iter().map(amtracker_core::domain::TargetId::as_str).collect::<Vec<_>>(),
            "rows": report.rows.iter().map(|row| serde_json::json!({
                "item": item_json(&row.item),
                "coverage": row.coverage,
                "best": row.best,
                "cells": row.cells.iter().map(|cell| serde_json::json!({
                    "watched": cell.watched,
                    "now": cell.now,
                    "weekMedian": cell.week_median,
                }))
                .collect::<Vec<_>>(),
            }))
            .collect::<Vec<_>>(),
        }))
        .into_response(),
        Ok(Err(error)) => internal_error("watchlist-compare", &error),
        Err(error) => internal_error("watchlist-compare-join", &error),
    }
}

/// `GET /api/priorities?target=&category=` — the watchlist ranked for
/// selling: score + components, current-day median, the week block and the
/// trend rows. Same service as the `/priorities` page, so page and API can
/// never disagree about the order.
pub(crate) async fn api_priorities(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let target = match required_target(&params, &state.config) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let category = match category_option(&params) {
        Ok(Some(category)) => category,
        Ok(None) => Category::Item,
        Err(response) => return *response,
    };
    let ranked = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        move || state.sell_priority.ranked(&target, category)
    });
    match ranked.await {
        Ok(Ok(entries)) => Json(serde_json::json!({
            "target": target.as_str(),
            "category": category.as_str(),
            "entries": entries.iter().map(|entry| serde_json::json!({
                "item": item_json(&entry.entry.item),
                "note": entry.entry.note,
                "addedAt": entry.entry.added_at,
                "score": entry.score.as_ref().map(|score| serde_json::json!({
                    "value": score.value,
                    "liquidity": score.liquidity,
                    "momentum": score.momentum,
                    "recency": score.recency,
                })),
                "thinData": entry.thin_data,
                "now": entry.now,
                "week": entry.week.as_ref().map(metric_block_json),
                "trend": entry.trend.iter().map(|row| serde_json::json!({
                    "day": row.day,
                    "listingCount": row.listing_count,
                    "qtySum": row.qty_sum,
                    "min": row.min,
                    "median": row.median,
                    "mad": row.mad,
                }))
                .collect::<Vec<_>>(),
            }))
            .collect::<Vec<_>>(),
        }))
        .into_response(),
        Ok(Err(error)) => internal_error("priorities", &error),
        Err(error) => internal_error("priorities-join", &error),
    }
}

#[derive(Deserialize)]
pub(crate) struct WatchlistPost {
    target: String,
    #[serde(flatten)]
    item: ApiItemRef,
    #[serde(default)]
    note: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", rename_all_fields = "camelCase")]
enum ApiItemRef {
    Item {
        #[serde(rename = "itemID")]
        item_id: i64,
    },
    Pet {
        #[serde(rename = "speciesID")]
        species: i64,
        level: i32,
        #[serde(rename = "qualityID")]
        quality: i32,
        #[serde(rename = "breedID")]
        breed: i32,
    },
}

impl ApiItemRef {
    fn to_ref(&self) -> amtracker_core::domain::ItemRef {
        match self {
            ApiItemRef::Item { item_id } => {
                amtracker_core::domain::ItemRef::Item { item_id: *item_id }
            }
            ApiItemRef::Pet { species, level, quality, breed } => {
                amtracker_core::domain::ItemRef::Pet {
                    species: *species,
                    level: *level,
                    quality: *quality,
                    breed: *breed,
                }
            }
        }
    }

    /// Rejects identity fields outside their in-game domains before they
    /// become unusable watchlist or alert rows that can never match a fold.
    /// Item ids are positive; the pet ranges follow the domain's own
    /// documentation: species ids are positive, levels run 1..=25, quality 0
    /// (poor) ..= 6 (artifact), breeds 3..=11. Deletion paths stay
    /// permissive — anything already stored can be removed.
    fn validate_for_add(&self) -> Result<(), &'static str> {
        match self {
            ApiItemRef::Item { item_id } if *item_id <= 0 => Err("itemID must be positive"),
            ApiItemRef::Item { .. } => Ok(()),
            ApiItemRef::Pet { species, level, quality, breed } => {
                if *species <= 0 {
                    Err("pet speciesID must be positive")
                } else if !(1..=25).contains(level) {
                    Err("pet level must be within 1..=25")
                } else if !(0..=6).contains(quality) {
                    Err("pet qualityID must be within 0..=6")
                } else if !(3..=11).contains(breed) {
                    Err("pet breedID must be within 3..=11")
                } else {
                    Ok(())
                }
            }
        }
    }
}

/// `GET /api/watchlist?target=`
pub(crate) async fn api_watchlist_get(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let Some(name) = params.get("target") else {
        return (StatusCode::BAD_REQUEST, "missing ?target=").into_response();
    };
    // Unknown ids are rejected before they reach the store, like every read
    // path (they would silently query an empty watchlist).
    let target = match known_target(&state.config, name) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let entries = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        move || state.watchlist.list(&target)
    });
    match entries.await {
        Ok(Ok(entries)) => Json(serde_json::json!({
            "items": entries.iter().map(|e| serde_json::json!({
                "item": item_json(&e.item),
                "note": e.note,
                "addedAt": e.added_at,
            })).collect::<Vec<_>>(),
        }))
        .into_response(),
        Ok(Err(error)) => internal_error("watchlist-get", &error),
        Err(error) => internal_error("watchlist-get-join", &error),
    }
}

/// `POST /api/watchlist` — add one item/pet (bearer-gated when configured).
pub(crate) async fn api_watchlist_post(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<WatchlistPost>,
) -> Response {
    if let Err(response) = authorize(&state, &headers) {
        return *response;
    }
    let target = match known_target(&state.config, &body.target) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    if let Err(message) = body.item.validate_for_add() {
        return (StatusCode::BAD_REQUEST, message).into_response();
    }
    // SQLite access stays off the async workers, like every other store path:
    // the single connection mutex can be held for a while by ingest
    // transactions, and a blocked worker stalls the whole runtime.
    let written = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let item = body.item.to_ref();
        move || state.watchlist.add(&target, item, body.note)
    });
    match written.await {
        Ok(Ok(entry)) => {
            Json(serde_json::json!({ "ok": true, "addedAt": entry.added_at })).into_response()
        }
        Ok(Err(StoreError::Conflict(message))) => (StatusCode::CONFLICT, message).into_response(),
        Ok(Err(error)) => internal_error("watchlist-add", &error),
        Err(error) => internal_error("watchlist-add-join", &error),
    }
}

/// DELETE /api/watchlist body: same identity shape as POST, so pets can be
/// removed too (the old path-parameter form only ever matched plain items).
#[derive(Deserialize)]
pub(crate) struct WatchlistDelete {
    target: String,
    #[serde(flatten)]
    item: ApiItemRef,
}

/// `DELETE /api/watchlist` — remove one item/pet (bearer-gated).
pub(crate) async fn api_watchlist_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<WatchlistDelete>,
) -> Response {
    if let Err(response) = authorize(&state, &headers) {
        return *response;
    }
    let target = match known_target(&state.config, &body.target) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    // Same spawn_blocking discipline as the POST path above.
    let removed = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let item = body.item.to_ref();
        move || state.watchlist.remove(&target, &item)
    });
    match removed.await {
        Ok(Ok(removed)) => {
            Json(serde_json::json!({ "ok": true, "removed": removed })).into_response()
        }
        Ok(Err(error)) => internal_error("watchlist-remove", &error),
        Err(error) => internal_error("watchlist-remove-join", &error),
    }
}

// ------------------------------------------------------------------- alerts

/// JSON shape of one alert condition (the tagged union of rule triggers).
#[derive(Deserialize)]
pub(crate) struct AlertConditionPost {
    /// `price-below` | `below-floor` | `floor-below` | `floor-below-value` |
    /// `new-listing-below` | `sale-rate-above` | `days-since-last-sale-above`.
    #[serde(rename = "type")]
    kind: String,
    copper: Option<i64>,
    span: Option<String>,
    percentile: Option<String>,
    /// Fraction of the item's 7-day value for the value-relative conditions.
    fraction: Option<f64>,
    rate: Option<f64>,
    days: Option<i64>,
}

impl AlertConditionPost {
    /// Maps the wire union into the domain enum, rejecting incomplete or
    /// out-of-range payloads with a human message.
    fn to_condition(&self) -> Result<amtracker_core::domain::AlertCondition, String> {
        use amtracker_core::domain::AlertCondition;
        match self.kind.as_str() {
            "price-below" => {
                let copper = self.copper.ok_or("price-below requires copper")?;
                if copper <= 0 {
                    return Err("copper must be positive".into());
                }
                Ok(AlertCondition::PriceBelow { copper })
            }
            "below-floor" => {
                let span = self
                    .span
                    .as_deref()
                    .and_then(Span::parse)
                    .ok_or("below-floor requires span d1|d7|d14|d30")?;
                let percentile = self
                    .percentile
                    .as_deref()
                    .and_then(amtracker_core::domain::FloorPercentile::parse)
                    .ok_or("below-floor requires percentile p05|p25")?;
                Ok(AlertCondition::BelowFloor { span, percentile })
            }
            "floor-below" => {
                let copper = self.copper.ok_or("floor-below requires copper")?;
                if copper <= 0 {
                    return Err("copper must be positive".into());
                }
                Ok(AlertCondition::FloorBelow { copper })
            }
            "floor-below-value" => {
                let fraction = self.value_fraction("floor-below-value")?;
                Ok(AlertCondition::FloorBelowValue { fraction })
            }
            "new-listing-below" => {
                let fraction = self.value_fraction("new-listing-below")?;
                Ok(AlertCondition::NewListingBelow { fraction })
            }
            "sale-rate-above" => {
                let rate = self.rate.ok_or("sale-rate-above requires rate")?;
                if !(0.0..=1.0).contains(&rate) {
                    return Err("rate must be within 0.0..=1.0".into());
                }
                Ok(AlertCondition::SaleRateAbove { rate })
            }
            "days-since-last-sale-above" => {
                let days = self.days.ok_or("days-since-last-sale-above requires days")?;
                if days < 1 {
                    return Err("days must be at least 1".into());
                }
                Ok(AlertCondition::DaysSinceLastSaleAbove { days })
            }
            other => Err(format!(
                "unknown condition type '{other}' (expected price-below|below-floor|\
                 floor-below|floor-below-value|new-listing-below|sale-rate-above|\
                 days-since-last-sale-above)"
            )),
        }
    }

    /// The value fraction of a value-relative condition: present, finite and
    /// within (0, 1] — a fraction of 0 could never fire.
    fn value_fraction(&self, condition: &str) -> Result<f64, String> {
        let fraction = self.fraction.ok_or_else(|| format!("{condition} requires fraction"))?;
        if !fraction.is_finite() || fraction <= 0.0 || fraction > 1.0 {
            return Err(format!(
                "{condition} fraction must be within (0, 1] — e.g. 0.5 for half the 7-day value"
            ));
        }
        Ok(fraction)
    }
}

/// JSON shape of one condition, for rule/event responses.
fn condition_json(condition: &amtracker_core::domain::AlertCondition) -> serde_json::Value {
    use amtracker_core::domain::AlertCondition;
    match *condition {
        AlertCondition::PriceBelow { copper } => {
            serde_json::json!({ "type": "price-below", "copper": copper })
        }
        AlertCondition::BelowFloor { span, percentile } => serde_json::json!({
            "type": "below-floor",
            "span": span.name(),
            "percentile": percentile.as_str(),
        }),
        AlertCondition::FloorBelow { copper } => {
            serde_json::json!({ "type": "floor-below", "copper": copper })
        }
        AlertCondition::FloorBelowValue { fraction } => {
            serde_json::json!({ "type": "floor-below-value", "fraction": fraction })
        }
        AlertCondition::NewListingBelow { fraction } => {
            serde_json::json!({ "type": "new-listing-below", "fraction": fraction })
        }
        AlertCondition::SaleRateAbove { rate } => {
            serde_json::json!({ "type": "sale-rate-above", "rate": rate })
        }
        AlertCondition::DaysSinceLastSaleAbove { days } => {
            serde_json::json!({ "type": "days-since-last-sale-above", "days": days })
        }
    }
}

/// JSON shape of one stored rule.
fn alert_rule_json(rule: &amtracker_core::domain::AlertRule) -> serde_json::Value {
    serde_json::json!({
        "ruleID": rule.id,
        "target": rule.target.as_str(),
        "item": item_json(&rule.item),
        "condition": condition_json(&rule.condition),
        "note": rule.note,
        "createdAt": rule.created_at,
        "lastFiredAt": rule.last_fired_at,
    })
}

/// JSON shape of one fired event.
fn alert_event_json(event: &amtracker_core::domain::AlertEvent) -> serde_json::Value {
    serde_json::json!({
        "eventID": event.id,
        "ruleID": event.rule_id,
        "target": event.target.as_str(),
        "item": item_json(&event.item),
        "condition": condition_json(&event.condition),
        "observed": event.observed,
        "message": event.message,
        "firedAt": event.fired_at,
    })
}

/// `GET /api/alerts?target=&events=` — the target's rules plus (default 50)
/// newest fired events; the alerts page's data source.
pub(crate) async fn api_alerts_get(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let target = match required_target(&params, &state.config) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let event_limit =
        params.get("events").and_then(|v| v.parse::<usize>().ok()).map_or(50, |v| v.clamp(1, 500));
    let loaded = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        move || -> Result<_, StoreError> {
            let rules = state.alerts.list_rules(&target)?;
            let events = state.alerts.recent_events(&target, event_limit)?;
            Ok((rules, events))
        }
    });
    match loaded.await {
        Ok(Ok((rules, events))) => Json(serde_json::json!({
            "target": target.as_str(),
            "rules": rules.iter().map(alert_rule_json).collect::<Vec<_>>(),
            "events": events.iter().map(alert_event_json).collect::<Vec<_>>(),
        }))
        .into_response(),
        Ok(Err(error)) => internal_error("alerts-get", &error),
        Err(error) => internal_error("alerts-get-join", &error),
    }
}

/// Body of `POST /api/alerts` (token-gated): target + item union + condition
/// union + optional note.
#[derive(Deserialize)]
pub(crate) struct AlertPost {
    target: String,
    #[serde(flatten)]
    item: ApiItemRef,
    condition: AlertConditionPost,
    #[serde(default)]
    note: Option<String>,
}

/// `POST /api/alerts` — adds one rule (token-gated).
pub(crate) async fn api_alerts_post(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<AlertPost>,
) -> Response {
    if let Err(response) = authorize(&state, &headers) {
        return *response;
    }
    let target = match known_target(&state.config, &body.target) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let condition = match body.condition.to_condition() {
        Ok(condition) => condition,
        Err(message) => return (StatusCode::BAD_REQUEST, message).into_response(),
    };
    if let Err(message) = body.item.validate_for_add() {
        return (StatusCode::BAD_REQUEST, message).into_response();
    }
    let added = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let item = body.item.to_ref();
        move || {
            state.alerts.add_rule(&amtracker_core::domain::NewAlertRule {
                target,
                item,
                condition,
                note: body.note,
            })
        }
    });
    match added.await {
        Ok(Ok(rule)) => Json(alert_rule_json(&rule)).into_response(),
        Ok(Err(error)) => internal_error("alerts-add", &error),
        Err(error) => internal_error("alerts-add-join", &error),
    }
}

/// Body of `DELETE /api/alerts` (token-gated).
#[derive(Deserialize)]
pub(crate) struct AlertDelete {
    #[serde(rename = "ruleID")]
    rule_id: i64,
}

/// `DELETE /api/alerts` — removes one rule by id (token-gated). Its event
/// history stays.
pub(crate) async fn api_alerts_delete(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<AlertDelete>,
) -> Response {
    if let Err(response) = authorize(&state, &headers) {
        return *response;
    }
    let removed = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        move || state.alerts.remove_rule(body.rule_id)
    });
    match removed.await {
        Ok(Ok(removed)) => {
            Json(serde_json::json!({ "ok": true, "removed": removed })).into_response()
        }
        Ok(Err(error)) => internal_error("alerts-remove", &error),
        Err(error) => internal_error("alerts-remove-join", &error),
    }
}

/// `POST /api/alerts/evaluate?target=` — runs one evaluation pass now
/// (token-gated); the same pass the scheduler runs after every cycle. The
/// `Json` extractor doubles as the CSRF guard: simple cross-site forms cannot
/// send `application/json`.
pub(crate) async fn api_alerts_evaluate(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
    Json(_body): Json<serde_json::Value>,
) -> Response {
    if let Err(response) = authorize(&state, &headers) {
        return *response;
    }
    let target = match required_target(&params, &state.config) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let cooldown = i64::try_from(state.config.alerts.cooldown_secs).unwrap_or(i64::MAX);
    let run = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        move || state.alerts.evaluate(&target, cooldown)
    });
    match run.await {
        Ok(Ok(run)) => Json(serde_json::json!({
            "evaluated": run.evaluated,
            "fired": run.fired,
            "dispatched": run.dispatched,
            "dispatchFailures": run.dispatch_failures,
            "firstDispatchError": run.first_dispatch_error,
        }))
        .into_response(),
        Ok(Err(error)) => internal_error("alerts-evaluate", &error),
        Err(error) => internal_error("alerts-evaluate-join", &error),
    }
}

#[derive(Deserialize)]
pub(crate) struct FetchParams {
    #[serde(default)]
    target: Option<String>,
}

/// `POST /api/fetch?target=` — run one ingest cycle now (bearer-gated).
///
/// The JSON body requirement (`{}` is fine) is deliberate CSRF hygiene: a
/// cross-site form can fire simple `POST`s with arbitrary query strings but
/// cannot send `application/json`, so requiring the content type keeps the
/// open-mode (token-less) mutating endpoint unreachable from drive-by web
/// pages. Bearer-gated deployments are unaffected either way.
pub(crate) async fn api_fetch(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(params): Query<FetchParams>,
    Json(_body): Json<serde_json::Value>,
) -> Response {
    if let Err(response) = authorize(&state, &headers) {
        return *response;
    }
    // An unknown target would silently no-op through the filter below;
    // validate it like every other target-bearing endpoint.
    let wanted = match params.target.as_deref() {
        Some(name) => match known_target(&state.config, name) {
            Ok(target) => Some(target),
            Err(response) => return *response,
        },
        None => None,
    };
    // A cycle can block on the wire for minutes; keep it off the async
    // workers. The cycle lock serializes against the scheduler's cycles so
    // observe/close_missing sequences never interleave — scoped PER CYCLE
    // (like the scheduler), not across the whole loop: one slow manual fetch
    // must not stall scheduled ingestion for every other target for minutes.
    // A successful fetch republishes the target's feed right here (the
    // scheduler only does that on its own cadence).
    let reports = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        move || {
            let mut reports = Vec::new();
            for target in &state.config.targets {
                if let Some(wanted) = &wanted {
                    if target.id != *wanted {
                        continue;
                    }
                }
                let mut fetched = false;
                for kind in [PayloadKind::Commodities, PayloadKind::Auctions] {
                    let key = (target.id.0.clone(), kind);
                    {
                        let mut timers =
                            state.timers.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        timers.running.insert(key.clone());
                    }
                    let outcome = {
                        let _guard = state
                            .cycle_lock
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        state.cycle.run_cycle(target, kind)
                    };
                    {
                        let mut timers =
                            state.timers.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                        timers.running.remove(&key);
                        // A manual cycle counts as a run for the schedule,
                        // like the scheduler's own post-cycle stamping: the
                        // next poll lands a full interval later instead of
                        // re-fetching the same payload right away.
                        timers.cycle_run.insert(key, std::time::Instant::now());
                    }
                    match outcome {
                        Ok(report) => {
                            fetched = true;
                            reports.push(serde_json::json!({
                                "target": report.target.as_str(),
                                "kind": report.kind.as_str(),
                                "outcome": cycle_outcome_label(&report.outcome),
                                "entries": report.entries,
                                "dropped": report.dropped,
                                "saleCredits": report.sale_credits,
                            }));
                        }
                        Err(error) => reports.push(serde_json::json!({
                            "target": target.id.as_str(),
                            "kind": kind.as_str(),
                            "error": error.to_string(),
                        })),
                    }
                }
                if fetched {
                    // Same operational side effects the scheduler runs after
                    // its own successful cycles (retention + feed publish);
                    // name resolution needs no trigger, the dedicated warmer
                    // thread picks up new ids on its own.
                    crate::scheduler::after_cycle_now(&state, target.id.as_str());
                }
            }
            reports
        }
    });
    let reports = match reports.await {
        Ok(reports) => reports,
        Err(error) => {
            return internal_error("fetch", &error);
        }
    };
    Json(serde_json::json!({ "reports": reports })).into_response()
}

/// `GET /api/schedule` — the scheduler's live fetch queue: when each
/// (target, kind) becomes due, whether it is parked by a rate-limit backoff,
/// and whether a cycle is in flight right now. Same data the dashboard's
/// "next fetch" rows render, as JSON for scripts and monitors.
pub(crate) async fn api_schedule(State(state): State<Arc<AppState>>) -> Response {
    let now_unix = state.clock.now();
    let entries = {
        let timers = state.timers.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::scheduler::schedule_view(&state.config.targets, &timers, Instant::now())
    };
    let entries: Vec<serde_json::Value> = entries
        .iter()
        .map(|entry| {
            serde_json::json!({
                "target": entry.target,
                "kind": entry.kind.as_str(),
                "intervalSecs": entry.interval_secs,
                "nextDueInSecs": entry.next_due_in_secs,
                "backoffInSecs": entry.backoff_in_secs,
                "running": entry.running,
            })
        })
        .collect();
    Json(serde_json::json!({ "now": now_unix, "entries": entries })).into_response()
}

/// Stable wire label for a cycle outcome (`Debug` would drift silently).
fn cycle_outcome_label(outcome: &CycleOutcome) -> &'static str {
    match outcome {
        CycleOutcome::Fetched => "fresh",
        CycleOutcome::NotModified => "not-modified",
        CycleOutcome::Empty => "empty",
    }
}

#[cfg(test)]
mod tests {
    // Test assertions may unwrap/expect/panic: fixture-driven, deterministic
    // inputs (the SecOutfall precedent).
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use amtracker_core::domain::{
        DatabaseSnapshot,
        FeedFormat,
    };

    use super::{
        refused_feed,
        twin_version,
    };

    const TARGET: &str = "t1";

    /// A carrier as the codec writes one, down to its header and closing call:
    /// every line `read_carrier_header` reads.
    fn carrier(version: u32, target: &str) -> Vec<u8> {
        [
            "-- AuctiMogger Database market file - GENERATED by auctimogger-tracker 0.1.0-test. Do not hand-edit.",
            "local _, A = ...",
            "local m = A.BeginMarket({",
            &format!("    version = {version},"),
            "    trackerVersion = \"0.1.0-test\",",
            &format!("    target = \"{target}\","),
            "    generatedAt = 1760000000,",
            "})",
            "A.EndMarket()",
        ]
        .join("\n")
        .into_bytes()
    }

    #[test]
    fn a_carrier_of_the_current_version_for_the_target_is_served() {
        let bytes = carrier(DatabaseSnapshot::FEED_VERSION, TARGET);
        assert_eq!(refused_feed(&bytes, TARGET, FeedFormat::Lua), None);
    }

    #[test]
    fn a_v3_carrier_is_refused_by_name() {
        let bytes = b"AuctiMoggerTrackerFeed = {\n  version = 3,\n}\n";
        let reason = refused_feed(bytes, TARGET, FeedFormat::Lua).expect("refused");
        assert!(reason.contains("version 3 feed, published by an older tracker"), "{reason}");
    }

    #[test]
    fn a_carrier_of_another_version_or_market_is_refused() {
        let other_version = carrier(5, TARGET);
        let reason = refused_feed(&other_version, TARGET, FeedFormat::Lua).expect("refused");
        assert!(reason.contains("feed version 5"), "{reason}");

        let other_market = carrier(DatabaseSnapshot::FEED_VERSION, "elsewhere");
        let reason = refused_feed(&other_market, TARGET, FeedFormat::Lua).expect("refused");
        assert!(reason.contains("for market 'elsewhere'"), "{reason}");
    }

    #[test]
    fn a_truncated_carrier_is_refused() {
        let mut bytes = carrier(DatabaseSnapshot::FEED_VERSION, TARGET);
        bytes.truncate(bytes.len() - 14);
        assert!(refused_feed(&bytes, TARGET, FeedFormat::Lua).is_some());
    }

    #[test]
    fn the_json_twin_is_judged_by_the_version_in_its_head() {
        let current = i64::from(DatabaseSnapshot::FEED_VERSION);
        let pretty = format!("{{\n  \"version\": {current},\n  \"target\": \"t1\"\n}}");
        assert_eq!(twin_version(pretty.as_bytes()), Some(current));
        assert_eq!(twin_version(b"{\"version\":3,\"items\":[]}"), Some(3));
        assert_eq!(twin_version(b"{ \"trackerVersion\": \"0.1.0\" }"), None);
        assert_eq!(twin_version(b""), None);
        assert_eq!(twin_version(&[0xff, 0xfe]), None);

        let old = b"{\n  \"version\": 3,\n}".to_vec();
        let reason = refused_feed(&old, TARGET, FeedFormat::Json).expect("refused");
        assert!(reason.contains("JSON twin of feed version 3"), "{reason}");

        let fresh = pretty.into_bytes();
        assert_eq!(refused_feed(&fresh, TARGET, FeedFormat::Json), None);
    }
}
