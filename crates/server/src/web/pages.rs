//! HTML pages: dashboard, snapshots, item search/browse, item & pet detail,
//! opportunities, market overview, watchlist and the terminology page.
//! Every page is complete server-rendered HTML; `app.js` only enhances it.

// Page renderers are linear HTML builders: each handler assembles one page
// top-to-bottom. Splitting them into artificial sub-functions just to satisfy
// a line counter would hurt readability, so the pedantic length lint is
// relaxed module-wide (the SecOutfall-style scoped-allow precedent).
#![allow(clippy::too_many_lines)]
#![allow(clippy::unused_async)]

use std::{
    collections::{
        HashMap,
        HashSet,
    },
    fmt::Write as _,
    sync::Arc,
};

use amtracker_core::{
    domain::{
        utc_day,
        BlockLedger,
        BrowseError,
        Category,
        Flavor,
        ItemRef,
        ListingRow,
        ListingSortKey,
        MetricBlock,
        PayloadKind,
        SearchHit,
        Span,
        TargetId,
        TimeLeftBand,
    },
    error::StoreError,
    metrics::block_from_histograms,
    services::{
        buy_timing,
        sell_priority::PriorityScore,
    },
};
use axum::{
    extract::{
        Path,
        Query,
        State,
    },
    http::StatusCode,
    response::{
        IntoResponse,
        Redirect,
        Response,
    },
};

use super::{
    browse_query_params,
    category_param,
    health_blocking,
    mutations_open,
    non_empty_param,
    render::{
        self,
        component_bar,
        distribution_svg,
        freshness_badge,
        html_escape,
        human_age,
        human_in,
        human_time,
        item_cell,
        money,
        outcome_badge,
        page,
        quality_chip,
        sparkline,
        target_switcher,
        tip,
        url_encode_component,
    },
    target_param,
    AppState,
};

/// What the item detail page renders from the store, in one store pass: the
/// item-scoped day rows, the per-span metric blocks, the per-day chart rows
/// (via the golden single-day engine) and today's price-distribution
/// buckets.
type ItemPageData = (
    Vec<amtracker_core::domain::ItemDayRow>,
    Vec<(Span, Option<MetricBlock>)>,
    Vec<serde_json::Value>,
    std::collections::BTreeMap<i64, amtracker_core::domain::PriceBucket>,
    // Same identity on the other configured targets: (target, d7 block).
    Vec<(TargetId, Option<MetricBlock>)>,
    // When-to-buy fuel: day rows over the weekday range and the permanent
    // intraday hour fold (bounded only by its own retention knob).
    Vec<amtracker_core::domain::ItemDayRow>,
    Vec<amtracker_core::domain::ItemHourRow>,
    // The sold/expired ledger counts behind the 14-day sale rate.
    Option<amtracker_core::domain::SaleCounts>,
);

/// Watchlist membership key: kind-prefixed identity string, so items and
/// pets (and different pet variants) can never collide.
fn item_key(item: &ItemRef) -> String {
    match item {
        ItemRef::Item { item_id } => format!("i:{item_id}"),
        ItemRef::Pet { species, level, quality, breed } => {
            format!("p:{species}:{level}:{quality}:{breed}")
        }
    }
}

/// JSON body for the watchlist mutation endpoints, ready for the
/// `data-watch-*` button attributes.
fn watch_payload(target: &TargetId, item: &ItemRef) -> String {
    let value = match item {
        ItemRef::Item { item_id } => serde_json::json!({
            "target": target.as_str(), "type": "item", "itemID": item_id
        }),
        ItemRef::Pet { species, level, quality, breed } => serde_json::json!({
            "target": target.as_str(), "type": "pet", "speciesID": species,
            "level": level, "qualityID": quality, "breedID": breed
        }),
    };
    value.to_string()
}

/// Watch/unwatch button. Open instances render it live; protected instances
/// render it disabled for the browser key layer to enable (`app.js` unlocks
/// `data-auth` controls once a token is stored — the token itself never
/// reaches the server-rendered HTML).
fn watch_button(open: bool, watched: bool, target: &TargetId, item: &ItemRef) -> String {
    let auth = if open { "" } else { " data-auth=\"1\" disabled" };
    let payload = html_escape(&watch_payload(target, item));
    if watched {
        format!(
            "<button class=\"btn btn-sm btn-danger\" data-watch-remove='{payload}'{auth} \
             title=\"remove from watchlist\">unwatch</button>"
        )
    } else {
        format!(
            "<button class=\"btn btn-sm\" data-watch-add='{payload}'{auth} \
             title=\"add to watchlist\">watch</button>"
        )
    }
}

/// UTC calendar date label for a day number (chart axes).
fn day_label(day: i64) -> String {
    time::OffsetDateTime::from_unix_timestamp(day * 86_400)
        .ok()
        .and_then(|ts| ts.format(&time::macros::format_description!("[year]-[month]-[day]")).ok())
        .unwrap_or_else(|| day.to_string())
}

// ---------------------------------------------------------------- dashboard

/// `GET /` — fleet overview: KPIs, per-target health cards, feed links,
/// recent ingest cycles. Auto-reloads every 30s (JS-enhanced).
pub(crate) async fn dashboard(State(state): State<Arc<AppState>>) -> Response {
    let health = match health_blocking(&state).await {
        Ok(health) => health,
        Err(response) => return *response,
    };
    let counts = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        move || state.catalog.counts()
    });
    let counts = match counts.await {
        Ok(Ok(counts)) => counts,
        Ok(Err(error)) => return render::store_error_page(error).await,
        Err(error) => {
            return render::store_error_page(StoreError::Backend(error.to_string())).await
        }
    };
    let cycles = state.recent_cycles.snapshot();
    let open = mutations_open(&state.config);
    // The scheduler's live fetch schedule, keyed per (target, kind) for the
    // target cards below.
    let schedule: HashMap<(String, PayloadKind), crate::scheduler::ScheduleEntry> = {
        let timers = state.timers.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        crate::scheduler::schedule_view(&state.config.targets, &timers, std::time::Instant::now())
            .into_iter()
            .map(|entry| ((entry.target.clone(), entry.kind), entry))
            .collect()
    };

    let mut body = String::from("<div class=\"cards\">");
    let _ = write!(
        body,
        "<div class=\"card\"><h3>{}</h3><div class=\"kpi\">{} <small>configured</small></div></div>",
        tip("targets", "Configured market sources (Blizzard connected realms or conforming static endpoints)."),
        state.config.targets.len()
    );
    let _ = write!(
        body,
        "<div class=\"card\"><h3>{}</h3><div class=\"kpi\">{} <small>items</small> · {} <small>pets</small></div>\
         <p class=\"muted\" style=\"margin:0\">{} {}</p></div>",
        tip("named catalog", "How many item and pet-species names have been resolved into the search catalog (via the Blizzard item/pet APIs)."),
        counts.items,
        counts.pets,
        tip("items", "Named item records in the catalog."),
        tip("pets", "Named battle-pet species records in the catalog.")
    );
    let fresh = health
        .iter()
        .flat_map(|t| t.kinds.iter())
        .filter(|k| k.age_seconds.is_some_and(|age| age < 3600))
        .count();
    let _ = write!(
        body,
        "<div class=\"card\"><h3>{}</h3><div class=\"kpi\">{} <small>/ {} snapshots fresh</small></div>\
         <p class=\"muted\" style=\"margin:0\">{} {}</p></div>",
        tip("freshness", "A snapshot counts as fresh when it was fetched within the last hour."),
        fresh,
        health.iter().map(|t| t.kinds.len()).sum::<usize>(),
        tip("snapshots", "One row per configured target and payload kind (commodities, item auctions)."),
        tip("fresh", "Fetched within the last hour.")
    );
    let _ = write!(
        body,
        "<div class=\"card\"><h3>{}</h3><div class=\"kpi\">{} <small>recent cycles</small></div></div>",
        tip("recent cycles", "The last ingest cycles run by the scheduler or via “fetch now” — success, 304, failures and panics alike."),
        cycles.len()
    );
    body.push_str("</div>");

    body.push_str("<h2>targets</h2><div class=\"cards\">");
    for target in &state.config.targets {
        let _ = write!(
            body,
            "<div class=\"card\"><h3><a href=\"/opportunities?target={}\">{}</a></h3>",
            html_escape(target.id.as_str()),
            html_escape(target.id.as_str())
        );
        let _ = write!(
            body,
            "<p class=\"muted\" style=\"margin:.1rem 0 .5rem\">{}</p>",
            html_escape(&target.describe())
        );
        let target_health = health.iter().find(|h| h.target == target.id);
        if let Some(target_health) = target_health {
            for kind in &target_health.kinds {
                let interval = match kind.kind {
                    PayloadKind::Commodities => target.poll.commodities_secs,
                    PayloadKind::Auctions => target.poll.auctions_secs,
                };
                let _ = write!(
                    body,
                    "<div class=\"kv\"><span class=\"k\">{}</span><span class=\"v\">{}</span></div>",
                    tip(kind.kind.as_str(), "Payload kind: the commodity auction house dump, or the per-item auction house dump."),
                    freshness_badge(kind.age_seconds, interval)
                );
                let schedule_row = schedule.get(&(target.id.0.clone(), kind.kind));
                let _ = write!(
                    body,
                    "<div class=\"kv\"><span class=\"k\">{}</span><span class=\"v\">{}</span></div>",
                    tip(
                        "next fetch",
                        "When the scheduler polls this payload next. The first fetch after a \
                         restart is jittered across the poll interval; a rate-limited poll \
                         parks until the source's Retry-After. The page reloads every 30 s."
                    ),
                    next_fetch_cell(schedule_row)
                );
                if let Some(meta) = &kind.latest {
                    let _ = write!(
                        body,
                        "<div class=\"kv\"><span class=\"k\">{}</span><span class=\"v\">{} <span class=\"muted\">({})</span></span></div>",
                        tip("latest fetch", "When this snapshot was stored, and its age."),
                        human_time(meta.fetched_at),
                        human_age(kind.age_seconds.unwrap_or(0))
                    );
                    let dropped_note = if meta.dropped_count > 0 {
                        format!(
                            " <span class=\"bad\">{}</span>",
                            tip("dropped!", "Some rows failed the strict ACL parse and were counted, never ingested. A persistent non-zero value means the source format drifted.")
                        )
                    } else {
                        String::new()
                    };
                    let _ = write!(
                        body,
                        "<div class=\"kv\"><span class=\"k\">{}</span><span class=\"v num\">{} rows · {}{}</span></div>",
                        tip("entries", "Listings that survived the strict parse into this snapshot."),
                        meta.entry_count,
                        meta.dropped_count,
                        dropped_note
                    );
                }
            }
        }
        let fetch_button = format!(
            "<button class=\"btn btn-sm\" data-fetch-now=\"{}\"{} \
             title=\"run one ingest cycle for this target right now\">fetch now</button>",
            html_escape(target.id.as_str()),
            if open { "" } else { " data-auth=\"1\" disabled" }
        );
        let _ = write!(
            body,
            "<div style=\"margin-top:.6rem;display:flex;gap:.4rem;flex-wrap:wrap\">{fetch_button}</div>"
        );
        body.push_str("</div>");
    }
    body.push_str("</div>");

    body.push_str("<h2>feeds</h2><div class=\"cards\">");
    for target in &state.config.targets {
        let slug = html_escape(target.id.as_str());
        let _ = write!(
            body,
            "<div class=\"card\"><h3>{slug}</h3><p class=\"feed-links\" style=\"margin:.2rem 0\">\
             <a href=\"/feed.lua?target={slug}\">feed.lua</a> · \
             <a href=\"/api/feed.json?target={slug}\">feed.json</a></p>\
             <p class=\"muted\" style=\"margin:.2rem 0 0\">{} {}</p></div>",
            tip("feed.lua", "The market file the AuctiMogger Database addon loads: copy it over a slot of the addon (Market1.lua .. Market6.lua), then /reload."),
            tip("feed.json", "The same market, decoded — for reading and for scripts.")
        );
    }
    body.push_str("</div>");

    // The addon itself comes from this tracker: one line to its manifest and
    // to the command that installs it.
    let _ = write!(
        body,
        "<p class=\"muted\" style=\"margin:.2rem 0 0\">The addon itself: <a href=\"/api/addon/manifest\">/api/addon/manifest</a> — \
         install or update it in game with <code>auctimogger-tracker addon-sync --url &lt;this tracker&gt; \
         --addons-dir &lt;Interface/AddOns&gt;</code>.</p>"
    );

    body.push_str("<h2>recent cycles</h2>");
    if cycles.is_empty() {
        body.push_str(
            "<div class=\"empty\">No ingest cycles have run since this process started. \
             They appear here as the scheduler ticks (or use “fetch now”).</div>",
        );
    } else {
        body.push_str("<div class=\"scroll-x\"><table id=\"cycles\"><thead><tr>");
        for (label, tip_text) in [
            ("when", "When the cycle finished (hover for the absolute UTC time)."),
            ("target", "Market source the cycle ran for."),
            ("kind", "Payload kind polled by this cycle."),
            ("outcome", "fresh = new data stored · not-modified = source answered 304 · empty = valid payload with zero listings · failed/panicked = error (see message)."),
            ("entries", "Listings accepted into the snapshot."),
            ("dropped", "Listings rejected by the strict parse (counted, never ingested)."),
            ("folds", "Distinct items whose per-day fold changed."),
            ("credits", "Sell-through credits granted by closing vanished listings."),
            ("message", "Error detail for failed or panicked cycles."),
        ] {
            let _ = write!(body, "<th data-sortable>{}</th>", tip(label, tip_text));
        }
        body.push_str("</tr></thead><tbody>");
        for cycle in cycles.iter().rev() {
            let _ = write!(
                body,
                "<tr><td title=\"{}\">{}</td><td>{}</td><td>{}</td><td>{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td class=\"muted\">{}</td></tr>",
                html_escape(&human_time(cycle.at)),
                html_escape(&human_age(state.clock.now().saturating_sub(cycle.at))),
                html_escape(&cycle.target),
                html_escape(&cycle.kind),
                outcome_badge(&cycle.outcome),
                cycle.entries,
                cycle.entries,
                cycle.dropped,
                cycle.dropped,
                cycle.folds,
                cycle.folds,
                cycle.credits,
                cycle.credits,
                html_escape(cycle.error.as_deref().unwrap_or(""))
            );
        }
        body.push_str("</tbody></table></div>");
        let _ = write!(
            body,
            "<p><button class=\"btn btn-sm\" data-csv=\"cycles\">export CSV</button> \
             <span class=\"muted\" data-autoreload-note>page auto-reloads every 30s</span></p>"
        );
    }

    page("dashboard", "dashboard", &body, None)
}

/// The dashboard's "next fetch" cell: a countdown, an in-flight badge, a
/// rate-limit park notice, or a dash when the scheduler has not seeded the
/// timer yet (the board fills during startup).
fn next_fetch_cell(entry: Option<&crate::scheduler::ScheduleEntry>) -> String {
    let Some(entry) = entry else {
        return "<span class=\"muted\">—</span>".into();
    };
    if entry.running {
        return format!(
            "<span class=\"badge ok\" tabindex=\"0\" data-tip=\"{}\">running now</span>",
            html_escape(
                "A cycle for this payload is in flight right now (scheduler or manual fetch).",
            )
        );
    }
    if let Some(parked) = entry.backoff_in_secs {
        return format!(
            "<span class=\"badge warn\" tabindex=\"0\" data-tip=\"{}\">parked · retry in {}</span>",
            html_escape(
                "The source answered rate-limited (429) with a Retry-After; the poll is \
                 parked until then, then resumes on its normal cadence.",
            ),
            human_in(parked)
        );
    }
    if entry.next_due_in_secs == 0 {
        return format!(
            "<span class=\"badge warn\" tabindex=\"0\" data-tip=\"{}\">due now</span>",
            html_escape(
                "The poll interval has elapsed; the scheduler runs it on its next 30 s tick.",
            )
        );
    }
    format!(
        "<span tabindex=\"0\" data-tip=\"{}\">in {}</span>",
        html_escape(
            "Countdown to the next scheduled poll. The page auto-reloads every 30 s, so \
             this stays current without a manual refresh."
        ),
        human_in(entry.next_due_in_secs)
    )
}

// ---------------------------------------------------------------- snapshots

/// `GET /snapshots` — recent snapshot history per target and payload kind.
pub(crate) async fn snapshots_page(State(state): State<Arc<AppState>>) -> Response {
    let health = match health_blocking(&state).await {
        Ok(health) => health,
        Err(response) => return *response,
    };
    // One blocking pass per (target, kind) pair; the history ring is small
    // (8 per kind).
    let histories = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let targets: Vec<TargetId> = state.config.targets.iter().map(|t| t.id.clone()).collect();
        move || -> Result<Vec<(TargetId, PayloadKind, Vec<amtracker_core::domain::SnapshotMeta>)>, StoreError> {
            let mut out = Vec::new();
            for target in &targets {
                for kind in [PayloadKind::Commodities, PayloadKind::Auctions] {
                    let rows = state.snapshots.list_recent(target, kind, 8)?;
                    out.push((target.clone(), kind, rows));
                }
            }
            Ok(out)
        }
    });
    let histories = match histories.await {
        Ok(Ok(histories)) => histories,
        Ok(Err(error)) => return render::store_error_page(error).await,
        Err(error) => {
            return render::store_error_page(StoreError::Backend(error.to_string())).await
        }
    };

    let mut body = String::new();
    for (target, kind, rows) in &histories {
        let interval_target = state.config.find_target(target.as_str());
        let interval = interval_target.map_or(300, |t| match kind {
            PayloadKind::Commodities => t.poll.commodities_secs,
            PayloadKind::Auctions => t.poll.auctions_secs,
        });
        let health_row = health
            .iter()
            .find(|h| &h.target == target)
            .and_then(|h| h.kinds.iter().find(|k| k.kind == *kind));
        let _ = write!(
            body,
            "<h2>{} · {} {}</h2>",
            html_escape(target.as_str()),
            tip(
                kind.as_str(),
                "Payload kind: commodities (commodity AH dump) or auctions (per-item AH dump)."
            ),
            freshness_badge(health_row.and_then(|k| k.age_seconds), interval)
        );
        if rows.is_empty() {
            body.push_str("<div class=\"empty\">no snapshots stored yet — run a fetch cycle</div>");
            continue;
        }
        body.push_str("<div class=\"scroll-x\"><table><thead><tr>");
        for (label, tip_text) in [
            ("id", "Storage-assigned monotonic snapshot id."),
            ("fetched at", "When the tracker stored this snapshot (UTC)."),
            ("source modified", "The source's Last-Modified header — the addon's freshness anchor. “—” when the source does not send it."),
            ("entries", "Listings that survived the strict parse."),
            ("dropped", "Listings rejected by the strict parse (counted, never ingested). Hover for the per-reason breakdown when the source classifies them."),
            ("status", "Storage status of the snapshot."),
        ] {
            let _ = write!(body, "<th data-sortable>{}</th>", tip(label, tip_text));
        }
        body.push_str("</tr></thead><tbody>");
        for meta in rows {
            // Per-reason breakdown as the hover title: "reason ×count",
            // most frequent first; empty when the source drops nothing or
            // does not classify (pre-v5 rows read empty too).
            let mut reasons: Vec<(&String, &u64)> = meta.dropped_reasons.iter().collect();
            reasons.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
            let breakdown = reasons
                .iter()
                .map(|(reason, count)| format!("{reason} ×{count}"))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = write!(
                body,
                "<tr><td class=\"num\" data-v=\"{}\"><a href=\"/browse?target={}&amp;kind={}&amp;snapshot={}\">{}</a></td><td>{}</td><td>{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td class=\"num\" data-v=\"{}\" title=\"{}\">{}</td><td>{}</td></tr>",
                meta.id,
                html_escape(target.as_str()),
                kind.as_str(),
                meta.id,
                meta.id,
                human_time(meta.fetched_at),
                meta.source_last_modified.map_or_else(|| "—".into(), human_time),
                meta.entry_count,
                meta.entry_count,
                meta.dropped_count,
                html_escape(&breakdown),
                meta.dropped_count,
                html_escape(meta.status.as_str())
            );
        }
        body.push_str("</tbody></table></div>");
    }
    page("snapshots", "snapshots", &body, None)
}

// ------------------------------------------------------- snapshot browsing

/// Conventional quality ladder behind the viewer's quality filter; the store
/// matches case-insensitively so the Blizzard ("Common") and Wowhead
/// ("common") catalog spellings both hit.
const BROWSE_QUALITIES: &[&str] =
    &["Poor", "Common", "Uncommon", "Rare", "Epic", "Legendary", "Artifact"];

/// Viewer label for a remaining-time band (the AH duration column).
fn band_label(band: TimeLeftBand) -> &'static str {
    match band {
        TimeLeftBand::Short => "short",
        TimeLeftBand::Medium => "medium",
        TimeLeftBand::Long => "long",
        TimeLeftBand::VeryLong => "very long",
    }
}

/// The viewer's name cell: the catalog name when enriched, the raw identity
/// when sparse, linked into the item/pet detail page. Rows carry their name
/// from the store's catalog join — no second resolution pass.
fn browse_item_cell(target: &TargetId, row: &ListingRow, kind: PayloadKind) -> String {
    let target_slug = html_escape(target.as_str());
    let (href, label, export) = match &row.item {
        ItemRef::Item { item_id } => {
            // The dump's kind picks the tab the link lands on (the other
            // market's tab would be empty for dump-only identities).
            let category = match kind {
                PayloadKind::Commodities => Category::Commodity,
                PayloadKind::Auctions => Category::Item,
            };
            // CSV keeps the stable identity first, then the resolved name
            // when the catalog has one (the raw label exports bare).
            let export = match &row.name {
                Some(name) => format!("item {item_id} · {name}"),
                None => format!("item {item_id}"),
            };
            (
                format!("/items/{target_slug}/{item_id}?category={}", category.as_str()),
                row.name.clone().unwrap_or_else(|| format!("item {item_id}")),
                export,
            )
        }
        ItemRef::Pet { species, level, quality, breed } => {
            // Species alone collapses variants in the export; carry the full
            // tuple so CSV rows stay distinguishable per auction variant.
            let variant =
                format!("pet {species} · lvl {level} · quality {quality} · breed {breed}");
            let export = match &row.name {
                Some(name) => format!("{variant} · {name}"),
                None => variant,
            };
            (
                format!(
                    "/items/{target_slug}/pet/{species}?level={level}&quality={quality}&breed={breed}&category=pet"
                ),
                row.name.clone().unwrap_or_else(|| format!("pet {species}")),
                export,
            )
        }
    };
    format!(
        "<td data-export=\"{}\"><a href=\"{}\">{}</a></td>",
        html_escape(&export),
        html_escape(&href),
        html_escape(&label)
    )
}

/// `GET /browse?target=&kind=&snapshot=&q=&item=&class=&quality=&sort=&dir=&page=`
/// — the snapshot viewer: one stored snapshot's listings laid out like the
/// in-game auction house's browse tab (toolbar filters, sortable columns,
/// page arrows). Without `snapshot`, the newest snapshot of the pair serves,
/// so the default view behaves like the live AH; pinning an id freezes
/// history the game cannot show.
pub(crate) async fn browse_page(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let mut body = String::new();
    let target = match target_param(&params, &state.config) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    // Empty-string params (unselected dropdowns) mean "absent", not 400.
    let kind = match non_empty_param(&params, "kind") {
        None => PayloadKind::Commodities,
        Some(raw) => match PayloadKind::parse(&raw) {
            Some(kind) => kind,
            None => {
                return (StatusCode::BAD_REQUEST, "unknown kind (expected commodities|auctions)")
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
    let query = match browse_query_params(&params, false) {
        Ok(query) => query,
        Err(message) => return (StatusCode::BAD_REQUEST, message).into_response(),
    };
    let item_id = query.item_id;
    let q = query.name_prefix.clone();
    let class = query.class.clone();
    let quality = query.quality.clone();
    let sort = query.sort;
    let desc = query.desc;
    let flavor = super::target_flavor(&state.config, &target);

    let browse = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        move || {
            let meta = state.browse.resolve(&target, kind, snapshot_id)?;
            let recent = state.snapshots.list_recent(&target, kind, 30)?;
            let classes = state.browse.classes(&flavor, meta.id)?;
            let page = state.browse.page(&flavor, meta.id, query)?;
            Ok((meta, recent, classes, page))
        }
    });
    let (meta, recent, classes, data) = match browse.await {
        Ok(Ok(tuple)) => tuple,
        Ok(Err(BrowseError::NoSnapshots)) => {
            body.push_str(
                "<div class=\"empty\">no snapshots stored yet for this market — run a fetch \
                 cycle (or use “fetch now” on the dashboard) and browse it here</div>",
            );
            return page("browse", "browse", &body, None);
        }
        Ok(Err(BrowseError::UnknownSnapshot)) => {
            return (StatusCode::NOT_FOUND, "unknown snapshot id").into_response();
        }
        Ok(Err(BrowseError::SnapshotMismatch)) => {
            return (StatusCode::BAD_REQUEST, "snapshot belongs to a different target/kind")
                .into_response();
        }
        Ok(Err(BrowseError::Store(error))) => return render::store_error_page(error).await,
        Err(error) => {
            return render::store_error_page(StoreError::Backend(error.to_string())).await;
        }
    };

    // Preserves every current filter in header-sort and pagination links.
    // Filter values are percent-encoded first: html_escape alone is HTML
    // safety, not URL safety (a raw `&` splits the query, `#` truncates it,
    // `+` decodes as a space).
    let browse_url = |sort_key: Option<ListingSortKey>, dir: bool, page_no: u32| -> String {
        let mut parts = vec![
            format!("target={}", html_escape(&url_encode_component(target.as_str()))),
            format!("kind={}", kind.as_str()),
        ];
        if let Some(id) = snapshot_id {
            parts.push(format!("snapshot={id}"));
        }
        if let Some(prefix) = &q {
            parts.push(format!("q={}", html_escape(&url_encode_component(prefix))));
        }
        if let Some(id) = item_id {
            parts.push(format!("item={id}"));
        }
        if let Some(label) = &class {
            parts.push(format!("class={}", html_escape(&url_encode_component(label))));
        }
        if let Some(label) = &quality {
            parts.push(format!("quality={}", html_escape(&url_encode_component(label))));
        }
        if let Some(key) = sort_key {
            parts.push(format!("sort={}", key.as_str()));
            if dir {
                parts.push("dir=desc".into());
            }
        }
        parts.push(format!("page={page_no}"));
        format!("/browse?{}", parts.join("&amp;"))
    };
    // Sortable header: the label is the link (server-side sort — no
    // data-sortable hook, so app.js client sorting never fights it); the
    // active column carries an arrow and its aria-sort state, and clicking
    // it flips the direction, vanilla-style.
    let sortable_header = |label: &str, tip_text: &str, key: ListingSortKey| -> String {
        let active = sort == key;
        let arrow = if active && desc {
            " ▼"
        } else if active {
            " ▲"
        } else {
            ""
        };
        let href =
            if active { browse_url(Some(key), !desc, 1) } else { browse_url(Some(key), false, 1) };
        let aria = if active {
            format!(" aria-sort=\"{}\"", if desc { "descending" } else { "ascending" })
        } else {
            String::new()
        };
        format!(
            "<th{aria}><span class=\"tip\" tabindex=\"0\" data-tip=\"{}\"><a href=\"{}\">{}{arrow}</a></span></th>",
            html_escape(tip_text),
            href,
            html_escape(label)
        )
    };
    let plain_header = |label: &str, tip_text: &str| -> String {
        format!(
            "<th><span class=\"tip\" tabindex=\"0\" data-tip=\"{}\">{}</span></th>",
            html_escape(tip_text),
            html_escape(label)
        )
    };

    let _ = write!(
        body,
        "<h2>snapshot viewer</h2><p class=\"muted\">snapshot {} — fetched {} · {} listings \
         accepted, {} dropped by the strict parse</p>",
        meta.id,
        html_escape(&human_time(meta.fetched_at)),
        meta.entry_count,
        meta.dropped_count
    );

    // One GET toolbar: every filter is a named field so the view is fully
    // shareable; selects auto-submit (noscript gets the go button).
    let _ = write!(
        body,
        "<form class=\"toolbar\" method=\"get\" action=\"/browse\">\
         <input type=\"hidden\" name=\"target\" value=\"{}\">\
         <label for=\"browse-kind\">kind</label>\
         <select id=\"browse-kind\" name=\"kind\" data-autosubmit>",
        html_escape(target.as_str())
    );
    for candidate in [PayloadKind::Commodities, PayloadKind::Auctions] {
        let selected = if candidate == kind { " selected" } else { "" };
        let _ = write!(
            body,
            "<option value=\"{}\"{selected}>{}</option>",
            candidate.as_str(),
            candidate.as_str()
        );
    }
    body.push_str("</select>");
    let _ = write!(
        body,
        "<label for=\"browse-snapshot\">snapshot</label>\
         <select id=\"browse-snapshot\" name=\"snapshot\" data-autosubmit><option value=\"\"{}>latest</option>",
        if snapshot_id.is_none() { " selected" } else { "" }
    );
    for candidate in &recent {
        let selected = if Some(candidate.id) == snapshot_id { " selected" } else { "" };
        let _ = write!(
            body,
            "<option value=\"{}\"{selected}>{} · {} · {} listings</option>",
            candidate.id,
            candidate.id,
            html_escape(&human_time(candidate.fetched_at)),
            candidate.entry_count
        );
    }
    // A pinned snapshot older than the recent window has no option of its
    // own; without this the select silently displays "latest" and a toolbar
    // submit would drop the pin. Render it as an explicit selected entry.
    if let Some(id) = snapshot_id {
        if !recent.iter().any(|candidate| candidate.id == id) {
            let _ = write!(
                body,
                "<option value=\"{id}\" selected>{id} · {} · {} listings</option>",
                html_escape(&human_time(meta.fetched_at)),
                meta.entry_count
            );
        }
    }
    body.push_str("</select>");
    let _ = write!(
        body,
        "<input name=\"q\" value=\"{}\" placeholder=\"name starts with…\" aria-label=\"name prefix\">\
         <input name=\"item\" type=\"number\" min=\"1\" value=\"{}\" placeholder=\"item id\" aria-label=\"exact item id\">",
        html_escape(&q.clone().unwrap_or_default()),
        item_id.map_or(String::new(), |id| id.to_string())
    );
    body.push_str(
        "<label for=\"browse-class\">class</label>\
         <select id=\"browse-class\" name=\"class\" data-autosubmit><option value=\"\">all</option>",
    );
    for summary in &classes {
        let selected =
            if class.as_deref() == Some(summary.class.as_str()) { " selected" } else { "" };
        let _ = write!(
            body,
            "<option value=\"{}\"{selected}>{} ({})</option>",
            html_escape(&summary.class),
            html_escape(&summary.class),
            summary.listings
        );
    }
    body.push_str(
        "</select><label for=\"browse-quality\">quality</label>\
         <select id=\"browse-quality\" name=\"quality\" data-autosubmit><option value=\"\">all</option>",
    );
    for candidate in BROWSE_QUALITIES {
        let selected = if quality.as_deref() == Some(*candidate) { " selected" } else { "" };
        let _ = write!(body, "<option value=\"{candidate}\"{selected}>{candidate}</option>");
    }
    body.push_str(
        "</select><button class=\"btn btn-sm\" type=\"submit\">search</button>\
         <noscript><button class=\"btn btn-sm\" type=\"submit\">go</button></noscript></form>",
    );

    if data.total == 0 {
        let why = if meta.entry_count == 0 {
            "this snapshot is empty — the source answered with zero listings"
        } else {
            "no listings match these filters"
        };
        let _ = write!(body, "<div class=\"empty\">{why}</div>");
    } else {
        let _ = write!(
            body,
            "<p class=\"muted\">{} listings match · page {} of {}</p>\
             <div class=\"scroll-x\"><table id=\"browse\"><thead><tr>",
            data.total, data.page, data.pages
        );
        body.push_str(&sortable_header(
            "price",
            "Per-unit price in copper (the AH min price). Click again to flip the order.",
            ListingSortKey::Price,
        ));
        body.push_str(&plain_header(
            "item",
            "Item or pet the listing offers — click for its full history.",
        ));
        body.push_str(&plain_header(
            "lvl",
            "Item level from the catalog (— until the API enrichment reports one; non-equipment never has one); pets show their auction level.",
        ));
        body.push_str(&sortable_header("qty", "Listing stack size.", ListingSortKey::Quantity));
        body.push_str(&sortable_header(
            "time left",
            "Remaining-time band last reported by the source: short < 30m, medium < 2h, long < 12h, very long beyond.",
            ListingSortKey::TimeLeft,
        ));
        body.push_str(&plain_header(
            "bid",
            "Current bid (auctions-kind listings only; commodities have none).",
        ));
        body.push_str("</tr></thead><tbody>");
        for row in &data.rows {
            let level = match &row.item {
                ItemRef::Pet { level, .. } => Some(i64::from(*level)),
                ItemRef::Item { .. } => row.item_level,
            };
            // The machine attribute is only rendered when a bid exists: a
            // "-1" sentinel would read as a one-copper bid to data consumers.
            let bid_attr = row.bid.map_or_else(String::new, |bid| format!(" data-v=\"{bid}\""));
            let _ = write!(
                body,
                "<tr><td class=\"num\" data-v=\"{}\">{}</td>{}\
                 <td class=\"num\">{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td>{}</td>\
                 <td class=\"num\"{}>{}</td></tr>",
                row.unit_price,
                money(row.unit_price),
                browse_item_cell(&target, row, kind),
                level.map_or_else(|| "—".to_string(), |level| level.to_string()),
                row.quantity,
                row.quantity,
                band_label(row.time_left),
                bid_attr,
                row.bid.map_or_else(|| "—".to_string(), money)
            );
        }
        body.push_str("</tbody></table></div>");

        // Page arrows, vanilla style: prev on the left, next on the right.
        body.push_str("<div class=\"pagenav\">");
        if data.page > 1 {
            let _ = write!(
                body,
                "<a class=\"btn btn-sm\" href=\"{}\">← prev</a>",
                browse_url(Some(sort), desc, data.page - 1)
            );
        } else {
            body.push_str("<span class=\"muted\">← prev</span>");
        }
        let _ = write!(body, "<span class=\"muted\">page {} of {}</span>", data.page, data.pages);
        if data.page < data.pages {
            let _ = write!(
                body,
                "<a class=\"btn btn-sm\" href=\"{}\">next →</a>",
                browse_url(Some(sort), desc, data.page + 1)
            );
        } else {
            body.push_str("<span class=\"muted\">next →</span>");
        }
        body.push_str("</div>");
        body.push_str(
            "<p><button class=\"btn btn-sm\" data-csv=\"browse\">export CSV</button></p>",
        );
    }
    page("browse", "browse", &body, Some(target_switcher(&state.config, "/browse", &target, &[])))
}

// ------------------------------------------------------------ items search

/// `GET /items?q=&after_name=&after_kind=&after_id=` — name search with
/// completions plus an alphabetical catalog browser (keyset-paginated).
pub(crate) async fn items_page(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let target = match target_param(&params, &state.config) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let query = params.get("q").cloned().unwrap_or_default();
    let switcher = target_switcher(&state.config, "/items", &target, &[("q", &query)]);

    let mut body = format!(
        "<div class=\"searchbox\"><input type=\"search\" id=\"q\" \
         placeholder=\"search item or pet name…\" autocomplete=\"off\" \
         data-search-endpoint=\"/api/search\" data-search-target=\"{}\" /></div>\
         <p class=\"muted\">type at least 2 characters — completions cover named items and pet species \
         (names resolve through the Wowhead-first source chain as items are seen or visited)</p>",
        html_escape(target.as_str())
    );

    if !query.trim().is_empty() {
        let hits = tokio::task::spawn_blocking({
            let state = Arc::clone(&state);
            let query = query.clone();
            move || state.search.search(&query, 25, 0)
        });
        match hits.await {
            Ok(Ok(hits)) => {
                if hits.is_empty() {
                    body.push_str(
                        "<div class=\"empty\">nothing named like that is in the catalog yet — \
                         names appear as the tracker sees items in dumps or as pages are visited</div>",
                    );
                } else {
                    body.push_str(
                        "<h2>results</h2><div class=\"scroll-x\"><table id=\"results\"><thead><tr>",
                    );
                    for (label, tip_text) in [
                        ("name", "Item or pet-species display name."),
                        ("kind", "item = tradable item · pet = battle-pet species (detail pages pick the canonical level-1 variant)."),
                        ("class", "Item class label from the API, when known."),
                        ("quality", "Quality label, color-coded with the loot convention."),
                        ("id", "Item id or pet species id."),
                    ] {
                        let _ = write!(body, "<th data-sortable>{}</th>", tip(label, tip_text));
                    }
                    body.push_str("</tr></thead><tbody>");
                    for hit in &hits {
                        match hit {
                            SearchHit::Item(record) => {
                                let _ = write!(
                                    body,
                                    "<tr><td><a href=\"/items/{}/{}\">{}</a></td><td>item</td>\
                                     <td>{}</td><td>{}</td><td class=\"num\" data-v=\"{}\">{}</td></tr>",
                                    html_escape(target.as_str()),
                                    record.item_id,
                                    html_escape(&record.name),
                                    html_escape(record.item_class.as_deref().unwrap_or("—")),
                                    quality_chip(record.quality.as_deref()),
                                    record.item_id,
                                    record.item_id
                                );
                            }
                            SearchHit::Pet(record) => {
                                let _ = write!(
                                    body,
                                    "<tr><td><a href=\"/items/{}/pet/{}\">{}</a></td>\
                                     <td><span class=\"badge pet\">pet</span></td><td>—</td><td>—</td>\
                                     <td class=\"num\" data-v=\"{}\">{}</td></tr>",
                                    html_escape(target.as_str()),
                                    record.species_id,
                                    html_escape(&record.name),
                                    record.species_id,
                                    record.species_id
                                );
                            }
                        }
                    }
                    body.push_str("</tbody></table></div>");
                }
            }
            Ok(Err(error)) => return render::store_error_page(error).await,
            Err(error) => {
                return render::store_error_page(StoreError::Backend(error.to_string())).await
            }
        }
    }

    // Alphabetical browse below the search (keyset pagination).
    // A present-but-unparseable `after_id` is a malformed link: rejecting it
    // beats silently skipping every same-name row below the i64::MAX
    // tiebreaker (an absent id keeps the legacy tiebreak for name-only
    // navigation).
    let after_id = match params.get("after_id") {
        None => None,
        Some(raw) => match raw.parse::<i64>() {
            Ok(id) => Some(id),
            Err(_) => {
                return (StatusCode::BAD_REQUEST, "after_id must be an integer").into_response();
            }
        },
    };
    let cursor = params.get("after_name").map(|after_name| amtracker_core::domain::BrowseCursor {
        name: after_name.clone(),
        kind: params.get("after_kind").cloned().unwrap_or_else(|| "item".into()),
        id: after_id.unwrap_or(i64::MAX),
    });
    let browse = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        move || state.catalog.browse(cursor.as_ref(), 30)
    });
    match browse.await {
        Ok(Ok((hits, has_more))) => {
            body.push_str("<h2>browse catalog</h2>");
            if hits.is_empty() {
                body.push_str("<div class=\"empty\">the catalog is empty so far — visit an item page or wait for the tracker to see named items</div>");
            } else {
                body.push_str("<div class=\"scroll-x\"><table id=\"browse\"><thead><tr>");
                for (label, tip_text) in [
                    ("name", "Display name."),
                    ("kind", "item or pet species."),
                    ("id", "Item id or species id."),
                ] {
                    let _ = write!(body, "<th data-sortable>{}</th>", tip(label, tip_text));
                }
                body.push_str("</tr></thead><tbody>");
                for hit in &hits {
                    let (kind_badge, href, name, id) = match hit {
                        SearchHit::Item(record) => (
                            String::from("item"),
                            format!("/items/{}/{}", html_escape(target.as_str()), record.item_id),
                            record.name.clone(),
                            record.item_id,
                        ),
                        SearchHit::Pet(record) => (
                            String::from("<span class=\"badge pet\">pet</span>"),
                            format!(
                                "/items/{}/pet/{}",
                                html_escape(target.as_str()),
                                record.species_id
                            ),
                            record.name.clone(),
                            record.species_id,
                        ),
                    };
                    let _ = write!(
                        body,
                        "<tr><td><a href=\"{href}\">{}</a></td><td>{kind_badge}</td>\
                         <td class=\"num\" data-v=\"{id}\">{id}</td></tr>",
                        html_escape(&name)
                    );
                }
                body.push_str("</tbody></table></div>");
                if has_more {
                    if let Some(last) = hits.last() {
                        let (last_name, last_kind, last_id) = match last {
                            SearchHit::Item(record) => {
                                (record.name.clone(), "item", record.item_id)
                            }
                            SearchHit::Pet(record) => {
                                (record.name.clone(), "pet", record.species_id)
                            }
                        };
                        let _ = write!(
                            body,
                            "<div class=\"pagenav\"><a class=\"btn btn-sm\" href=\"/items?target={}&amp;after_name={}&amp;after_kind={}&amp;after_id={}\">next page →</a> <span class=\"muted\">alphabetical, 30 per page</span></div>",
                            html_escape(target.as_str()),
                            html_escape(&url_encode_component(&last_name)),
                            last_kind,
                            last_id
                        );
                    }
                } else {
                    body.push_str("<p class=\"muted\">end of catalog</p>");
                }
                if params.contains_key("after_name") {
                    let _ = write!(
                        body,
                        "<div class=\"pagenav\"><a class=\"btn btn-sm\" href=\"/items?target={}\">↑ back to top</a></div>",
                        html_escape(target.as_str())
                    );
                }
            }
        }
        Ok(Err(error)) => return render::store_error_page(error).await,
        Err(error) => {
            return render::store_error_page(StoreError::Backend(error.to_string())).await
        }
    }

    page("items", "items", &body, Some(switcher))
}

// ------------------------------------------------------------- item detail

/// `GET /items/{target_id}/{item_id}` — one item's 30-day history.
pub(crate) async fn item_page(
    State(state): State<Arc<AppState>>,
    Path((target_id, item_id)): Path<(String, i64)>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let target = match super::known_target(&state.config, &target_id) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let category = match category_param(&params, Category::Item) {
        Ok(category) => category,
        Err(response) => return *response,
    };
    let item = ItemRef::Item { item_id };
    // Auto-landing: a bare URL (no ?category=) defaults to the item tab, but
    // a commodity-only identity would open on an empty page — "no price
    // history". Probe the two plain-item markets and redirect to the one
    // that actually holds folds. Explicit tab choices are always respected,
    // and probe errors degrade to the normal page instead of failing.
    if !params.contains_key("category") {
        let probe = tokio::task::spawn_blocking({
            let state = Arc::clone(&state);
            let target = target.clone();
            let item = item.clone();
            move || -> Option<Category> {
                let since = utc_day(state.clock.now()) - 29;
                let has_folds = |category: Category| {
                    state
                        .history
                        .item_day_rows_for_item(&target, &item, since, category)
                        .is_ok_and(|rows| !rows.is_empty())
                };
                if has_folds(Category::Item) {
                    None
                } else if has_folds(Category::Commodity) {
                    Some(Category::Commodity)
                } else {
                    None
                }
            }
        });
        if let Ok(Some(category_with_data)) = probe.await {
            // Preserve every other query param (a hand-crafted ?d=30 must
            // survive the landing): the Query map holds decoded values, so
            // re-encode; sorted for deterministic redirect targets.
            let mut extras: Vec<(&String, &String)> =
                params.iter().filter(|(key, _)| key.as_str() != "category").collect();
            extras.sort_unstable();
            let mut location = format!(
                "/items/{}/{}?category={}",
                target.as_str(),
                item_id,
                category_with_data.as_str()
            );
            for (key, value) in extras {
                let _ = write!(
                    location,
                    "&{}={}",
                    url_encode_component(key),
                    url_encode_component(value)
                );
            }
            return Redirect::to(&location).into_response();
        }
    }
    let name =
        resolve_item_name(&state, &super::target_flavor(&state.config, &target), item_id).await;
    item_detail_page(
        state,
        target,
        item,
        name,
        item_id.to_string(),
        String::new(),
        category,
        weeks_param(&params),
        days_param(&params),
    )
    .await
}

/// `GET /items/{target_id}/pet/{species_id}?level=&quality=&breed=` — one
/// battle-pet variant's history. Missing variant fields fall back to the
/// canonical level-1/quality-1/breed-0 tuple and say so on the page.
pub(crate) async fn pet_page(
    State(state): State<Arc<AppState>>,
    Path((target_id, species_id)): Path<(String, i64)>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let target = match super::known_target(&state.config, &target_id) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let level = params.get("level").and_then(|v| v.parse().ok()).unwrap_or(1);
    let quality = params.get("quality").and_then(|v| v.parse().ok()).unwrap_or(1);
    let breed = params.get("breed").and_then(|v| v.parse().ok()).unwrap_or(0);
    let defaulted = !params.contains_key("level")
        && !params.contains_key("quality")
        && !params.contains_key("breed");
    let item = ItemRef::Pet { species: species_id, level, quality, breed };
    let category = match category_param(&params, Category::Pet) {
        Ok(category) => category,
        Err(response) => return *response,
    };
    let name =
        resolve_pet_name(&state, &super::target_flavor(&state.config, &target), species_id).await;
    let note = if defaulted {
        format!(
            "<p class=\"muted\">showing the canonical variant ({}); links from watchlists or rankings carry the exact variant</p>",
            tip("level 1 · quality 1 · breed 0", "A search hit only knows the species, so the detail page defaults to the level-1, quality-1, breed-0 identity tuple. Data may live under other variants."),
        )
    } else {
        String::new()
    };
    item_detail_page(
        state,
        target,
        item,
        name,
        format!("pet {species_id}"),
        note,
        category,
        weeks_param(&params),
        days_param(&params),
    )
    .await
}

/// Resolves an item's display name (catalog first, then the item API) for
/// the target's game flavor. The name is auxiliary: failures degrade to a
/// placeholder.
async fn resolve_item_name(state: &Arc<AppState>, flavor: &Flavor, item_id: i64) -> Option<String> {
    let state2 = Arc::clone(state);
    let flavor2 = flavor.clone();
    let lookup = tokio::task::spawn_blocking(move || state2.catalog.ensure(&flavor2, item_id));
    match lookup.await {
        Ok(Ok(record)) => record.map(|r| r.name),
        Ok(Err(error)) => {
            tracing::warn!(item_id, error = %error, "item name lookup failed; rendering with placeholder");
            None
        }
        Err(error) => {
            tracing::warn!(item_id, error = %error, "item name lookup join failed");
            None
        }
    }
}

/// Resolves a pet species' display name (same degradation policy as items).
async fn resolve_pet_name(
    state: &Arc<AppState>,
    flavor: &Flavor,
    species_id: i64,
) -> Option<String> {
    let state2 = Arc::clone(state);
    let flavor2 = flavor.clone();
    let lookup =
        tokio::task::spawn_blocking(move || state2.catalog.ensure_pet(&flavor2, species_id));
    match lookup.await {
        Ok(Ok(record)) => record.map(|r| r.name),
        Ok(Err(error)) => {
            tracing::warn!(species_id, error = %error, "pet name lookup failed; rendering with placeholder");
            None
        }
        Err(error) => {
            tracing::warn!(species_id, error = %error, "pet name lookup join failed");
            None
        }
    }
}

/// Wall-clock cap for the render lane's inline lookups: page latency stays
/// bounded even during a source outage. Timed-out lookups keep running on
/// their blocking threads and land in the catalog whenever they finish, so
/// the next view (or the background warm-up) finds them cached.
const RENDER_RESOLVE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);

/// The render lane's name resolution for one table page, in two phases:
/// first an UNBOUNDED store pass names every id the catalog already holds
/// (local reads, no source, no deadline — a warmed catalog names the whole
/// table however long it is); then the first `[catalog].render_resolve_max`
/// still-unnamed ids resolve concurrently off the async runtime, where an
/// uncached id hits the source once ever (the catalog caches). `0`
/// disables that inline source lane only; the background warm-up still
/// fills the catalog over time.
async fn resolve_names(
    state: &Arc<AppState>,
    flavor: &Flavor,
    items: &[ItemRef],
) -> render::ItemNames {
    let mut names = render::ItemNames::default();
    // Distinct identities in first-appearance order (the table's top rows
    // are the ones worth the inline wait).
    let mut seen_items = HashSet::new();
    let mut seen_pets = HashSet::new();
    let mut distinct: Vec<ItemRef> = Vec::new();
    for item in items {
        let fresh = match item {
            ItemRef::Item { item_id } => seen_items.insert(*item_id),
            ItemRef::Pet { species, .. } => seen_pets.insert(*species),
        };
        if fresh {
            distinct.push(item.clone());
        }
    }
    // Phase 1 — the store pass. Warm rows cost one local read each, so it
    // runs for the whole table, whatever the inline budget; only its misses
    // reach the budgeted source lane below.
    let stored = {
        let state = Arc::clone(state);
        let flavor = flavor.clone();
        let distinct = distinct.clone();
        tokio::task::spawn_blocking(move || state.catalog.cached_names(&flavor, &distinct))
    };
    let stored = match stored.await {
        Ok(inner) => inner.map_err(|error| error.to_string()),
        Err(error) => Err(error.to_string()),
    };
    let mut pending: Vec<ItemRef> = Vec::new();
    match stored {
        Ok(stored) => {
            for (item, name) in distinct.iter().zip(stored) {
                match name {
                    Some(name) => match item {
                        ItemRef::Item { item_id } => {
                            names.items.insert(*item_id, name);
                        }
                        ItemRef::Pet { species, .. } => {
                            names.pets.insert(*species, name);
                        }
                    },
                    None => pending.push(item.clone()),
                }
            }
        }
        Err(error) => {
            tracing::warn!(error, "catalog store pass failed; falling back to the inline lane");
            pending = distinct;
        }
    }
    // Phase 2 — the bounded source lane: only not-yet-named ids may reach a
    // source here, capped at the budget in first-appearance order.
    let budget = usize::try_from(state.config.catalog.render_resolve_max).unwrap_or(0);
    if budget == 0 {
        return names;
    }
    pending.truncate(budget);
    let lookups = pending
        .into_iter()
        .map(|item| {
            let state = Arc::clone(state);
            let flavor = flavor.clone();
            tokio::task::spawn_blocking(move || match &item {
                ItemRef::Item { item_id } => state
                    .catalog
                    .ensure(&flavor, *item_id)
                    .map(|record| record.map(|r| (item, r.name))),
                ItemRef::Pet { species, .. } => state
                    .catalog
                    .ensure_pet(&flavor, *species)
                    .map(|record| record.map(|r| (item, r.name))),
            })
        })
        .collect::<Vec<_>>();
    let mut failures = 0usize;
    for lookup in lookups {
        match tokio::time::timeout(RENDER_RESOLVE_DEADLINE, lookup).await {
            Ok(Ok(Ok(Some((item, name))))) => match &item {
                ItemRef::Item { item_id } => {
                    names.items.insert(*item_id, name);
                }
                ItemRef::Pet { species, .. } => {
                    names.pets.insert(*species, name);
                }
            },
            Ok(Ok(Ok(None))) => {}
            Ok(Ok(Err(_)) | Err(_)) | Err(_) => failures += 1,
        }
    }
    if failures > 0 {
        tracing::warn!(failures, "some item names failed to resolve; rendering placeholders");
    }
    names
}

/// The shared item/pet detail renderer: name header, 30-day band chart
/// (JSON island + server SVG fallback), today's price distribution, the
/// per-span metric blocks and the watch action — all within one market
/// category (the tabs switch between them; merged views would mix two
/// markets' evidence).
// Linear HTML builder over a wide page surface; the argument count is the
// page's natural inputs (the module's too_many_lines precedent).
#[allow(clippy::too_many_arguments)]
async fn item_detail_page(
    state: Arc<AppState>,
    target: TargetId,
    item: ItemRef,
    name: Option<String>,
    id_label: String,
    note: String,
    category: Category,
    weeks: u32,
    days: u32,
) -> Response {
    let title_raw = name.unwrap_or_else(|| format!("{} (name unknown)", render::item_label(&item)));
    let title = html_escape(&title_raw);

    // The whole page's store reads happen in ONE blocking pass: day rows,
    // per-span blocks, per-day chart rows and today's distribution. The
    // chart/distribution folds come out of the same loop; `metrics.block`
    // re-reads folds per span, but its block cache makes repeat views cheap,
    // and duplicating its cache + sale-rate plumbing here would risk engine
    // drift. Day labels stay numeric and become UTC dates after the await.
    let today = utc_day(state.clock.now());
    let since = today - 29;
    // Aliased before the chart's `days` vector shadows the param names below.
    let when_weeks = weeks;
    let when_days = days;
    let weekday_since = today - i64::from(weeks * 7 - 1);
    let sample_since = today - i64::from(days) + 1;
    let page_data = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        let item = item.clone();
        move || -> Result<ItemPageData, StoreError> {
            let rows = state.history.item_day_rows_for_item(&target, &item, since, category)?;
            let mut days: Vec<i64> = rows.iter().map(|row| row.day).collect();
            days.sort_unstable();
            days.dedup();
            let mut chart_rows = Vec::with_capacity(days.len());
            let mut distribution = std::collections::BTreeMap::new();
            for day in days {
                let Some(fold) = state.history.load_fold(&target, &item, day, category)? else {
                    continue;
                };
                let histogram = fold.histogram();
                if day == today {
                    distribution = histogram.buckets.clone();
                }
                // Golden engine on the single-day fold: the chart's
                // percentiles are exactly what the addon would compute.
                if let Some(block) =
                    block_from_histograms(std::slice::from_ref(&histogram), BlockLedger::NONE)
                {
                    chart_rows.push(serde_json::json!({
                        "label": day,
                        "median": block.median,
                        "p05": block.p05,
                        "p75": block.p75,
                        "p95": block.p95,
                        "vwap": block.vwap,
                        "qty": block.qty_sum,
                        "n": block.n,
                    }));
                }
            }
            let mut blocks = Vec::with_capacity(4);
            for span in &[Span::D1, Span::D7, Span::D14, Span::D30] {
                blocks.push((*span, state.metrics.block(&target, &item, category, *span)?));
            }
            // When-to-buy fuel: the weekday range's day rows (folds — any
            // horizon) and the intraday hour cells (permanent fold — the
            // horizon is its own retention, not raw-listing retention).
            let weekday_rows =
                state.history.item_day_rows_for_item(&target, &item, weekday_since, category)?;
            let hour_cells = state.history.item_hour_cells(
                &target,
                &item,
                category.payload_kind(),
                sample_since,
            )?;
            // The raw ledger behind the blocks' 14-day sale rate.
            let counts = state.sales.sale_counts(
                &target,
                &item,
                amtracker_core::services::opportunity::SALE_RATE_WINDOW_DAYS,
                category,
            )?;
            // Cross-target comparison: the same identity + category on every
            // other configured target (cached d7 blocks — cheap by design).
            let mut peers = Vec::new();
            for other in state.config.targets.iter().filter(|t| t.id != target) {
                let block = state.metrics.block(&other.id, &item, category, Span::D7)?;
                peers.push((other.id.clone(), block));
            }
            Ok((rows, blocks, chart_rows, distribution, peers, weekday_rows, hour_cells, counts))
        }
    });
    let (rows, blocks, mut chart_rows, distribution, peers, weekday_rows, hour_cells, ledger) =
        match page_data.await {
            Ok(Ok(data)) => data,
            Ok(Err(error)) => return render::store_error_page(error).await,
            Err(error) => {
                return render::store_error_page(StoreError::Backend(error.to_string())).await
            }
        };
    for row in &mut chart_rows {
        if let Some(day) = row.get("label").and_then(serde_json::Value::as_i64) {
            if let Some(obj) = row.as_object_mut() {
                obj.insert("label".into(), serde_json::Value::String(day_label(day)));
            }
        }
    }

    // Server-rendered fallback line (medians) + distribution chart.
    let mut days: Vec<&amtracker_core::domain::ItemDayRow> = rows.iter().collect();
    days.sort_by_key(|row| row.day);
    let medians: Vec<i64> = days.iter().map(|row| row.median).collect();
    let fallback = sparkline(&medians);

    let mut body = format!(
        "<h2>{title}</h2><p class=\"muted\">target <a href=\"/opportunities?target={}\">{}</a> · {} · {} · {}</p>{note}",
        html_escape(target.as_str()),
        html_escape(target.as_str()),
        tip("identity", "The exact identity tuple the metrics engine keys on: items by id, pets by species + level + quality + breed."),
        html_escape(&id_label),
        render::wowhead_link(&super::target_flavor(&state.config, &target), &item),
    );

    body.push_str("<h2>30-day price history</h2><div class=\"chart-card\">");
    if chart_rows.is_empty() {
        body.push_str(
            "<div class=\"empty\">no day folds in the last 30 days for this identity — \
                       data appears after the tracker sees it in a snapshot</div>",
        );
    } else {
        let _ = write!(
            body,
            "<div id=\"chart\"><div class=\"chart-wrap\">{fallback}</div></div>\
             <script type=\"application/json\" id=\"chart-data\">{}</script>\
             <div class=\"chart-legend\">\
             <span class=\"key\"><span class=\"swatch\" style=\"background:rgba(90,162,255,0.35)\"></span> {}</span>\
             <span class=\"key\"><span class=\"swatch\" style=\"background:#5aa2ff\"></span> {}</span>\
             <span class=\"key\"><span class=\"swatch vwap\"></span> {}</span>\
             </div>",
            json_island(&serde_json::json!({ "days": chart_rows.clone() })),
            tip("typical range", "p05–p95 band: 90% of observed prices fell inside it (the golden engine computes it per day)."),
            tip("median", "Day median of unique auctions, each counted once at its last observed price."),
            tip("vwap", "Volume-weighted average price: Σ(price × qty) ÷ Σqty over the day's auctions.")
        );
    }
    body.push_str("</div>");

    // When to buy: the weekday shape comes from the day folds (any
    // horizon), the intraday shape from the permanent hour fold (its own
    // retention). Buckets are UTC server-side; the browser layer re-buckets
    // into local time from the island's raw (day, hour) pairs.
    let base_path = match &item {
        ItemRef::Item { item_id } => format!("/items/{}/{}", target.as_str(), item_id),
        ItemRef::Pet { species, .. } => {
            format!("/items/{}/pet/{}", target.as_str(), species)
        }
    };
    let mut query_extra = format!("&category={}", category.as_str());
    if let ItemRef::Pet { level, quality, breed, .. } = &item {
        let _ = write!(query_extra, "&level={level}&quality={quality}&breed={breed}");
    }
    let buckets = buy_timing::hour_buckets(&hour_cells);
    let weekdays = buy_timing::weekday_stats(&weekday_rows);
    let verdict = buy_timing::cheapest_window(&weekdays, &buckets);
    let day_medians: std::collections::BTreeMap<i64, i64> =
        rows.iter().map(|row| (row.day, row.median)).collect();
    body.push_str(&when_to_buy_section(
        &weekdays,
        &buckets,
        &day_medians,
        &verdict,
        &weekday_rows,
        when_weeks,
        when_days,
        &base_path,
        &query_extra,
    ));

    // Today's price distribution (server-rendered; no JS required); the
    // buckets arrived with the same store pass as everything else above.
    if !distribution.is_empty() {
        let _ = write!(
            body,
            "<h2>{} today</h2><div class=\"chart-card\">{}</div>",
            tip("price distribution", "Unique auctions folded so far today, bucketed by unit price. Bar height = number of listings at that price; hover a bar for details."),
            distribution_svg(&distribution)
        );
    }

    // Cross-target comparison: the same identity on every other configured
    // target, from cached d7 blocks. Commodities rows are region-global, so
    // same-region spreads there are expected to be ~zero — the note says so.
    if !peers.is_empty() {
        body.push_str(
            "<h2>across targets</h2><div class=\"scroll-x\"><table id=\"peers\"><thead><tr>",
        );
        for (label, tip_text) in [
            ("target", "Another configured market serving this identity."),
            ("median d7", "7-day median unit price on that target."),
            ("floor d7", "7-day p05 (deal floor) on that target."),
            (
                "Δ vs this",
                "How that target's median compares to this one: negative = cheaper there.",
            ),
            ("sale rate 14d", "Sell-through on that target."),
        ] {
            let _ = write!(body, "<th data-sortable>{}</th>", tip(label, tip_text));
        }
        body.push_str("</tr></thead><tbody>");
        // Display-only percentage math in f64 (rendering, not decisions).
        #[allow(clippy::cast_precision_loss)]
        let delta_pct =
            |other: i64, mine: i64| -> f64 { (other - mine) as f64 / mine as f64 * 100.0 };
        let here = blocks.iter().find(|(span, _)| *span == Span::D7).and_then(|(_, b)| b.as_ref());
        for (peer_target, block) in &peers {
            let Some(block) = block else {
                let _ = write!(
                    body,
                    "<tr><td>{}</td><td class=\"muted\" colspan=\"4\">no data in the last 7 days</td></tr>",
                    html_escape(peer_target.as_str())
                );
                continue;
            };
            let delta = match here {
                Some(here) if here.median > 0 => format!(
                    "<span class=\"num\" data-v=\"{:.1}\">{:+.1}%</span>",
                    delta_pct(block.median, here.median),
                    delta_pct(block.median, here.median)
                ),
                _ => "—".to_string(),
            };
            // The peer link keeps this page's market category (a pet's
            // variant query is already present, so the joiner differs).
            let cat_join = if matches!(&item, ItemRef::Pet { .. }) { "&" } else { "?" };
            let _ = write!(
                body,
                "<tr><td><a href=\"/items/{}{}{}category={}\">{}</a></td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td>{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td></tr>",
                html_escape(peer_target.as_str()),
                peer_item_path(&item),
                cat_join,
                category.as_str(),
                html_escape(peer_target.as_str()),
                block.median,
                money(block.median),
                block.p05,
                money(block.p05),
                delta,
                block.sale_rate.map_or(String::new(), |r| format!("{r:.4}")),
                block.sale_rate.map_or("—".to_string(), |r| format!("{:.0}%", r * 100.0)),
            );
        }
        body.push_str(
            "</tbody></table></div><p class=\"muted\">commodity rows are region-global — \
             same-region spreads there are expected to be ~zero; the signal lives in \
             pets and gear (the auctions payload).</p>",
        );
    }

    body.push_str("<h2>metric blocks</h2><div class=\"scroll-x\"><table id=\"blocks\"><thead><tr>");
    for (label, tip_text) in [
        ("span", "Rolling window behind the block: d1 = current UTC day-to-date (thin right after midnight), d7/d14/d30 = full days."),
        ("n", "Unique auctions folded across the window (dedup'd per day, so hourly snapshots do not inflate it)."),
        ("median", "Middle price of the window's samples."),
        ("min", "Cheapest observed unit price."),
        ("p05", "5th percentile — the near-floor band."),
        ("p25", "25th percentile."),
        ("p75", "75th percentile."),
        ("p95", "95th percentile — the near-ceiling band."),
        ("max", "Most expensive observed unit price."),
        ("mad", "Median absolute deviation — how spread prices are around the median (low = stable market)."),
        ("vwap", "Volume-weighted average price: Σ(price × qty) ÷ Σqty over the window."),
        ("qty", "Summed quantity across the window's auctions."),
        ("sale rate", "Estimated sell-through over 14 days: fraction of credit-eligible listings (last seen with ≥2h left) that vanish early enough to count as sold. Listings whose last sighting was a SHORT/MEDIUM band cannot clear the hourly poll cadence and stay out of both numerator and denominator. “—” = no sell-through evidence yet."),
        ("sale rate 180d", "The same estimator over 180 days — the slow, stable demand signal that validates (or discounts) a hot 14-day rate. “—” = the ledger has no 180-day sighting evidence yet."),
        ("units sold", "Estimated units the market absorbed over the span window: credited vanish quantities plus commodity partial fills, booked on the day units left the market. The direct “how fast will it be bought” volume signal. “—” = no sales rows at all."),
        ("days since sale", "Whole days since the ledger last credited a sale (the quiet-stretch clock; TSM's NumExpires analog). “—” = no sale ever credited — a young ledger is not evidence of a stalled market."),
        ("closures", "Listings that closed after that last credited sale — how long the quiet stretch has been running."),
    ] {
        let _ = write!(body, "<th data-sortable>{}</th>", tip(label, tip_text));
    }
    body.push_str("</tr></thead><tbody>");
    for (span, block) in &blocks {
        let Some(block) = block else { continue };
        let _ = write!(
            body,
            "<tr><td>{}</td><td class=\"num\" data-v=\"{}\">{}</td><td class=\"num\" data-v=\"{}\">{}</td>\
             <td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\">{}</td>\
             <td class=\"num\">{}</td><td class=\"num\">{}</td><td class=\"num\" data-v=\"{}\">{}</td>\
             <td class=\"num\">{}</td><td class=\"num\" data-v=\"{}\">{}</td>\
             <td class=\"num\" data-v=\"{}\">{}</td>\
             <td class=\"num\" data-v=\"{}\">{}</td>\
             <td class=\"num\" data-v=\"{}\">{}</td>\
             <td class=\"num\" data-v=\"{}\">{}</td>\
             <td class=\"num\" data-v=\"{}\">{}</td></tr>",
            span.name(),
            block.n, block.n,
            block.median, money(block.median),
            money(block.min),
            money(block.p05),
            money(block.p25),
            money(block.p75),
            money(block.p95),
            money(block.max),
            block.mad, block.mad,
            money(block.vwap),
            block.qty_sum, block.qty_sum,
            block.sale_rate.unwrap_or(-1.0),
            block.sale_rate.map_or_else(|| "—".into(), |rate| format!("{rate:.2}")),
            block.sale_rate_180d.unwrap_or(-1.0),
            block.sale_rate_180d.map_or_else(|| "—".into(), |rate| format!("{rate:.2}")),
            block.qty_sold.unwrap_or(-1),
            block.qty_sold.map_or_else(|| "—".into(), |units| format!("{units}")),
            block.days_since_last_sale.unwrap_or(-1),
            block.days_since_last_sale.map_or_else(|| "—".into(), |days| format!("{days}")),
            block.closures_since_last_sale.unwrap_or(-1),
            block.closures_since_last_sale.map_or_else(|| "—".into(), |closures| format!("{closures}"))
        );
    }
    body.push_str("</tbody></table></div>");

    // The raw ledger behind the sale-rate column: how many listings sold, how
    // many ran out unsold and were relisted.
    match ledger {
        Some(counts) => {
            let _ = write!(
                body,
                "<p class=\"muted\">{}: {} sold · {} expired unsold over the last 14 days{}</p>",
                tip(
                    "14-day ledger",
                    "Credit-eligible closes of the trailing fortnight: sold = vanished before the band's lower bound; expired unsold = ran out past it (relisted). Their ratio is the sale rate above; SHORT/MEDIUM-band vanishes cannot be told apart from expiry at the poll cadence and count in neither."
                ),
                counts.sold,
                counts.expired,
                counts
                    .rate()
                    .map_or_else(String::new, |rate| format!(" — {:.0}% sold", rate * 100.0))
            );
        }
        None => body.push_str(
            "<p class=\"muted\">14-day ledger: no credit-eligible close yet — a listing that has not closed is not evidence of a non-seller.</p>",
        ),
    }

    // Watch action: live in open mode, disabled-until-keyed in protected mode.
    let open = mutations_open(&state.config);
    {
        let watched = tokio::task::spawn_blocking({
            let state = Arc::clone(&state);
            let target = target.clone();
            let item = item.clone();
            move || {
                state
                    .watchlist
                    .list(&target)
                    .map(|entries| entries.iter().any(|entry| entry.item == item))
            }
        });
        match watched.await {
            Ok(Ok(watched)) => {
                let _ = write!(
                    body,
                    "<p style=\"margin-top:1rem\">{}</p>",
                    watch_button(open, watched, &target, &item)
                );
            }
            Ok(Err(error)) => return render::store_error_page(error).await,
            Err(error) => {
                return render::store_error_page(StoreError::Backend(error.to_string())).await
            }
        }
    }

    // `page` escapes its title itself; passing the escaped copy would
    // double-escape ("&" rendering as "&amp;"). `title` stays the
    // single-escaped copy for the body <h2> above. The category tabs ride
    // next to the target switcher; a pet's variant tuple is preserved as
    // hidden fields (a GET form replaces the action's query string).
    let preserve: Vec<(&str, String)> = match &item {
        ItemRef::Item { .. } => Vec::new(),
        ItemRef::Pet { level, quality, breed, .. } => {
            vec![
                ("level", level.to_string()),
                ("quality", quality.to_string()),
                ("breed", breed.to_string()),
            ]
        }
    };
    let preserve_refs: Vec<(&str, &str)> =
        preserve.iter().map(|(key, value)| (*key, value.as_str())).collect();
    let switcher = format!(
        "{}{}",
        target_switcher(&state.config, "/items", &target, &[]),
        render::category_switcher(&base_path, &preserve_refs, category)
    );
    page(&title_raw, "items", &body, Some(switcher))
}

/// Serializes a JSON value for embedding in a `<script type="application/json">`
/// island. `html_escape` is WRONG here: script content is raw text (entities
/// are not decoded, so `&quot;` would break JSON.parse). Only `<` needs
/// neutralizing (script-tag breakout), and JSON's own `\u003c` escape does
/// that while staying valid JSON.
fn json_island(value: &serde_json::Value) -> String {
    value.to_string().replace('<', "\\u003c")
}

/// The when-to-buy weekday range (`w`, weeks). Presets 4/8/12, default 8,
/// clamped to 1..=12 — plain numeric param, links only.
fn weeks_param(params: &HashMap<String, String>) -> u32 {
    params.get("w").and_then(|v| v.parse().ok()).unwrap_or(8).clamp(1, 12)
}

/// The when-to-buy intraday horizon (`d`, days). Presets 1/3/7/14/30,
/// default 3, clamped to 1..=30 — the permanent hour fold keeps every cell
/// for its own retention (`item_hour_retention_days`, default 45), so the
/// 30-day preset works regardless of raw-listing retention.
fn days_param(params: &HashMap<String, String>) -> u32 {
    params.get("d").and_then(|v| v.parse().ok()).unwrap_or(3).clamp(1, 30)
}

/// Preset link row for one when-to-buy parameter: plain links (the whole
/// section works without JS), the active preset marked. `query_extra`
/// carries preserved params (category, pet variant) already encoded; every
/// interpolated piece is a constant or a number.
fn preset_links(
    base: &str,
    param: &str,
    presets: &[(&str, u32)],
    current: u32,
    query_extra: &str,
) -> String {
    let mut out = String::new();
    for (label, value) in presets {
        let active = if *value == current { " class=\"active\"" } else { "" };
        let _ = write!(out, "<a href=\"{base}?{param}={value}{query_extra}\"{active}>{label}</a>");
        out.push(' ');
    }
    out
}

/// Full weekday names by the 0 = Sunday convention.
fn weekday_name(weekday: usize) -> &'static str {
    match weekday {
        0 => "sunday",
        1 => "monday",
        2 => "tuesday",
        3 => "wednesday",
        4 => "thursday",
        5 => "friday",
        _ => "saturday",
    }
}

/// Renders the when-to-buy section: weekday bars and intraday lines (UTC
/// server-SVG fallbacks both), the verdict line, and the `#when-data`
/// island whose raw `(day, hour)` pairs let the browser layer re-bucket
/// everything into the viewer's local timezone.
// Display-only percentage math in f64 (rendering, not decisions); a linear
// builder over the section's natural inputs.
#[allow(clippy::cast_precision_loss, clippy::too_many_arguments)]
fn when_to_buy_section(
    weekdays: &[buy_timing::WeekdayStat],
    buckets: &[buy_timing::HourBucket],
    day_medians: &std::collections::BTreeMap<i64, i64>,
    verdict: &buy_timing::BuyVerdict,
    weekday_rows: &[amtracker_core::domain::ItemDayRow],
    weeks: u32,
    days: u32,
    base_path: &str,
    query_extra: &str,
) -> String {
    let pct = |value: i64, base: i64| -> String {
        if base > 0 {
            format!("{:+.1}%", value as f64 / base as f64 * 100.0 - 100.0)
        } else {
            "—".into()
        }
    };
    let mut verdict_text = String::from("no buy-timing evidence yet");
    if let Some((weekday, median)) = verdict.weekday {
        let _ = write!(
            verdict_text,
            "cheapest weekday: {} ({})",
            weekday_name(weekday),
            pct(median, verdict.week_median)
        );
    }
    if let Some((hour, typical)) = verdict.hour {
        if verdict.weekday.is_some() {
            verdict_text.push_str(" · ");
        }
        let _ = write!(
            verdict_text,
            "cheapest hour: {:02}:00 UTC ({})",
            hour,
            pct(typical, verdict.hour_median)
        );
    }
    let mut body = format!(
        "<h2>{}</h2>\
         <p class=\"muted\">weekday range: {} · hours: {}</p>\
         <p id=\"when-verdict\">{}</p>",
        tip(
            "when to buy",
            "Weekday bars come from the day folds (median per weekday, notch = p05 floor). Hour lines come from the permanent intraday hour fold: typical = median of each hour's cheapest ask, dashed = the hour's outright floor, both as % of that day's median. Times are UTC server-side; with JS the view re-buckets into your local time."
        ),
        preset_links(base_path, "w", &[("4w", 4), ("8w", 8), ("12w", 12)], weeks, query_extra),
        preset_links(base_path, "d", &[("24h", 1), ("3d", 3), ("7d", 7), ("14d", 14), ("30d", 30)], days, query_extra),
        html_escape(&verdict_text),
    );
    body.push_str("<div class=\"chart-card\" id=\"when-weekday\">");
    if weekdays.is_empty() {
        body.push_str(
            "<div class=\"empty\">no fold history yet — weekday bars appear as days accumulate</div>",
        );
    } else {
        let _ = write!(
            body,
            "<p class=\"muted\">median by weekday · notch = p05 floor · last {weeks} weeks</p>{}",
            render::weekday_bars_svg(weekdays)
        );
    }
    body.push_str("</div>");
    body.push_str("<div class=\"chart-card\" id=\"when-intraday\">");
    if buckets.is_empty() {
        let _ = write!(
            body,
            "<div class=\"empty\">no intraday observations for this identity in the last {days} days — \
             cells appear as snapshots accumulate and survive raw-listing pruning</div>"
        );
    } else {
        let _ = write!(
            body,
            "<p class=\"muted\">cheapest ask by hour · % of that day's median · dashed = floor · last {days} days</p>{}",
            render::intraday_svg(buckets, day_medians)
        );
    }
    body.push_str(
        "<p class=\"muted\">hours in UTC — the interactive view shifts to your local time</p></div>",
    );
    // The island mirrors the aggregates with raw (day, hour) pairs so the
    // browser can re-bucket locally without re-deriving anything.
    let mut days_json: Vec<serde_json::Value> = Vec::new();
    let mut by_day: HashMap<i64, Vec<&buy_timing::HourBucket>> = HashMap::new();
    for bucket in buckets {
        by_day.entry(bucket.day).or_default().push(bucket);
    }
    let mut sorted_days: Vec<i64> = by_day.keys().copied().collect();
    sorted_days.sort_unstable();
    for day in sorted_days {
        let Some(day_buckets) = by_day.get(&day) else { continue };
        days_json.push(serde_json::json!({
            "day": day,
            "median": day_medians.get(&day),
            "hours": day_buckets.iter().map(|bucket| serde_json::json!({
                "h": bucket.hour,
                "floor": bucket.floor,
                "typical": bucket.typical,
                "n": bucket.snapshots,
            })).collect::<Vec<_>>(),
        }));
    }
    let island = serde_json::json!({
        // Raw per-day rows: the browser layer re-aggregates per LOCAL
        // weekday, which a server-side weekday aggregate could not be
        // un-shifted into.
        "weekdayDays": weekday_rows.iter().map(|row| serde_json::json!({
            "day": row.day,
            "median": row.median,
            "p05": row.p05,
        })).collect::<Vec<_>>(),
        "weekdays": weekdays.iter().map(|stat| serde_json::json!({
            "weekday": stat.weekday,
            "median": stat.median,
            "p05": stat.p05,
            "days": stat.days,
        })).collect::<Vec<_>>(),
        "days": days_json,
    });
    let _ = write!(
        body,
        "<script type=\"application/json\" id=\"when-data\">{}</script>",
        json_island(&island)
    );
    body
}

// ----------------------------------------------------------- opportunities

/// `<option>` fragment for an inline category select with `current`
/// preselected (the opportunities toolbar; standalone pages use
/// `render::category_switcher`'s full form).
fn category_options(current: Category) -> String {
    let mut out = String::new();
    for category in Category::ALL {
        let selected = if category == current { " selected" } else { "" };
        let _ = write!(
            out,
            "<option value=\"{}\"{selected}>{}</option>",
            category.as_str(),
            category.as_str()
        );
    }
    out
}

/// `GET /opportunities?target=&category=&min_churn=&limit=&sort=&min_discount=`
/// — live deals for one market category (only what the newest snapshot still
/// lists) with filters, sortable columns and per-row watch actions, followed
/// by the deals seen today that are already gone.
#[allow(clippy::too_many_lines)]
pub(crate) async fn opportunities_page(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let target = match target_param(&params, &state.config) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let category = match category_param(&params, Category::Item) {
        Ok(category) => category,
        Err(response) => return *response,
    };
    let min_churn = super::min_churn_param(&params);
    // Bounded like the page's own selector (25..=200): a hand-typed limit
    // must not render the whole market as one table.
    let limit: usize =
        params.get("limit").and_then(|v| v.parse().ok()).map_or(50, |v: usize| v.clamp(1, 500));
    let sort = params
        .get("sort")
        .and_then(|value| amtracker_core::services::opportunity::OpportunitySort::parse(value))
        .unwrap_or(amtracker_core::services::opportunity::OpportunitySort::Score);
    let min_discount_percent = super::min_discount_param(&params);
    let loaded = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        move || {
            let deals =
                state.opportunities.opportunities(&target, category, min_churn, limit, sort)?;
            // Read after the (possibly cold) scan, so the note names the
            // snapshot the rows' prices come from.
            let live = state.opportunities.live_snapshot(&target, category);
            let missed = state.opportunities.missed_deals(
                &target,
                category,
                min_discount_percent / 100.0,
                limit,
            )?;
            Ok::<_, StoreError>((live, deals, missed))
        }
    });
    let (live, data, missed) = match loaded.await {
        Ok(Ok(loaded)) => loaded,
        Ok(Err(error)) => return render::store_error_page(error).await,
        Err(error) => {
            return render::store_error_page(StoreError::Backend(error.to_string())).await
        }
    };
    let watched = watched_keys(&state, &target).await;
    let mut identities: Vec<ItemRef> = data.iter().map(|o| o.item.clone()).collect();
    identities.extend(missed.iter().map(|deal| deal.item.clone()));
    let names =
        resolve_names(&state, &super::target_flavor(&state.config, &target), &identities).await;

    let min_churn_text = format!("{min_churn}");
    let limit_text = format!("{limit}");
    let sort_text = sort.as_str();
    let min_discount_text = format!("{min_discount_percent:.0}");
    let mut sort_options = String::new();
    for (value, tip_key, tip_text) in [
        (
            "score",
            "sort score",
            "Weighted ranking score — the default ordering.",
        ),
        (
            "last_sale",
            "sort stale",
            "Items whose last credited sale is longest ago first; never-sold identities last (a young ledger is not evidence of a stalled market).",
        ),
    ] {
        let selected = if value == sort_text { " selected" } else { "" };
        let _ = write!(
            sort_options,
            "<option value=\"{value}\"{selected}>{} </option>",
            tip(tip_key, tip_text)
        );
    }
    let mut limit_options = String::new();
    for n in [25usize, 50, 100, 200] {
        let selected = if n == limit { " selected" } else { "" };
        let _ = write!(limit_options, "<option value=\"{n}\"{selected}>{n}</option>");
    }
    let switcher = target_switcher(
        &state.config,
        "/opportunities",
        &target,
        &[
            ("category", category.as_str()),
            ("min_churn", &min_churn_text),
            ("limit", limit_text.as_str()),
            ("sort", sort_text),
            ("min_discount", &min_discount_text),
        ],
    );
    let live_note = match live {
        Some(live) => {
            format!(
                "live prices from snapshot #{} ({})",
                live.id,
                html_escape(&human_time(live.fetched_at))
            )
        }
        None => "no snapshot stored for this market yet — live deals appear after the first \
                 fetch"
            .to_string(),
    };

    let mut body = format!(
        "<p class=\"muted\">{} target <code>{}</code> · category <code>{}</code> · {}</p>\
         <form class=\"toolbar\" method=\"get\" action=\"/opportunities\">\
         <input type=\"hidden\" name=\"target\" value=\"{}\">\
         <label for=\"category\">{}</label>\
         <select id=\"category\" name=\"category\" data-autosubmit>{}</select>\
         <label for=\"min-churn\">{} ≥</label>\
         <input type=\"number\" id=\"min-churn\" name=\"min_churn\" value=\"{min_churn}\" min=\"0\" step=\"0.1\" style=\"width:6rem\">\
         <label for=\"limit\">{}</label>\
         <select id=\"limit\" name=\"limit\">{limit_options}</select>\
         <label for=\"sort\">{}</label>\
         <select id=\"sort\" name=\"sort\" data-autosubmit>{sort_options}</select>\
         <label for=\"min-discount\">{} ≥</label>\
         <input type=\"number\" id=\"min-discount\" name=\"min_discount\" value=\"{min_discount_text}\" min=\"0\" max=\"100\" step=\"1\" style=\"width:5rem\">\
         <button class=\"btn btn-sm btn-primary\" type=\"submit\">apply</button>\
         </form>",
        tip("score", "score = discount^w₁ · reliability^w₂ · churn^w₃ · stability^w₄ — a weighted geometric mean (weights from [opportunities] in the config, normalized; only ratios matter). Any component at zero scores zero, so a liquid but undiscounted market cannot outrank a real deal."),
        html_escape(target.as_str()),
        html_escape(category.as_str()),
        live_note,
        html_escape(target.as_str()),
        tip("category", "Which market the ranking covers: items (item AH), commodities (commodity AH) or pets. Each category ranks on its own evidence — an item trading in both AHs appears independently in each."),
        category_options(category),
        tip("min churn", "Only items with at least this many listings churning per day rank — filters out thin, un-tradeable markets."),
        tip("rows", "Maximum number of rows per list."),
        tip("sort", "Row ordering: weighted score (default) or stalest-since-last-sale first."),
        tip("min discount", "Gone-today floor in percent: only listings seen today at least this far under the item's reference value are listed. Every sold listing leaves today's cumulative floor under the live one — a deep gap is what separates a missed deal from ordinary turnover."),
    );

    if data.is_empty() {
        body.push_str(
            "<div class=\"empty\">nothing is listed at a discount right now — live deals need a \
             stored snapshot plus day folds and sell-through evidence (or loosen min churn).</div>",
        );
    } else {
        body.push_str(
            "<h2>live deals</h2><div class=\"scroll-x\"><table id=\"opportunities\"><thead><tr>",
        );
        for (label, tip_text) in [
            ("item", "Item or pet variant the deal row describes — click for its full history."),
            ("score", "Weighted geometric mean of the components below (see the page tip). Sorted descending by default."),
            ("discount", "1 − price now ÷ reference value: how far the cheapest listed price sits under what the item is worth (see value)."),
            ("30d low", "Share of the previous 30 days whose cheapest listing sat ABOVE the live price: 100% = the cheapest it has been all month, 0% = nothing special. Read from the permanent hour fold; — = fewer than 5 days of history."),
            ("price now", "Cheapest unit price listed in the newest snapshot — buyable right now. ≤ vendor marks a price at or under what a vendor pays for the item: it cannot fall further, and reselling to a vendor returns every copper."),
            ("qty", "Units listed at exactly that price: how deep the deal is."),
            ("value", "Reference value: the 14-day sold median (what buyers actually paid) once at least 3 priced units sold — marked * — else the quantity-weighted 7-day listing median (where half the listed quantity trades)."),
            ("reliability", "14-day sell-through: share of credit-eligible listings sold. — = no evidence yet; such items rank at the market's median rate. The tooltip carries the raw counts: sold, and the listings that ran out unsold (relisted)."),
            ("supply", "Days the listed stock takes to clear at the fortnight's sale pace: quantity listed ÷ units sold per day. High = oversupplied (prices sag, a flip sits); low = scarce. — = nothing sold in 14 days (such stock never clears) or no ledger rows."),
            ("churn/day", "Average unique listings per day across the whole 7-day window."),
            ("stability", "Low MAD relative to the 7-day listing median — tight, predictable pricing."),
            ("samples 7d", "Auction-days folded over the last 7 days (listings × days seen) — the evidence behind the value."),
            ("last sale", "Whole days since the ledger last credited a sale — the 'stopped selling' churn signal (TSM's NumExpires). — = no sale ever credited."),
            ("closures", "Listings that closed after that last credited sale — how long the quiet stretch has been running."),
            ("", "Watchlist action (open mode only)."),
        ] {
            let _ = write!(body, "<th data-sortable>{}</th>", tip(label, tip_text));
        }
        body.push_str("</tr></thead><tbody>");
        let open = mutations_open(&state.config);
        for o in &data {
            let reliability =
                o.reliability.map_or_else(|| "—".to_string(), |rate| component_bar("rel", rate));
            let reliability = ledger_tooltip(&reliability, o.sold_count, o.expired_count);
            let value = o.sold_median14.filter(|median| *median > 0).unwrap_or(o.value7);
            let value_cell = sold_marked(o.sold_median14, value);
            let low_rank = percent_or_dash(o.low_rank_30d);
            let supply = supply_cell(o.supply_days, o.sold_count);
            let price_now = vendor_badged(o);
            let _ = write!(
                body,
                "<tr>{}\
                 <td data-v=\"{:.4}\"><strong>{:.3}</strong></td>\
                 <td data-v=\"{:.3}\">{}</td>\
                 <td data-v=\"{}\">{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td data-v=\"{}\">{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td class=\"num\" data-v=\"{:.2}\">{:.1}</td>\
                 <td data-v=\"{:.4}\">{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td>{}</td></tr>",
                item_cell(&target, &o.item, &names, Some(category)),
                o.score,
                o.score,
                o.discount,
                component_bar("disc", o.discount),
                o.low_rank_30d.unwrap_or(-1.0),
                low_rank,
                o.floor_now,
                price_now,
                o.floor_qty,
                o.floor_qty,
                value,
                value_cell,
                o.reliability.unwrap_or(-1.0),
                reliability,
                supply.0,
                supply.1,
                o.churn_per_day,
                o.churn_per_day,
                o.stability,
                component_bar("stab", o.stability),
                o.samples7,
                o.samples7,
                o.days_since_last_sale.unwrap_or(-1),
                o.days_since_last_sale.map_or_else(|| "—".into(), |days| format!("{days}")),
                o.closures_since_last_sale.unwrap_or(-1),
                o.closures_since_last_sale
                    .map_or_else(|| "—".into(), |closures| format!("{closures}")),
                watch_button(open, watched.contains(&item_key(&o.item)), &target, &o.item)
            );
        }
        body.push_str("</tbody></table></div>");
        let _ = write!(
            body,
            "<p><button class=\"btn btn-sm\" data-csv=\"opportunities\">export CSV</button></p>"
        );
    }

    body.push_str("<h2>seen today, already gone</h2>");
    if missed.is_empty() {
        body.push_str(
            "<div class=\"empty\">no listing seen today undercut the live market by the minimum \
             discount — cheap listings that were bought or cancelled land here.</div>",
        );
    } else {
        body.push_str("<div class=\"scroll-x\"><table id=\"missed-deals\"><thead><tr>");
        for (label, tip_text) in [
            ("item", "Item or pet variant the gone listing offered — click for its full history."),
            ("discount", "1 − seen floor ÷ reference value: how far the gone listing sat under what the item is worth (see value)."),
            ("seen floor", "Cheapest price today's day fold holds — the gone listing's unit price. The fold never forgets a listing, so this outlives the listing itself."),
            ("qty", "Units that gone listing offered."),
            ("live floor", "Cheapest listing of the item in the newest snapshot; — = nothing of it is listed."),
            ("value", "Reference value, as on the live rows: the 14-day sold median (*) once at least 3 priced units sold, else the quantity-weighted 7-day listing median."),
            ("reliability", "14-day sell-through; — = no credit-eligible evidence yet. The tooltip carries the sold/expired counts behind it."),
            ("samples 7d", "Auction-days folded over the last 7 days — the evidence behind the value."),
        ] {
            let _ = write!(body, "<th data-sortable>{}</th>", tip(label, tip_text));
        }
        body.push_str("</tr></thead><tbody>");
        for deal in &missed {
            let reliability =
                deal.reliability.map_or_else(|| "—".to_string(), |rate| format!("{rate:.2}"));
            let reliability = ledger_tooltip(&reliability, deal.sold_count, deal.expired_count);
            let live_floor = deal.live_floor.map_or_else(|| "—".to_string(), money);
            let value = deal.sold_median14.filter(|median| *median > 0).unwrap_or(deal.value7);
            let value_cell = sold_marked(deal.sold_median14, value);
            let _ = write!(
                body,
                "<tr>{}<td data-v=\"{:.3}\">{}</td><td class=\"num\" data-v=\"{}\">{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td><td class=\"num\" data-v=\"{}\">{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td><td data-v=\"{}\">{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td></tr>",
                item_cell(&target, &deal.item, &names, Some(category)),
                deal.discount,
                component_bar("disc", deal.discount),
                deal.seen_floor,
                money(deal.seen_floor),
                deal.seen_floor_qty,
                deal.seen_floor_qty,
                deal.live_floor.unwrap_or(-1),
                live_floor,
                value,
                value_cell,
                deal.reliability.unwrap_or(-1.0),
                reliability,
                deal.samples7,
                deal.samples7
            );
        }
        body.push_str("</tbody></table></div>");
    }
    page("opportunities", "opportunities", &body, Some(switcher))
}

// -------------------------------------------------------------------- crafts

/// A fractional copper amount rounded to whole copper for display.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn money_rounded(copper: f64) -> String {
    money(copper.round() as i64)
}

/// A reference value for a table cell: the sold median carries a `*` when it
/// is what the row's discount was measured against (the column tooltips
/// explain the mark).
fn sold_marked(sold_median: Option<i64>, value: i64) -> String {
    if sold_median.is_some_and(|median| median > 0) {
        format!("{}*", money(value))
    } else {
        money(value)
    }
}

/// A 0..1 fraction as a whole percent, or the em dash for `None`.
fn percent_or_dash(fraction: Option<f64>) -> String {
    fraction.map_or_else(|| "—".into(), |fraction| format!("{:.0}%", fraction * 100.0))
}

/// The sold/expired counts behind a rate ride in the cell's tooltip: how
/// many listings sold, how many ran out unsold (relisted) over the window.
fn ledger_tooltip(inner: &str, sold: Option<i64>, expired: Option<i64>) -> String {
    match (sold, expired) {
        (Some(sold), Some(expired)) => {
            let text = if sold + expired > 0 {
                format!("{sold} sold · {expired} expired unsold over 14 days — the counts behind the rate")
            } else {
                "ledger rows exist but no credit-eligible close in 14 days".to_string()
            };
            format!(
                "<span class=\"tip\" tabindex=\"0\" data-tip=\"{}\">{inner}</span>",
                html_escape(&text)
            )
        }
        _ => inner.to_string(),
    }
}

/// Days of supply as a sortable `(data-v, text)` pair: whole days over ten,
/// one decimal under; `∞` (sorting last) when the ledger shows a fortnight
/// without a sale; the em dash without ledger rows.
fn supply_cell(supply_days: Option<f64>, sold_count: Option<i64>) -> (String, String) {
    match (supply_days, sold_count) {
        (Some(days), _) => {
            let text = if days >= 10.0 { format!("{days:.0}d") } else { format!("{days:.1}d") };
            (format!("{days:.2}"), text)
        }
        (None, Some(0)) => ("1000000000".to_string(), "∞".to_string()),
        (None, _) => ("-1".to_string(), "—".to_string()),
    }
}

/// The live price cell, carrying the at-vendor badge when the floor sits at
/// or under the vendor sell price (the tooltip names the price).
fn vendor_badged(o: &amtracker_core::services::opportunity::Opportunity) -> String {
    let price = money(o.floor_now);
    if o.at_vendor_floor() {
        let vendor = money(o.vendor_price.unwrap_or(0));
        format!(
            "{price} <span class=\"tip\" tabindex=\"0\" data-tip=\"{}\"><span class=\"badge ok\">≤ vendor</span></span>",
            html_escape(&format!("Vendors for {vendor}: the price cannot fall further, and a vendor buys it back for at least this much"))
        )
    } else {
        price
    }
}

/// carrying each reagent's 7-day value.
fn reagents_cell(
    reagents: &[amtracker_core::services::craft::ReagentCost],
    names: &render::ItemNames,
) -> String {
    let name = |item: &ItemRef| match item {
        ItemRef::Item { item_id } => {
            names.items.get(item_id).cloned().unwrap_or_else(|| render::item_label(item))
        }
        ItemRef::Pet { .. } => render::item_label(item),
    };
    let mut summary = String::new();
    let mut detail = String::new();
    for (index, reagent) in reagents.iter().enumerate() {
        if index > 0 {
            summary.push_str(" · ");
            detail.push_str("; ");
        }
        let value = match (reagent.unit_value, reagent.craft_cost) {
            (0, _) => "no price".to_string(),
            (value, Some(cost)) if value == cost => format!("crafted at {} each", money(cost)),
            (value, Some(cost)) => {
                format!("{} each (crafts for {})", money(value), money(cost))
            }
            (value, None) => format!("{} each", money(value)),
        };
        let _ = write!(summary, "{} ×{}", name(&reagent.item), reagent.qty);
        let _ = write!(detail, "{} ×{} at {value}", name(&reagent.item), reagent.qty);
    }
    tip(&summary, &detail)
}

/// The human reason a craft did not rank (raw text; callers escape it).
fn craft_issue_text(
    issue: &amtracker_core::services::craft::CraftIssue,
    min_sale_rate: f64,
    names: &render::ItemNames,
) -> String {
    use amtracker_core::services::craft::CraftIssue;

    let name = |item: &ItemRef| match item {
        ItemRef::Item { item_id } => {
            names.items.get(item_id).cloned().unwrap_or_else(|| render::item_label(item))
        }
        ItemRef::Pet { .. } => render::item_label(item),
    };
    match issue {
        CraftIssue::ReagentWithoutPrice(item) => {
            format!("reagent without a 7-day price: {}", name(item))
        }
        CraftIssue::OutputWithoutPrice => "the crafted item has no 7-day price".to_string(),
        CraftIssue::NoSaleEvidence => "no sale evidence for the output yet".to_string(),
        CraftIssue::SlowSeller(rate) => format!(
            "sells too slowly: {:.0}% over 14 days (floor {:.0}%)",
            rate * 100.0,
            min_sale_rate * 100.0
        ),
        CraftIssue::NotProfitable => "reagents cost as much as the output nets".to_string(),
    }
}

/// `GET /crafts?target=` — the manual recipe book evaluated against one
/// target: which crafts are worth running (the reagents' market cost against
/// the output's value, scaled by how reliably it sells) and, separately, why
/// the others are not.
#[allow(clippy::too_many_lines)]
pub(crate) async fn crafts_page(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let target = match target_param(&params, &state.config) {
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
    let report = match report.await {
        Ok(Ok(report)) => report,
        Ok(Err(error)) => return render::store_error_page(error).await,
        Err(error) => {
            return render::store_error_page(StoreError::Backend(error.to_string())).await
        }
    };
    let switcher = target_switcher(&state.config, "/crafts", &target, &[]);
    let recipes_file = state.crafts.recipes_file().map(str::to_string);
    let recipe_count = state.crafts.recipe_count();
    let provenance = match recipes_file.as_deref() {
        Some(file) => format!(
            "recipes from <code>{}</code> ({} loaded — edit the file and reload this page to apply)",
            html_escape(file),
            recipe_count
        ),
        None => "no recipe file configured".to_string(),
    };
    let mut body = format!(
        "<p class=\"muted\">{} target <code>{}</code> · {} · {}</p>",
        tip(
            "crafts",
            "Every manual recipe priced on this target: the reagents and the output at their reference values (the 14-day sold median once at least 3 priced units sold, else the quantity-weighted 7-day listing median), less the house cut, scaled by how reliably the item sells. A reagent the book itself crafts is sourced at the cheaper of its market price and its craft cost, recursing through the book."
        ),
        html_escape(target.as_str()),
        provenance,
        tip(
            "assumptions",
            &format!(
                "The output is assumed to sell at its 7-day quantity-weighted value; house cut {:.0}%; \
                 outputs below a {:.0}% 14-day sale rate are not ranked. Prices come from the scans \
                 the scheduler refreshes every few minutes.",
                report.cut * 100.0,
                report.min_sale_rate * 100.0
            ),
        ),
    );
    if let Some(error) = state.crafts.reload_error() {
        let _ = write!(
            body,
            "<p class=\"muted\">{} <strong>recipe file not reloaded</strong> — the previous {} recipes stay live. {}</p>",
            tip("reload refused", "The recipe file changed but failed to load; the last book that loaded is still in use. Fix the file and reload this page."),
            recipe_count,
            html_escape(&error)
        );
    }

    if recipe_count == 0 {
        body.push_str(
            "<div class=\"empty\">no recipes configured — point [crafts].recipes at a recipe file \
             (see recipes.example.toml in the repository) and restart.</div>",
        );
        return page("crafts", "crafts", &body, Some(switcher));
    }

    let mut identities: Vec<ItemRef> = Vec::new();
    for row in report.ranked.iter().chain(report.unranked.iter()) {
        identities.push(row.recipe.item.clone());
        identities.extend(row.reagents.iter().map(|reagent| reagent.item.clone()));
    }
    let names =
        resolve_names(&state, &super::target_flavor(&state.config, &target), &identities).await;

    if report.ranked.is_empty() {
        body.push_str(
            "<h2>efficient crafts</h2><div class=\"empty\">no craft clears the bar right now — \
             the rest of the book is listed below with the reason.</div>",
        );
    } else {
        body.push_str(
            "<h2>efficient crafts</h2><div class=\"scroll-x\"><table id=\"crafts\"><thead><tr>",
        );
        for (label, tip_text) in [
            ("item", "The crafted item — click for its full history."),
            ("makes", "Units one make yields."),
            ("value", "The output's reference price: the 14-day sold median (what buyers paid) once at least 3 priced units sold — marked * — else its quantity-weighted 7-day listing median. What the craft is assumed to fetch per unit."),
            ("sale rate", "14-day sell-through of the output: the share of credit-eligible listings sold. — = no evidence."),
            ("sold/day", "Units the market absorbed per day over the last 14 days."),
            ("cost 7d", "The reagents at their cheapest sourcing, per make: each at the lower of its 7-day value and its own craft cost (when the book crafts it)."),
            ("cost now", "The reagents at the newest snapshot's cheapest listings, per make; — unless every reagent is listed right now."),
            ("profit", "Value × makes − house cut − cost 7d: what one make nets if the output sells."),
            ("expected", "Profit × sale rate: what one make is worth given the risk the output does not sell. Sorted descending by default."),
            ("ROI", "Profit ÷ cost 7d."),
            ("reagents", "What one make consumes; the tooltip carries each reagent's sourcing — its 7-day value, and its craft cost when crafting it is the cheaper route."),
        ] {
            let _ = write!(body, "<th data-sortable>{}</th>", tip(label, tip_text));
        }
        body.push_str("</tr></thead><tbody>");
        let money_or_dash = |copper: Option<i64>| copper.map_or_else(|| "—".to_string(), money);
        let percent = |rate: Option<f64>| {
            rate.map_or_else(|| "—".to_string(), |rate| format!("{:.0}%", rate * 100.0))
        };
        for row in &report.ranked {
            let output = row.output.as_ref();
            let sold_per_day = output.and_then(|output| output.units_sold_per_day);
            let sale_rate = output.and_then(|output| output.sale_rate);
            let _ = write!(
                body,
                "<tr>{}<td class=\"num\" data-v=\"{}\">{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td data-v=\"{}\">{}</td><td data-v=\"{:.3}\">{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td><td class=\"num\" data-v=\"{}\">{}</td>\
                 <td data-v=\"{:.3}\">{}</td><td class=\"num\" data-v=\"{:.3}\">{:.0}%</td><td>{}</td></tr>",
                item_cell(&target, &row.recipe.item, &names, output.map(|output| output.category)),
                row.recipe.makes,
                row.recipe.makes,
                output.map_or(-1, |output| output.unit_value),
                output.map_or_else(|| "—".to_string(), |output| sold_marked(output.sold_median14, output.unit_value)),
                sale_rate.unwrap_or(-1.0),
                percent(sale_rate),
                sold_per_day.unwrap_or(-1.0),
                sold_per_day.map_or_else(|| "—".to_string(), |units| format!("{units:.1}")),
                row.cost.unwrap_or(-1),
                money_or_dash(row.cost),
                row.cost_now.unwrap_or(-1),
                money_or_dash(row.cost_now),
                row.profit.unwrap_or(0),
                money_or_dash(row.profit),
                row.expected.unwrap_or(0.0),
                row.expected.map_or_else(|| "—".to_string(), money_rounded),
                row.roi.unwrap_or(0.0),
                row.roi.unwrap_or(0.0) * 100.0,
                reagents_cell(&row.reagents, &names),
            );
        }
        body.push_str("</tbody></table></div>");
        let _ = write!(
            body,
            "<p><button class=\"btn btn-sm\" data-csv=\"crafts\">export CSV</button></p>"
        );
    }

    body.push_str("<h2>not ranked</h2>");
    if report.unranked.is_empty() {
        body.push_str("<div class=\"empty\">every recipe ranks.</div>");
    } else {
        body.push_str("<div class=\"scroll-x\"><table id=\"crafts-unranked\"><thead><tr>");
        for (label, tip_text) in [
            ("item", "The crafted item — click for its full history."),
            ("why", "The first reason the recipe did not rank, in order of severity."),
            (
                "value",
                "The output's reference price (14-day sold median once enough priced units sold, else its quantity-weighted 7-day listing median), when it has one.",
            ),
            ("sale rate", "14-day sell-through of the output. — = no evidence."),
            (
                "cost 7d",
                "The reagents at their cheapest sourcing (7-day value or craft cost), per make, when every reagent has a price.",
            ),
            ("reagents", "What one make consumes; the tooltip carries each reagent's sourcing."),
        ] {
            let _ = write!(body, "<th data-sortable>{}</th>", tip(label, tip_text));
        }
        body.push_str("</tr></thead><tbody>");
        for row in &report.unranked {
            let issue = row.issue.as_ref().map_or_else(String::new, |issue| {
                craft_issue_text(issue, report.min_sale_rate, &names)
            });
            let sale_rate = row.output.as_ref().and_then(|output| output.sale_rate);
            let _ = write!(
                body,
                "<tr>{}<td>{}</td><td class=\"num\" data-v=\"{}\">{}</td>\
                 <td data-v=\"{}\">{}</td><td class=\"num\" data-v=\"{}\">{}</td><td>{}</td></tr>",
                item_cell(
                    &target,
                    &row.recipe.item,
                    &names,
                    row.output.as_ref().map(|output| output.category)
                ),
                html_escape(&issue),
                row.output.as_ref().map_or(-1, |output| output.unit_value),
                row.output
                    .as_ref()
                    .map_or_else(|| "—".to_string(), |output| money(output.unit_value)),
                sale_rate.unwrap_or(-1.0),
                sale_rate.map_or_else(|| "—".to_string(), |rate| format!("{:.0}%", rate * 100.0)),
                row.cost.unwrap_or(-1),
                row.cost.map_or_else(|| "—".to_string(), money),
                reagents_cell(&row.reagents, &names),
            );
        }
        body.push_str("</tbody></table></div>");
    }
    page("crafts", "crafts", &body, Some(switcher))
}

// ---------------------------------------------------------------- overview

/// One movers table (rising / falling / most active) with honest 30-day
/// sparklines from the pre-fetched per-item series.
fn mover_table(
    rows: &[amtracker_core::services::opportunity::MoverRow],
    target: &TargetId,
    series: &HashMap<String, Vec<i64>>,
    names: &render::ItemNames,
    table_id: &str,
    category: Category,
) -> String {
    // Display-only conversion: the f64 median feeds the i64 `money` +
    // sparkline helpers (the original rendering did the same cast).
    #[allow(clippy::cast_possible_truncation)]
    fn body_rows(
        rows: &[amtracker_core::services::opportunity::MoverRow],
        target: &TargetId,
        series: &HashMap<String, Vec<i64>>,
        names: &render::ItemNames,
        category: Category,
    ) -> String {
        let mut out = String::new();
        for m in rows {
            let trend =
                series.get(&item_key(&m.item)).map(|values| sparkline(values)).unwrap_or_default();
            let change_class = if m.change >= 0.0 { "up" } else { "down" };
            let _ = write!(
                out,
                "<tr>{}<td class=\"num\" data-v=\"{}\">{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td class=\"{change_class}\" data-v=\"{:.4}\">{:+.1}%</td>\
                 <td class=\"num\" data-v=\"{:.2}\">{:.1}</td><td>{trend}</td></tr>",
                item_cell(target, &m.item, names, Some(category)),
                m.median_now,
                money(m.median_now),
                m.median_prev,
                money(m.median_prev as i64),
                m.change,
                m.change,
                m.churn_per_day,
                m.churn_per_day
            );
        }
        out
    }
    let mut out = format!(
        "<div class=\"scroll-x\"><table id=\"{table_id}\"><thead><tr>\
         <th data-sortable>{}</th><th data-sortable>{}</th><th data-sortable>{}</th><th data-sortable>{}</th><th data-sortable>{}</th><th data-sortable>{}</th></tr></thead><tbody>",
        tip("item", "Click through for the full 30-day history."),
        tip("median now", "Today's folded median."),
        tip("median 7d", "Median over the previous 7-day window."),
        tip("change", "Relative movement between the two medians."),
        tip("churn/day", "Average unique listings per day."),
        tip("30d", "Actual 30-day median series (real data, not a two-point sketch).")
    );
    out.push_str(&body_rows(rows, target, series, names, category));
    out.push_str("</tbody></table></div>");
    out
}

/// `GET /overview?target=&category=` — rising / falling / most-active movers
/// for one market category, with honest 30-day sparklines.
pub(crate) async fn overview_page(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let target = match target_param(&params, &state.config) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let category = match category_param(&params, Category::Item) {
        Ok(category) => category,
        Err(response) => return *response,
    };
    let data = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        move || state.opportunities.overview(&target, category, 15)
    });
    let data = match data.await {
        Ok(Ok(data)) => data,
        Ok(Err(error)) => return render::store_error_page(error).await,
        Err(error) => {
            return render::store_error_page(StoreError::Backend(error.to_string())).await
        }
    };

    // Honest sparklines: one item-scoped 30-day query per distinct mover.
    let mut refs: Vec<ItemRef> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for mover in data.movers_up.iter().chain(&data.movers_down).chain(&data.most_active) {
        let key = item_key(&mover.item);
        if seen.insert(key) {
            refs.push(mover.item.clone());
        }
    }
    let series = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        let refs = refs.clone();
        move || -> Result<HashMap<String, Vec<i64>>, StoreError> {
            let since = utc_day(state.clock.now()) - 29;
            let mut out = HashMap::new();
            for item in &refs {
                let mut rows =
                    state.history.item_day_rows_for_item(&target, item, since, category)?;
                rows.sort_by_key(|row| row.day);
                out.insert(item_key(item), rows.iter().map(|row| row.median).collect());
            }
            Ok(out)
        }
    });
    let series: HashMap<String, Vec<i64>> = match series.await {
        Ok(Ok(series)) => series,
        Ok(Err(error)) => return render::store_error_page(error).await,
        Err(error) => {
            return render::store_error_page(StoreError::Backend(error.to_string())).await
        }
    };
    let names = resolve_names(&state, &super::target_flavor(&state.config, &target), &refs).await;

    let switcher = format!(
        "{}{}",
        target_switcher(&state.config, "/overview", &target, &[("category", category.as_str())]),
        render::category_switcher("/overview", &[("target", target.as_str())], category)
    );

    let mut body = String::new();
    body.push_str("<h2>rising</h2>");
    if data.movers_up.is_empty() {
        body.push_str("<div class=\"empty\">no rising movers yet</div>");
    } else {
        body.push_str(&mover_table(&data.movers_up, &target, &series, &names, "rising", category));
    }
    body.push_str("<h2>falling</h2>");
    if data.movers_down.is_empty() {
        body.push_str("<div class=\"empty\">no falling movers yet</div>");
    } else {
        body.push_str(&mover_table(
            &data.movers_down,
            &target,
            &series,
            &names,
            "falling",
            category,
        ));
    }
    body.push_str("<h2>most active</h2>");
    if data.most_active.is_empty() {
        body.push_str("<div class=\"empty\">no churn data yet</div>");
    } else {
        body.push_str(&mover_table(
            &data.most_active,
            &target,
            &series,
            &names,
            "active",
            category,
        ));
    }
    page("market overview", "overview", &body, Some(switcher))
}

// --------------------------------------------------------------- watchlist

/// Column index of the watchlist table's `now (d1)` header — the order the
/// page opens in (see `watchlist_page`).
const WATCHLIST_NOW_COLUMN: usize = 1;

/// `GET /watchlist?target=&category=` — the curated list, joined to one
/// market category's numbers. It opens dearest first by the current day's
/// median; header clicks re-sort client-side.
pub(crate) async fn watchlist_page(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let target = match target_param(&params, &state.config) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let category = match category_param(&params, Category::Item) {
        Ok(category) => category,
        Err(response) => return *response,
    };
    let report = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        move || state.watchlist_report.report(&target, category, &[Span::D1, Span::D7], 14, 30)
    });
    let mut report = match report.await {
        Ok(Ok(report)) => report,
        Ok(Err(error)) => return render::store_error_page(error).await,
        Err(error) => {
            return render::store_error_page(StoreError::Backend(error.to_string())).await
        }
    };
    // The page opens dearest first by the current day's median — the column
    // a trader scans first. The sort is stable, so rows without a d1 block
    // (thin right after midnight, a category the item has no data in) keep
    // their watchlist order at the end. Header clicks re-sort client-side
    // (app.js); the `aria-sort` state on the header keeps that toggle in
    // phase and draws the arrow.
    report.sort_by(|a, b| match (d1_median(a), d1_median(b)) {
        (Some(a), Some(b)) => b.cmp(&a),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });
    let names = resolve_names(
        &state,
        &super::target_flavor(&state.config, &target),
        &report.iter().map(|row| row.entry.item.clone()).collect::<Vec<_>>(),
    )
    .await;
    let switcher = format!(
        "{}{}",
        target_switcher(&state.config, "/watchlist", &target, &[("category", category.as_str())]),
        render::category_switcher("/watchlist", &[("target", target.as_str())], category)
    );
    let open = mutations_open(&state.config);

    let mut body = format!(
        "<p class=\"muted\">{} <code>{}</code></p>",
        tip(
            "watchlist",
            "Your curated list for this target, dearest first by today's median — click any column header to re-sort."
        ),
        html_escape(target.as_str())
    );
    if report.is_empty() {
        let _ = write!(
            body,
            "<div class=\"empty\">nothing watched on this target yet — use the watch buttons on \
             {} or {} {}</div>",
            html_escape("item pages"),
            html_escape("the"),
            tip(
                "opportunities ranking",
                "Each ranked row carries a watch action when the mutating API is open."
            )
        );
    } else {
        // Display-only percentage math in f64 (rendering, not decisions).
        #[allow(clippy::cast_precision_loss)]
        let delta_pct =
            |now: i64, baseline: i64| -> f64 { (now - baseline) as f64 / baseline as f64 * 100.0 };
        body.push_str("<div class=\"scroll-x\"><table id=\"watchlist\"><thead><tr>");
        for (column, (label, tip_text)) in [
            ("item", "Watched item or pet variant."),
            (
                "now (d1)",
                "Median unit price of the current UTC day-to-date — thin right after midnight. The \
                 table opens sorted by this column, dearest first.",
            ),
            (
                "median d7",
                "Median unit price over the trailing 7 days: what this item normally sells for.",
            ),
            (
                "floor d7",
                "5th-percentile price over the trailing 7 days — the deal floor. Listings near \
                 it are cheap relative to the week, not necessarily rare.",
            ),
            (
                "Δ vs d7",
                "How today's median compares to the 7-day median: negative means trading below \
                 its weekly norm.",
            ),
            (
                "sale rate 14d",
                "Share of this item's listings credited as sold within the last 14 days.",
            ),
            (
                "last sale",
                "Whole days since the ledger last credited a sale — the 'stopped selling' churn signal (TSM's NumExpires). — = no sale ever credited.",
            ),
            ("trend 30d", "Daily medians over the last 30 days."),
            ("note", "Your free-form note."),
            ("added", "When the entry was added (UTC)."),
            ("", "Removal action (open mode only)."),
        ]
        .into_iter()
        .enumerate()
        {
            let state = if column == WATCHLIST_NOW_COLUMN {
                " aria-sort=\"descending\""
            } else {
                ""
            };
            let _ = write!(body, "<th data-sortable{state}>{}</th>", tip(label, tip_text));
        }
        body.push_str("</tr></thead><tbody>");
        for row in &report {
            let now = d1_median(row);
            let week = row.blocks.get(1).and_then(|block| block.as_ref());
            let delta = match (now, week) {
                (Some(now), Some(week)) if week.median > 0 => {
                    format!(
                        "<span class=\"num\" data-v=\"{:.1}\">{:+.1}%</span>",
                        delta_pct(now, week.median),
                        delta_pct(now, week.median)
                    )
                }
                _ => "—".to_string(),
            };
            let mut days: Vec<&amtracker_core::domain::ItemDayRow> = row.trend.iter().collect();
            days.sort_unstable_by_key(|day| day.day);
            let medians: Vec<i64> = days.iter().map(|day| day.median).collect();
            let _ = write!(
                body,
                "<tr>{}\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td>{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td>{}</td>\
                 <td class=\"muted\">{}</td>\
                 <td title=\"{}\">{}</td><td>{}</td></tr>",
                item_cell(&target, &row.entry.item, &names, Some(category)),
                now.map_or(String::new(), |v| v.to_string()),
                now.map_or("—".to_string(), money),
                week.map_or(String::new(), |w| w.median.to_string()),
                week.map_or("—".to_string(), |w| money(w.median)),
                week.map_or(String::new(), |w| w.p05.to_string()),
                week.map_or("—".to_string(), |w| money(w.p05)),
                delta,
                row.sale_rate.map_or(String::new(), |r| format!("{r:.2}")),
                row.sale_rate.map_or("—".to_string(), |r| format!("{:.0}%", r * 100.0)),
                row.days_since_last_sale.unwrap_or(-1),
                row.days_since_last_sale.map_or(String::new(), |days| days.to_string()),
                sparkline(&medians),
                html_escape(row.entry.note.as_deref().unwrap_or("")),
                html_escape(&human_time(row.entry.added_at)),
                html_escape(&human_time(row.entry.added_at)),
                watch_button(open, true, &target, &row.entry.item)
            );
        }
        body.push_str("</tbody></table></div>");
    }
    if !open {
        body.push_str(
            "<p class=\"muted\">this instance requires an API token, so watchlist edits stay \
             API-only: POST/DELETE /api/watchlist with the bearer token</p>",
        );
    }
    page("watchlist", "watchlist", &body, Some(switcher))
}

/// The d1 median behind the watchlist's `now (d1)` column: the first block
/// (`report` runs with `[Span::D1, Span::D7]`), `None` when the day has no
/// data yet.
fn d1_median(
    row: &amtracker_core::services::watchlist_report::WatchlistReportEntry,
) -> Option<i64> {
    row.blocks.first().and_then(|block| block.as_ref()).map(|block| block.median)
}

// ---------------------------------------------------------------- priorities

/// `GET /priorities?target=&category=` — the watchlist ranked for selling:
/// score = 50% liquidity + 30% momentum + 20% recency, all from the same
/// cached metric blocks the watchlist page shows. The dashboard companion
/// to the watchlist management table — "what do I sell first".
pub(crate) async fn priorities_page(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let target = match target_param(&params, &state.config) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let category = match category_param(&params, Category::Item) {
        Ok(category) => category,
        Err(response) => return *response,
    };
    let ranked = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        move || state.sell_priority.ranked(&target, category)
    });
    let ranked = match ranked.await {
        Ok(Ok(ranked)) => ranked,
        Ok(Err(error)) => return render::store_error_page(error).await,
        Err(error) => {
            return render::store_error_page(StoreError::Backend(error.to_string())).await
        }
    };
    let names = resolve_names(
        &state,
        &super::target_flavor(&state.config, &target),
        &ranked.iter().map(|row| row.entry.item.clone()).collect::<Vec<_>>(),
    )
    .await;
    let switcher = format!(
        "{}{}",
        target_switcher(&state.config, "/priorities", &target, &[("category", category.as_str())]),
        render::category_switcher("/priorities", &[("target", target.as_str())], category)
    );

    let score_tip = "50% liquidity (14d sale rate) + 30% momentum (today vs the 7-day median, \
                     negatives count 0) + 20% recency (1/(1+days since last sale))";
    let mut body = format!(
        "<p class=\"muted\">{} <code>{}</code> — {}</p>",
        tip("sell priorities", "Your watchlist ranked for selling."),
        html_escape(target.as_str()),
        tip("score", score_tip)
    );
    if ranked.is_empty() {
        let _ = write!(
            body,
            "<div class=\"empty\">nothing watched on this target yet — rank your favourites \
             from the {} first</div>",
            html_escape("watchlist")
        );
    } else {
        body.push_str("<div class=\"scroll-x\"><table id=\"priorities\"><thead><tr>");
        for (label, tip_text) in [
            ("#", "Rank: best sell first (score descending)."),
            ("item", "Watched item or pet variant."),
            (
                "score",
                "Sell priority 0–100: liquidity + momentum + recency (components in the tooltip; \
                 a ~ marks a thin-data rank).",
            ),
            (
                "now (d1)",
                "Median unit price of the current UTC day-to-date — thin right after midnight.",
            ),
            (
                "median d7",
                "Median unit price over the trailing 7 days: what this item normally sells for.",
            ),
            (
                "Δ vs d7",
                "How today's median compares to the 7-day median: positive means trading above \
                 its weekly norm — sell now.",
            ),
            (
                "sale rate 14d",
                "Share of this item's listings credited as sold within the last 14 days.",
            ),
            (
                "last sale",
                "Whole days since the ledger last credited a sale — the 'stopped selling' churn \
                 signal. — = no sale ever credited.",
            ),
            ("trend 30d", "Daily medians over the last 30 days."),
            ("note", "Your free-form note."),
        ] {
            let _ = write!(body, "<th data-sortable>{}</th>", tip(label, tip_text));
        }
        body.push_str("</tr></thead><tbody>");
        for (rank, row) in ranked.iter().enumerate() {
            let week = row.week.as_ref();
            let delta = match (row.now, week) {
                (Some(now), Some(week)) if week.median > 0 => {
                    #[allow(clippy::cast_precision_loss)]
                    let pct = (now - week.median) as f64 / week.median as f64 * 100.0;
                    format!("<span class=\"num\" data-v=\"{pct:.1}\">{pct:+.1}%</span>")
                }
                _ => "—".to_string(),
            };
            let score = match row.score {
                Some(score) => {
                    let thin = if row.thin_data { " <span class=\"muted\">~</span>" } else { "" };
                    let PriorityScore { value, liquidity, momentum, recency } = score;
                    format!(
                        "<span class=\"num\" data-v=\"{value:.1}\" data-tip=\"liquidity {liquidity:.2} · momentum {momentum:+.2} · recency {recency:.2}\">{value:.0}</span>{thin}"
                    )
                }
                None => "—".to_string(),
            };
            let days = row.week.as_ref().and_then(|block| block.days_since_last_sale);
            let _ = write!(
                body,
                "<td class=\"num\" data-v=\"{}\">{}</td>{}{}\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td>{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td>\
                 <td>{}</td>\
                 <td class=\"muted\">{}</td>",
                rank + 1,
                rank + 1,
                render::item_cell(&target, &row.entry.item, &names, Some(category)),
                score,
                row.now.map_or(String::new(), |v| v.to_string()),
                row.now.map_or("—".to_string(), money),
                week.map_or(String::new(), |w| w.median.to_string()),
                week.map_or("—".to_string(), |w| money(w.median)),
                delta,
                week.and_then(|w| w.sale_rate).map_or(String::new(), |rate| format!("{rate:.2}")),
                week.and_then(|w| w.sale_rate)
                    .map_or("—".to_string(), |rate| format!("{:.0}%", rate * 100.0)),
                days.map_or("—".to_string(), |d| d.to_string()),
                html_escape(row.entry.note.as_deref().unwrap_or("")),
            );
            let medians: Vec<i64> = {
                let mut days: Vec<&amtracker_core::domain::ItemDayRow> = row.trend.iter().collect();
                days.sort_unstable_by_key(|day| day.day);
                days.iter().map(|day| day.median).collect()
            };
            let _ = write!(body, "<td>{}</td></tr>", sparkline(&medians));
        }
        body.push_str("</tbody></table></div>");
        let _ = write!(
            body,
            "<p class=\"muted\">{} · {}</p>",
            tip("~", "Thin data: fewer than 30 auctions in a window — treat the rank as a guess."),
            tip(
                "component tooltips",
                "Hover the score to see the liquidity/momentum/recency split behind it."
            )
        );
    }
    page("sell priorities", "priorities", &body, Some(switcher))
}

// ------------------------------------------------------------------- compare

/// `GET /compare?category=` — the union of all targets' watchlists as a
/// matrix: one row per identity, one cell per target (now + Δ vs week),
/// best-paying market highlighted per row. "Sell here or there?" in one
/// view — the forever faction houses participate like any other target.
pub(crate) async fn compare_page(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let category = match category_param(&params, Category::Item) {
        Ok(category) => category,
        Err(response) => return *response,
    };
    let targets: Vec<TargetId> =
        state.config.targets.iter().map(|target| target.id.clone()).collect();
    if targets.is_empty() {
        return page(
            "compare markets",
            "compare",
            "<div class=\"empty\">no targets configured</div>",
            None,
        );
    }
    let report = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let targets = targets.clone();
        move || state.sell_priority.compare(&targets, category)
    });
    let report = match report.await {
        Ok(Ok(report)) => report,
        Ok(Err(error)) => return render::store_error_page(error).await,
        Err(error) => {
            return render::store_error_page(StoreError::Backend(error.to_string())).await
        }
    };
    // Names resolve per flavor — the catalog is keyed by flavor, so a row
    // watched only on a `forever` target must not be looked up under the
    // first target's flavor. Each row takes the flavor of its first watcher
    // (a row nobody watches takes the first target's); the per-flavor passes
    // merge, the first flavor winning a contested id.
    let mut by_flavor: std::collections::BTreeMap<Flavor, Vec<ItemRef>> =
        std::collections::BTreeMap::new();
    for row in &report.rows {
        let flavor = row
            .cells
            .iter()
            .position(|cell| cell.watched)
            .and_then(|index| report.targets.get(index))
            .or_else(|| report.targets.first())
            .map_or_else(Flavor::default, |id| super::target_flavor(&state.config, id));
        by_flavor.entry(flavor).or_default().push(row.item.clone());
    }
    let mut names = render::ItemNames::default();
    for (flavor, items) in &by_flavor {
        let resolved = resolve_names(&state, flavor, items).await;
        names.items.extend(resolved.items);
        names.pets.extend(resolved.pets);
    }
    let switcher = render::category_switcher("/compare", &[], category);

    let mut body = format!(
        "<p class=\"muted\">{} · {} <code>{}</code> · {}</p>",
        tip(
            "compare markets",
            "Every watched identity across all configured targets."
        ),
        tip("bold cell", "The highest-paying market for that row right now."),
        html_escape(category.as_str()),
        tip("·", "That target's own watchlist does not include the identity — the market numbers show anyway."),
    );
    if report.rows.is_empty() {
        body.push_str(
            "<div class=\"empty\">nothing watched on any target yet — add favourites on the \
             watchlist or item pages first</div>",
        );
    } else {
        body.push_str("<div class=\"scroll-x\"><table id=\"compare\"><thead><tr><th>item</th>");
        for target in &report.targets {
            let _ = write!(
                body,
                "<th>{}</th>",
                tip(&html_escape(target.as_str()), "now (Δ vs the 7-day median) on this target")
            );
        }
        body.push_str("</tr></thead><tbody>");
        for row in &report.rows {
            let _ = write!(
                body,
                "<tr>{}",
                item_cell(
                    &report.targets.first().cloned().unwrap_or_else(|| TargetId(String::new())),
                    &row.item,
                    &names,
                    Some(category)
                )
            );
            for (i, cell) in row.cells.iter().enumerate() {
                let best_attr = if row.best == Some(i) { " class=\"best\"" } else { "" };
                let now = match cell.now {
                    Some(now) => money(now),
                    None => "—".to_string(),
                };
                let delta = match (cell.now, cell.week_median) {
                    (Some(now), Some(week)) if week > 0 => {
                        #[allow(clippy::cast_precision_loss)]
                        let pct = (now - week) as f64 / week as f64 * 100.0;
                        format!(" <span class=\"num\">{pct:+.0}%</span>")
                    }
                    _ => String::new(),
                };
                let unwatched = if cell.watched { "" } else { " <span class=\"muted\">·</span>" };
                let _ = write!(
                    body,
                    "<td{best_attr}><span class=\"num\" data-v=\"{}\">{}</span>{delta}{unwatched}</td>",
                    cell.now.unwrap_or(0),
                    now,
                );
            }
            body.push_str("</tr>");
        }
        body.push_str("</tbody></table></div>");
        let _ = write!(
            body,
            "<p class=\"muted\">{} · {}</p>",
            tip(
                "·",
                "Unwatched on that target: its market numbers still render, so a row can win on a market nobody watches.",
            ),
            tip(
                "best",
                "Highest now price; when nothing trades today, the highest 7-day median wins."
            ),
        );
    }
    page("compare markets", "compare", &body, Some(switcher))
}

// -------------------------------------------------------------------- alerts

/// Human one-liner for a stored alert condition.
fn condition_label(condition: &amtracker_core::domain::AlertCondition) -> String {
    use amtracker_core::domain::AlertCondition;
    match *condition {
        AlertCondition::PriceBelow { copper } => {
            format!("d1 median ≤ {} copper", money(copper))
        }
        AlertCondition::BelowFloor { span, percentile } => {
            format!("{} median ≤ {} floor", span.name(), percentile.as_str())
        }
        AlertCondition::FloorBelow { copper } => {
            format!("live floor ≤ {} copper", money(copper))
        }
        AlertCondition::FloorBelowValue { fraction } => {
            format!("live floor ≤ {:.0}% of 7d value", fraction * 100.0)
        }
        AlertCondition::NewListingBelow { fraction } => {
            format!("new listing ≤ {:.0}% of 7d value", fraction * 100.0)
        }
        AlertCondition::SaleRateAbove { rate } => format!("14d sale rate ≥ {rate:.2}"),
        AlertCondition::DaysSinceLastSaleAbove { days } => {
            format!("days since last sale ≥ {days}")
        }
    }
}

/// `GET /alerts` — a target's alert rules, their fired history and (in open
/// mutation mode) a rule form. Data-less until rules exist; evaluation runs
/// after every ingest cycle when `[alerts].enabled`.
pub(crate) async fn alerts_page(
    State(state): State<Arc<AppState>>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let target = match target_param(&params, &state.config) {
        Ok(target) => target,
        Err(response) => return *response,
    };
    let loaded = tokio::task::spawn_blocking({
        let state = Arc::clone(&state);
        let target = target.clone();
        move || -> Result<_, StoreError> {
            let rules = state.alerts.list_rules(&target)?;
            let events = state.alerts.recent_events(&target, 50)?;
            Ok((rules, events))
        }
    });
    let (rules, events) = match loaded.await {
        Ok(Ok(loaded)) => loaded,
        Ok(Err(error)) => return render::store_error_page(error).await,
        Err(error) => {
            return render::store_error_page(StoreError::Backend(error.to_string())).await
        }
    };
    let names = resolve_names(
        &state,
        &super::target_flavor(&state.config, &target),
        &rules.iter().map(|rule| rule.item.clone()).collect::<Vec<_>>(),
    )
    .await;
    let switcher = target_switcher(&state.config, "/alerts", &target, &[]);
    let open = mutations_open(&state.config);

    let delivery = state.config.alerts.delivery_kind();
    let delivery_label = match delivery {
        amtracker_core::config::AlertDelivery::Log => "log (events below + JSON API only)",
        amtracker_core::config::AlertDelivery::Discord => "discord webhook",
        amtracker_core::config::AlertDelivery::Telegram => "telegram bot",
    };
    let cooldown_label = format!("cooldown {}s", state.config.alerts.cooldown_secs);
    let mut body = format!(
        "<p class=\"muted\">{} <code>{}</code> — {} <code>{}</code>, {} {}</p>",
        tip("alerts", "Rules evaluated after every ingest cycle; a fired rule re-fires at most once per cooldown window."),
        html_escape(target.as_str()),
        tip("delivery", "Where fired alerts are sent. \"log\" keeps them in this page and the JSON API only."),
        html_escape(delivery_label),
        tip("cooldown", "The minimum seconds between two fires of the same rule."),
        cooldown_label,
    );
    if !state.config.alerts.enabled {
        body.push_str(
            "<div class=\"empty\">alert evaluation is disabled ([alerts].enabled = false) — \
             rules and history stay browsable, nothing fires</div>",
        );
    }
    body.push_str("<h2>rules</h2>");
    if rules.is_empty() {
        body.push_str("<div class=\"empty\">no alert rules on this target yet</div>");
    } else {
        body.push_str("<div class=\"scroll-x\"><table id=\"alert-rules\"><thead><tr>");
        for (label, tip_text) in [
            ("item", "The watched item or pet variant."),
            ("condition", "What fires the rule. Price and floor conditions read the same cached blocks the item page shows; the live-floor and new-listing conditions read the newest snapshot's listings against the item's reference value (the 14-day sold median once enough priced units sold, else the 7-day listing value)."),
            ("note", "Your free-form label."),
            ("created", "When the rule was added (UTC)."),
            ("last fired", "The rule's cooldown anchor: null until it has fired once."),
            ("", "Removal action (open mode only)."),
        ] {
            let _ = write!(body, "<th data-sortable>{}</th>", tip(label, tip_text));
        }
        body.push_str("</tr></thead><tbody>");
        for rule in &rules {
            let _ = write!(
                body,
                "<tr>{}<td>{}</td><td class=\"muted\">{}</td>\
                 <td title=\"{}\">{}</td>\
                 <td>{}</td><td>{}</td></tr>",
                item_cell(&target, &rule.item, &names, None),
                condition_label(&rule.condition),
                html_escape(rule.note.as_deref().unwrap_or("")),
                html_escape(&human_time(rule.created_at)),
                html_escape(&human_time(rule.created_at)),
                rule.last_fired_at.map_or("—".to_string(), |at| html_escape(&human_time(at))),
                alert_remove_button(open, rule.id),
            );
        }
        body.push_str("</tbody></table></div>");
    }
    // The form renders in both modes: protected instances render the submit
    // button disabled until the browser key layer enables it (`app.js`).
    let auth = if open { "" } else { " data-auth=\"1\" disabled" };
    let _ = write!(
        body,
        "<h2>add rule</h2>\
         <form data-alert-form data-target=\"{}\" class=\"alert-form\">\
         <input name=\"itemID\" type=\"number\" min=\"1\" placeholder=\"item id\" aria-label=\"item id\">\
         <input name=\"speciesID\" type=\"number\" min=\"1\" placeholder=\"pet species (optional)\" aria-label=\"pet species id\">\
         <input name=\"level\" type=\"number\" placeholder=\"pet level\" aria-label=\"pet level\">\
         <input name=\"qualityID\" type=\"number\" placeholder=\"pet quality\" aria-label=\"pet quality id\">\
         <input name=\"breedID\" type=\"number\" placeholder=\"pet breed\" aria-label=\"pet breed id\">\
         <select name=\"type\" aria-label=\"condition\">\
         <option value=\"price-below\">d1 median ≤ copper</option>\
         <option value=\"below-floor\">span median ≤ its own floor (flat market)</option>\
         <option value=\"floor-below\">live floor ≤ copper</option>\
         <option value=\"floor-below-value\">live floor ≤ % of 7d value</option>\
         <option value=\"new-listing-below\">new listing ≤ % of 7d value</option>\
         <option value=\"sale-rate-above\">14d sale rate ≥ rate</option>\
         <option value=\"days-since-last-sale-above\">days since last sale ≥ days</option>\
         </select>\
         <input name=\"copper\" type=\"number\" min=\"1\" placeholder=\"copper\" aria-label=\"copper threshold\">\
         <input name=\"percent\" type=\"number\" min=\"1\" max=\"100\" step=\"1\" placeholder=\"% of value\" aria-label=\"percent of the 7-day value\">\
         <select name=\"span\" aria-label=\"span\">\
         <option value=\"d7\">d7</option><option value=\"d14\">d14</option>\
         <option value=\"d30\">d30</option><option value=\"d1\">d1</option>\
         </select>\
         <select name=\"percentile\" aria-label=\"floor percentile\">\
         <option value=\"p05\">p05</option><option value=\"p25\">p25</option>\
         </select>\
         <input name=\"rate\" type=\"number\" min=\"0\" max=\"1\" step=\"0.01\" placeholder=\"rate\" aria-label=\"sale rate threshold\">\
         <input name=\"days\" type=\"number\" min=\"1\" step=\"1\" placeholder=\"days\" aria-label=\"days since last sale threshold\">\
         <input name=\"note\" placeholder=\"note (optional)\" aria-label=\"rule note\">\
         <button class=\"btn btn-sm\" type=\"submit\"{auth}>add rule</button>\
         </form>\
         <p class=\"muted\">live-floor and new-listing rules need at least [opportunities].min_samples listings behind the item's 7-day value; a new-listing rule counts only listings first sighted in the newest snapshot, and never re-counts one it already fired for. pets: fill species + level + quality + breed (rules watch one variant at a time).</p>",
        html_escape(target.as_str()),
    );
    if !open {
        body.push_str(
            "<p class=\"muted\">this instance requires an API token: use the key button \
             (bottom right) to enable these actions, or POST/DELETE /api/alerts with the \
             bearer token directly</p>",
        );
    }

    body.push_str("<h2>recent fires</h2>");
    if events.is_empty() {
        body.push_str("<div class=\"empty\">nothing has fired on this target yet</div>");
    } else {
        body.push_str("<div class=\"scroll-x\"><table id=\"alert-events\"><thead><tr>");
        for (label, tip_text) in [
            ("fired at", "When the condition held (UTC)."),
            ("rule", "The rule that fired."),
            ("observed", "The number that fired it: median, live-floor or new-listing copper, or a sale-rate fraction."),
            ("detail", "The recorded one-liner; delivery adapters send this text."),
        ] {
            let _ = write!(body, "<th data-sortable>{}</th>", tip(label, tip_text));
        }
        body.push_str("</tr></thead><tbody>");
        for event in &events {
            let _ = write!(
                body,
                "<tr><td title=\"{}\">{}</td><td>#{}</td>\
                 <td class=\"num\" data-v=\"{}\">{}</td><td>{}</td></tr>",
                html_escape(&human_time(event.fired_at)),
                html_escape(&human_time(event.fired_at)),
                event.rule_id,
                event.observed.map_or(String::new(), |v| format!("{v:.4}")),
                event.observed.map_or("—".to_string(), |v| format!("{v:.2}")),
                html_escape(&event.message),
            );
        }
        body.push_str("</tbody></table></div>");
    }
    page("alerts", "alerts", &body, Some(switcher))
}

/// Removal button for one alert rule (disabled-until-keyed on protected
/// instances, same contract as [`watch_button`]).
fn alert_remove_button(open: bool, rule_id: i64) -> String {
    let auth = if open { "" } else { " data-auth=\"1\" disabled" };
    format!(
        "<button class=\"btn btn-sm btn-danger\" data-alert-remove='{rule_id}'{auth} \
         title=\"remove this rule (its history stays)\">remove</button>"
    )
}

/// Path segment under `/items/{target}` for an identity, mirroring
/// `render::item_link`'s scheme (items by id, pets by query-carried tuple).
fn peer_item_path(item: &ItemRef) -> String {
    match item {
        ItemRef::Item { item_id } => format!("/{item_id}"),
        ItemRef::Pet { species, level, quality, breed } => {
            format!("/pet/{species}?level={level}&quality={quality}&breed={breed}")
        }
    }
}

// -------------------------------------------------------------------- help

/// `GET /help` — every term the UI uses, explained once.
pub(crate) async fn help_page() -> Response {
    const TERMS: &[(&str, &str)] = &[
        ("target", "A configured market source: a Blizzard connected realm (region + realm id) or any conforming static endpoint. Each target has its own history, feed and watchlist."),
        ("payload kind", "commodities = the commodity AH dump (stackables, per-unit prices). auctions = the per-item auction dump (whole listings). Both are polled per target."),
        ("snapshot", "One stored fetch of a payload: metadata, the strict-parsed listings and the raw archive. Failures to parse are counted as dropped, never ingested."),
        ("fresh / aging / stale", "Freshness of the newest snapshot vs. the target's poll interval: fresh < 2 intervals, aging < 6, stale beyond. “no data” = nothing stored yet."),
        ("day fold", "Per UTC day, each auction is counted once at its last observed price/quantity. Hourly snapshots therefore cannot inflate sample counts — the engine stays bit-identical to the addon's."),
        ("span (d1/d7/d14/d30)", "Rolling windows behind a metric block. d1 is the current UTC day-to-date, so it is thin right after midnight."),
        ("n", "Unique auctions folded across the window (dedup'd per day)."),
        ("median / p05 / p25 / p75 / p95", "Order statistics of the window's prices: half the samples sit around the median; p05 approximates the floor, p95 the ceiling."),
        ("mad", "Median absolute deviation — spread around the median. Low MAD = stable, predictable market."),
        ("vwap", "Volume-weighted average price: Σ(price × qty) ÷ Σqty. Weights big stacks more than single listings."),
        ("qty", "Summed quantity across the window's auctions."),
        ("sale rate", "Estimated sell-through over 14 days: the share of credit-eligible listings (last seen with ≥2h left) that vanish earlier than their time-left band's lower bound — too early to have expired — so a listing that was simply replaced does not fake a sale. Listings last seen in a SHORT/MEDIUM band cannot clear the hourly poll and stay out of both numerator and denominator. “—” = no eligible close in the window yet: no evidence, not a zero."),
        ("live deals", "The /opportunities ranking: only items the newest snapshot still lists. A row's price is buyable at the moment of that fetch; listings that were merely seen earlier today are gone-today rows instead."),
        ("floor now", "Cheapest unit price of the item in the newest snapshot (copper) — what a buyer can buy right now."),
        ("value 7d", "Quantity-weighted 7-day median unit price: the price half the listed quantity sits at. For stackable goods it is the bulk price rather than the price of the median listing; for single-unit goods the two coincide."),
        ("reference value", "What a deal's discount is measured against: the 14-day sold median (the quantity-weighted median of what buyers actually paid) once at least 3 priced units sold in the window, else the value 7d listing median. Sold prices come from the ledger that records them, so a young ledger falls back to the listing value; tables mark sold-based values with *."),
        ("discount", "1 − floor now ÷ reference value: how far the cheapest listed price sits under what the item is worth."),
        ("seen today, already gone", "A listing seen today under the item's value that the newest snapshot no longer lists (bought or cancelled). The day fold never forgets a listing, so its floor outlives the listing — these rows say so instead of passing it as buyable."),
        ("reliability", "Sell-through strength feeding the ranking — how confidently listings actually sell on this item. “—” = no credit-eligible evidence; the score then ranks the item at the market's median rate rather than at zero."),
        ("sold / expired", "The raw ledger counts behind a 14-day sale rate, shown in the reliability tooltip and the item page's ledger line: sold = listings credited as sold; expired unsold = credit-eligible listings that ran out past their band's lower bound (relisted). Sold ÷ (sold + expired) is exactly the sale rate, so a 50% rate reads very differently over 2 sales than over 200."),
        ("supply (days of supply)", "Days the listed stock takes to clear at the fortnight's sale pace: quantity listed ÷ units sold per day. High = oversupplied (prices sag, a flip sits); low = scarce. “∞” = nothing sold in 14 days, so the stock never clears at the current demand; “—” = no ledger rows."),
        ("30d low", "Where the live price sits against the previous 30 days' cheapest listings (read from the permanent hour fold): the share of those days whose low was HIGHER. 100% = the cheapest it has been all month; 0% = nothing special. “—” = fewer than 5 days of history. Informational: it never moves the score."),
        ("≤ vendor", "The live price sits at or under the vendor sell price (from the item API). Vendors pay that much for the item, so the price cannot fall further — and buying at or below it is a zero-risk flip back to a vendor."),
        ("churn/day", "Average unique listings per day across the whole 7-day window — days without data count as zero, so a single-day spike reads as a spike, not sustained volume."),
        ("stability", "Low MAD relative to the 7-day listing median — tight, predictable pricing."),
        ("confidence", "Evidence vs. [opportunities].min_samples: 100% means the window holds at least that many unique listings."),
        ("score", "Weighted geometric mean of discount, reliability, churn and stability (weights from the config, normalized; only ratios matter for ranking). Any component at zero scores zero: a liquid but undiscounted market cannot outrank a real deal."),
        ("efficient crafts", "The /crafts ranking: every manual recipe with its reagents and output at their reference values, less the house cut, scaled by the output's 14-day sale rate. A reagent the book itself crafts is sourced at the cheaper of its market price and its craft cost, recursing through the book (a looping book is refused). Recipes that miss a price, lack sale evidence, sell too slowly or lose money are listed separately with the reason. The recipe file reloads when it changes on disk."),
        ("expected profit", "Per make: (output value × makes − house cut − reagent cost) × the output's sale rate — what one make is worth given the risk the output does not sell. The crafting ranking sorts on it."),
        ("watchlist", "Your curated per-target list, opening dearest first by today's median (click a header to re-sort); the /priorities and /compare views are built from it."),
        ("snapshot viewer", "The /browse page: one stored snapshot's raw listings laid out like the in-game auction house (toolbar filters, sortable columns, page arrows). Without a pinned snapshot the newest one for the target/kind serves; pinning an id freezes that historical view. Names/levels/classes come from the catalog and read as — or raw ids until enrichment fills them."),
        ("alert rule", "A per-target watch condition (price-below, below-floor, floor-below, floor-below-value, new-listing-below, sale-rate-above, days-since-last-sale-above) evaluated against the same cached blocks the item pages show — an alert can never contradict its page. Rules live in the store; evaluation runs after every ingest cycle. Each market category only observes while its own feed snapshot is younger than [alerts].max_data_age_secs (commodity rules gate on the commodities feed, item/pet rules on the auctions feed), so a dead feed can never manufacture an alert."),
        ("below-floor", "A per-target condition that fires while the chosen span's median sits at or under that same span's floor — p05 by default, the tracker's main metric, p25 as the alternative. In a flat market the median and the floor coincide, so it fires continuously there: read it as a flat-market detector, not as a price-drop signal — floor-below-value and new-listing-below are the drop signals."),
        ("sale credit", "How the ledger books a sale: a listing that vanishes well before its time-left band could have run out is credited as sold, at the unit price it was last seen asking. A cancellation early in the band is indistinguishable from a sale and counts as one; a listing that runs its full band and then disappears is an expiry and does not count. Commodity stacks also credit partial fills — a live stack shrinking — at the posted price."),
        ("bid-only listing", "An item-auction listing with a bid and no buyout. It is valued at the unit price it carries like any other listing, and a credited close is booked at that price: the hammer price of a bid sale is never reported, so the listing's own price is the closest estimate."),
        ("cooldown", "A fired rule re-fires at most once per [alerts].cooldown_secs, so a persistently cheap item does not spam delivery. The anchor is the rule's last-fired stamp."),
        ("delivery", "Where fired alerts go: log (this page + JSON API only), discord (webhook message) or telegram (bot message). Webhook/token values are read from the named environment variables on every send, so rotating them needs no restart."),
        ("generatedAt / source modified", "The feed's freshness anchor: taken from the source's Last-Modified header so the addon can trust how current its data is."),
    ];
    let mut body = String::from(
        "<p class=\"muted\">The same explanations appear as hover/focus \
         tooltips (dotted underlines) throughout the UI.</p><dl class=\"glossary\">",
    );
    for (term, definition) in TERMS {
        let _ = write!(body, "<dt>{}</dt><dd>{}</dd>", html_escape(term), html_escape(definition));
    }
    body.push_str("</dl><h2>mutating API</h2><p class=\"muted\">When no API token is configured \
         (open mode, localhost), the UI offers watchlist buttons and “fetch now” live. With a token set, \
         those controls render disabled and the key button (bottom right) unlocks them: it asks for the \
         bearer token once per browser tab session (sessionStorage — never persisted, never sent to \
         anything but this origin) and attaches it as the <code>Authorization</code> header on mutations. \
         Scripting stays equivalent: <code>POST/DELETE /api/watchlist</code> and \
         <code>POST /api/fetch?target=…</code> with the bearer token.</p>");
    page("help", "", &body, None)
}

/// Watchlist membership keys for one target (dedup'd button state).
async fn watched_keys(state: &Arc<AppState>, target: &TargetId) -> HashSet<String> {
    let task = tokio::task::spawn_blocking({
        let state = Arc::clone(state);
        let target = target.clone();
        move || state.watchlist.list(&target)
    });
    match task.await {
        Ok(Ok(entries)) => entries.iter().map(|entry| item_key(&entry.item)).collect(),
        Ok(Err(error)) => {
            tracing::warn!(error = %error, "watchlist read failed; rendering as unwatched");
            HashSet::new()
        }
        Err(error) => {
            tracing::warn!(error = %error, "watchlist read join failed");
            HashSet::new()
        }
    }
}
